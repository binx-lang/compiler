// TLS (HTTPS) for std/tls.bx, on top of mbedTLS (runtime/mbedtls, set up
// by runtime/tls_config.h). Compiled and linked only into programs that use
// TLS.
//
// Sockets stay BinX's own non-blocking ones: mbedTLS reads and writes
// through bio_recv/bio_send below, which register the process with the
// poller when the socket isn't ready (like bx_net_read), and mbedTLS then
// returns WANT_READ/WANT_WRITE. The BinX side parks and calls again.
//
// Configurations and sessions are handed to BinX as Ints (see "handles").
// Failures record a readable reason in the process, taken with
// bx_os_take_error(), as in fs.c.

#include "bx.h"
#include "cert_names.h"
#include "ja4.h"
#include <mbedtls/sha256.h>

void bx_trap_file(const char *path); // runtime/traps.c
static void set_err(const char *fmt, ...);

// A certificate or a key is a file like any other (acts.c, traps.c).
static int may_read(const char *path) {
    bx_trap_file(path);
    if (bx_act(ACT_READ, path)) return 1;
    set_err("could not read \"%s\": %s", path, bx_act_why());
    return 0;
}

#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <unistd.h>

#include "mbedtls/ctr_drbg.h"
#include "mbedtls/entropy.h"
#include "mbedtls/error.h"
#include "mbedtls/net_sockets.h"
#include "mbedtls/pk.h"
#include "mbedtls/ssl.h"
#include "mbedtls/x509_crt.h"
#include "psa/crypto.h"

void bx_fd_own(int64_t fd);
int64_t bx_fd_wait(int64_t fd, int64_t dir);
int bx_fd_goes_with(int64_t fd, uint64_t p);
void bx_net_close(int64_t fd);

// ---------------------------------------------------------------- errors

static void set_err(const char *fmt, ...) __attribute__((format(printf, 1, 2)));
static void set_err(const char *fmt, ...) {
    BxProc *p = bx_tls_worker ? bx_tls_worker->current : NULL;
    if (!p) return;
    char buf[1024];
    va_list ap;
    va_start(ap, fmt);
    int n = vsnprintf(buf, sizeof buf, fmt, ap);
    va_end(ap);
    if (n < 0) n = 0;
    if (n >= (int)sizeof buf) n = (int)sizeof buf - 1;
    bx_err_say(p, buf, n);
}

// mbedTLS's own description of an error code, without its prefix noise.
static const char *why(int code, char *buf, size_t n) {
    // The connection's own failures: its module for sockets isn't in the build, and neither
    // are its texts for them.
    if (code == MBEDTLS_ERR_NET_RECV_FAILED || code == MBEDTLS_ERR_NET_SEND_FAILED || code == MBEDTLS_ERR_NET_CONN_RESET)
        snprintf(buf, n, "the connection broke off");
    else
        mbedtls_strerror(code, buf, n);
    return buf;
}

// Why the file `p` can't be opened now, or NULL: it can, so what it holds is wrong.
static const char *unreadable(const char *p) {
    int fd = open(p, O_RDONLY | O_CLOEXEC);
    if (fd >= 0) {
        close(fd);
        return NULL;
    }
    return errno == ENOENT ? "no such file" : errno == EMFILE || errno == ENFILE ? "too many files are open" : strerror(errno);
}

// A BinX String as a C string (NUL-terminated copy), in `buf`.
static const char *cstr(const BxStr *s, char *buf, size_t n) {
    size_t len = (size_t)s->len < n - 1 ? (size_t)s->len : n - 1;
    memcpy(buf, s->data, len);
    buf[len] = 0;
    return buf;
}

// A name that the C library would read otherwise than it's written is refused: it ends at a
// zero byte, and the rest was checked by nobody. 1, or 0 with the error set.
static int whole(const BxStr *s, size_t room, const char *what) {
    if (memchr(s->data, 0, (size_t)s->len)) set_err("%s can't have a zero byte in it", what);
    else if ((size_t)s->len >= room) set_err("%s is too long: at most %zu bytes", what, room - 1);
    else return 1;
    return 0;
}

// ---------------------------------------------------------------- randomness

static mbedtls_entropy_context entropy;
static mbedtls_ctr_drbg_context drbg; // locks itself (MBEDTLS_THREADING_C)
static pthread_mutex_t init_lock = PTHREAD_MUTEX_INITIALIZER;
static _Atomic int started;

static int start(void) {
    if (psa_crypto_init() != PSA_SUCCESS) return 0;
    mbedtls_entropy_init(&entropy);
    mbedtls_ctr_drbg_init(&drbg);
    static const unsigned char who[] = "binx tls";
    if (mbedtls_ctr_drbg_seed(&drbg, mbedtls_entropy_func, &entropy, who, sizeof who - 1) == 0) return 1;
    mbedtls_ctr_drbg_free(&drbg);
    mbedtls_entropy_free(&entropy);
    return 0;
}

// Starts it once. After a failure the next one tries again: macOS opens a file for the
// random numbers, and the program may have had too many open just then.
static int ready(void) {
    if (!atomic_load(&started)) {
        pthread_mutex_lock(&init_lock);
        if (!atomic_load(&started)) atomic_store(&started, start());
        pthread_mutex_unlock(&init_lock);
    }
    if (!atomic_load(&started)) {
        const char *no = unreadable("/dev/null");
        set_err("TLS could not start: %s", no ? no : "the system gave no random numbers to make keys with");
        return 0;
    }
    return 1;
}

// ---------------------------------------------------------------- configurations

typedef struct {
    mbedtls_ssl_config conf;
    mbedtls_x509_crt cert; // server: its certificate chain; client: trusted roots
    mbedtls_pk_context key;
    // mTLS: a client's own certificate chain (its key is `key`), or the
    // certificate authorities a server trusts for its clients' certificates.
    mbedtls_x509_crt other;
    int client;
    _Atomic int64_t refs; // its handle, each session made with it, and each call under way
    uint64_t maker;       // the process that made it (0: the system's, which stays)
    int64_t listener;     // server: the handle of the socket that listens with it, or 0
    // ALPN: the protocols offered (client) or accepted (server), in order of
    // preference; their names live in alpn_buf.
    char alpn_buf[256];
    const char *alpn[9];
} Config;

// ---------------------------------------------------------------- handles
//
// BinX code holds a number, never a pointer: an index into this table and a
// generation, which changes each time the slot is freed. A closed or freed
// handle then finds nothing (no use after free, no double free) even if
// BinX code keeps a copy and uses it again. So does a number that was made up, or one of
// the other kind (a session's where a configuration's is needed).

static void **slot_ptr;
static uint32_t *slot_gen;
static uint8_t *slot_session; // 1: a Session (not a Config)
static int64_t slot_count, slot_cap, slot_free = -1; // free slots chain through slot_ptr
static pthread_mutex_t slot_lock = PTHREAD_MUTEX_INITIALIZER;

static int64_t handle_new(void *p, int session) {
    pthread_mutex_lock(&slot_lock);
    int64_t i;
    if (slot_free >= 0) {
        i = slot_free;
        slot_free = (int64_t)(intptr_t)slot_ptr[i] - 1;
        slot_gen[i] &= 0x7fffffff;
    } else {
        if (slot_count == slot_cap) {
            slot_cap = slot_cap ? slot_cap * 2 : 64;
            slot_ptr = realloc(slot_ptr, (size_t)slot_cap * sizeof *slot_ptr);
            slot_gen = realloc(slot_gen, (size_t)slot_cap * sizeof *slot_gen);
            slot_session = realloc(slot_session, (size_t)slot_cap);
            if (!slot_ptr || !slot_gen || !slot_session) bx_fatal("out of memory");
        }
        i = slot_count++;
        slot_gen[i] = 0;
    }
    slot_ptr[i] = p;
    slot_session[i] = (uint8_t)session;
    int64_t h = ((int64_t)(slot_gen[i] & 0x7fffffff) << 32) | (i + 1);
    pthread_mutex_unlock(&slot_lock);
    return h;
}

// Under slot_lock: the place of `h` in the table, when it's open and of that kind, or -1.
static int64_t slot_of(int64_t h, int session) {
    int64_t i = (h & 0xffffffff) - 1;
    if (h <= 0 || i < 0 || i >= slot_count || slot_session[i] != session) return -1;
    return slot_gen[i] == (uint32_t)(h >> 32) ? i : -1; // (a free one's has the top bit)
}

// Under slot_lock: takes the handle at `i` away.
static void slot_give_back(int64_t i) {
    slot_gen[i] = (slot_gen[i] + 1) | 0x80000000; // free, and a new generation
    slot_ptr[i] = (void *)(intptr_t)(slot_free + 1);
    slot_free = i;
}

static void config_put(Config *c);

// The configuration behind `h`, or NULL if it was freed. With a reference for the caller
// (config_put gives it back): another process may free the handle at any moment, as a
// listener that closes while a client comes in.
static Config *config_get(int64_t h) {
    pthread_mutex_lock(&slot_lock);
    int64_t i = slot_of(h, 0);
    Config *c = i < 0 ? NULL : slot_ptr[i];
    if (c) c->refs++;
    pthread_mutex_unlock(&slot_lock);
    return c;
}

// Takes the handle of a configuration away. The last one that uses it frees it.
static void config_close(int64_t h) {
    pthread_mutex_lock(&slot_lock);
    int64_t i = slot_of(h, 0);
    Config *c = i < 0 ? NULL : slot_ptr[i];
    if (c) slot_give_back(i);
    pthread_mutex_unlock(&slot_lock);
    if (c) config_put(c);
}

/*
  The key exchanges browsers and servers use, the best first: X25519MLKEM768
  holds against quantum computers too (tls_hybrid.c). Without P-521, which is
  slow enough to help someone overload a server.
*/
static const struct {
    const char *name;
    uint16_t id;
} EXCHANGES[] = {
    {"X25519MLKEM768", MBEDTLS_SSL_IANA_TLS_GROUP_X25519MLKEM768},
    {"X25519", MBEDTLS_SSL_IANA_TLS_GROUP_X25519},
    {"P-256", MBEDTLS_SSL_IANA_TLS_GROUP_SECP256R1},
    {"P-384", MBEDTLS_SSL_IANA_TLS_GROUP_SECP384R1},
};
enum { N_EXCHANGES = sizeof EXCHANGES / sizeof EXCHANGES[0] };

static uint16_t exchanges[N_EXCHANGES + 1]; // ends with a 0
static pthread_once_t exchanges_once = PTHREAD_ONCE_INIT;

// Those of BINX_TLS_GROUPS ("X25519,P-256"), in its order, or all of them.
static void read_exchanges(void) {
    const char *p = getenv("BINX_TLS_GROUPS");
    int n = 0;
    while (p && *p) {
        size_t len = strcspn(p, ",");
        int k = 0;
        while (k < N_EXCHANGES && (strlen(EXCHANGES[k].name) != len || strncasecmp(EXCHANGES[k].name, p, len) != 0)) k++;
        if (k == N_EXCHANGES) {
            char text[300];
            snprintf(text, sizeof text,
                     "BINX_TLS_GROUPS has \"%.*s\": the key exchanges are X25519MLKEM768, X25519, P-256 and P-384, with commas between them",
                     (int)(len < 60 ? len : 60), p);
            bx_fatal(text);
        }
        int twice = 0;
        for (int i = 0; i < n; i++) twice |= exchanges[i] == EXCHANGES[k].id;
        if (!twice) exchanges[n++] = EXCHANGES[k].id;
        p += len;
        if (*p == ',') p++;
    }
    if (n == 0)
        for (; n < N_EXCHANGES; n++) exchanges[n] = EXCHANGES[n].id;
}

static const uint16_t *key_exchanges(void) {
    pthread_once(&exchanges_once, read_exchanges);
    return exchanges;
}

/*
  The ciphers, in Mbed TLS's order, without the old ways it still has for TLS 1.2: CBC,
  which was broken again and again (Lucky 13, POODLE), and CCM, which nobody asks for.
*/
static int cipher_list[32];
static pthread_once_t cipher_once = PTHREAD_ONCE_INIT;

static void cipher_fill(void) {
    int n = 0;
    for (const int *id = mbedtls_ssl_list_ciphersuites(); *id && n < 31; id++) {
        const char *name = mbedtls_ssl_get_ciphersuite_name(*id);
        if (strncmp(name, "TLS1-3-", 7) && strncmp(name, "TLS-ECDHE-", 10)) continue;
        if (strstr(name, "AES-") ? strstr(name, "-GCM-") != NULL : strstr(name, "CHACHA20") != NULL) cipher_list[n++] = *id;
    }
}

static const int *ciphers(void) {
    pthread_once(&cipher_once, cipher_fill);
    return cipher_list;
}

static pthread_once_t cleanup_once = PTHREAD_ONCE_INIT;
static void cleanup_on(void);

static Config *config_new(int endpoint) {
    Config *c = calloc(1, sizeof *c);
    if (!c) bx_fatal("out of memory");
    c->client = endpoint == MBEDTLS_SSL_IS_CLIENT;
    mbedtls_ssl_config_init(&c->conf);
    mbedtls_x509_crt_init(&c->cert);
    mbedtls_pk_init(&c->key);
    mbedtls_x509_crt_init(&c->other);
    mbedtls_ssl_config_defaults(&c->conf, endpoint, MBEDTLS_SSL_TRANSPORT_STREAM, MBEDTLS_SSL_PRESET_DEFAULT);
    mbedtls_ssl_conf_rng(&c->conf, mbedtls_ctr_drbg_random, &drbg);
    mbedtls_ssl_conf_groups(&c->conf, key_exchanges());
    mbedtls_ssl_conf_ciphersuites(&c->conf, ciphers());
    // TLS 1.2 at least: 1.0 and 1.1 are broken and switched off everywhere.
    mbedtls_ssl_conf_min_tls_version(&c->conf, MBEDTLS_SSL_VERSION_TLS1_2);
    c->refs = 1;
    c->maker = bx_proc_now_serial();
    pthread_once(&cleanup_once, cleanup_on);
    return c;
}

static void config_put(Config *c) {
    if (--c->refs > 0) return; // others still use it: the last one frees it
    mbedtls_ssl_config_free(&c->conf);
    mbedtls_x509_crt_free(&c->cert);
    mbedtls_pk_free(&c->key);
    mbedtls_x509_crt_free(&c->other);
    free(c);
}

// A server configuration from a certificate file (PEM, the chain: the
// server's certificate first) and its private key. 0 on failure.
/*
  Reads a certificate chain (PEM, its own certificate first) into `crt` and
  its private key into c->key, and makes them the certificate `c` shows the
  other side. 0, or -1 with the error set.
*/
static int own_pair(Config *c, mbedtls_x509_crt *crt, const BxStr *cert_path, const BxStr *key_path) {
    char cp[1024], kp[1024], e[200];
    if (!whole(cert_path, sizeof cp, "the certificate's path") || !whole(key_path, sizeof kp, "the key's path")) return -1;
    cstr(cert_path, cp, sizeof cp);
    cstr(key_path, kp, sizeof kp);
    if (!may_read(cp) || !may_read(kp)) return -1;
    int r = mbedtls_x509_crt_parse_file(crt, cp);
    if (r != 0) {
        const char *no = unreadable(cp);
        if (no)
            set_err("could not read the certificate \"%s\": %s", cp, no);
        else
            set_err("the certificate \"%s\" is not a valid PEM certificate (%s)", cp, why(r, e, sizeof e));
        return -1;
    }
    r = mbedtls_pk_parse_keyfile(&c->key, kp, NULL, mbedtls_ctr_drbg_random, &drbg);
    if (r != 0) {
        const char *no = unreadable(kp);
        if (no)
            set_err("could not read the private key \"%s\": %s", kp, no);
        else if (r == MBEDTLS_ERR_PK_PASSWORD_REQUIRED)
            set_err("the private key \"%s\" is encrypted with a password: give the key without one", kp);
        else
            set_err("the private key \"%s\" is not a valid PEM key (%s)", kp, why(r, e, sizeof e));
        return -1;
    }
    if (mbedtls_pk_check_pair(&crt->pk, &c->key, mbedtls_ctr_drbg_random, &drbg) != 0) {
        set_err("the private key \"%s\" doesn't belong to the certificate \"%s\"", kp, cp);
        return -1;
    }
    // (It can't refuse a pair that check_pair accepted: it only records them.)
    mbedtls_ssl_conf_own_cert(&c->conf, crt, &c->key);
    return 0;
}

int64_t bx_ssl_server(const BxStr *cert_path, const BxStr *key_path) {
    if (!ready()) return 0;
    Config *c = config_new(MBEDTLS_SSL_IS_SERVER);
    if (own_pair(c, &c->cert, cert_path, key_path) != 0) {
        config_put(c);
        return 0;
    }
    return handle_new(c, 0);
}

/*
  mTLS, a server's side: clients must show a certificate signed by one of
  the certificate authorities in `ca_file` (PEM), or the handshake fails.
  0 on success; -1 with the error set.
*/
static int64_t server_clients(Config *c, const BxStr *ca_file) {
    char p[1024], e[200];
    if (!whole(ca_file, sizeof p, "the path of the certificate authorities")) return -1;
    cstr(ca_file, p, sizeof p);
    if (!may_read(p)) return -1;
    int r = mbedtls_x509_crt_parse_file(&c->other, p);
    if (r < 0) {
        const char *no = unreadable(p);
        if (no) set_err("could not read the certificate authorities \"%s\": %s", p, no);
        else set_err("\"%s\" has no valid PEM certificates (%s)", p, why(r, e, sizeof e));
        return -1;
    }
    mbedtls_ssl_conf_ca_chain(&c->conf, &c->other, NULL);
    mbedtls_ssl_conf_authmode(&c->conf, MBEDTLS_SSL_VERIFY_REQUIRED);
    return 0;
}

int64_t bx_ssl_server_clients(int64_t cfg, const BxStr *ca_file) {
    Config *c = config_get(cfg);
    int64_t r = -1;
    if (c && !c->client) r = server_clients(c, ca_file);
    else set_err("no such TLS server configuration");
    if (c) config_put(c);
    return r;
}

// The socket `listener` listens with this configuration: when the runtime closes the one,
// since its process crashed or was stopped, the other goes with it (close_owned).
void bx_ssl_server_listens(int64_t cfg, int64_t listener) {
    Config *c = config_get(cfg);
    if (!c) return;
    __atomic_store_n(&c->listener, listener, __ATOMIC_RELEASE);
    config_put(c);
}

void bx_ssl_server_free(int64_t cfg) { config_close(cfg); }

// Where systems keep their trusted root certificates (one PEM file each).
static const char *const ROOT_FILES[] = {
    "/etc/ssl/cert.pem",                                  // macOS, Alpine, BSDs
    "/etc/ssl/certs/ca-certificates.crt",                 // Debian, Ubuntu
    "/etc/pki/tls/certs/ca-bundle.crt",                   // Fedora, RHEL
    "/etc/pki/ca-trust/extracted/pem/tls-ca-bundle.pem",  // RHEL 7+
    "/etc/ssl/ca-bundle.pem",                             // openSUSE
};

#ifdef __APPLE__
#include <Security/Security.h>

/*
  macOS keeps the certificate authorities it trusts in the Keychain;
  /etc/ssl/cert.pem is an old copy Apple doesn't keep current (it lacks
  roots that Cloudflare's certificates use, for one). Go reads the
  Keychain too. Adds them to `crt`; the number read.
*/
static int keychain_roots(mbedtls_x509_crt *crt) {
    CFArrayRef anchors = NULL;
    if (SecTrustCopyAnchorCertificates(&anchors) != errSecSuccess || !anchors) return 0;
    int n = 0;
    for (CFIndex i = 0; i < CFArrayGetCount(anchors); i++) {
        SecCertificateRef cert = (SecCertificateRef)CFArrayGetValueAtIndex(anchors, i);
        CFDataRef der = SecCertificateCopyData(cert);
        if (!der) continue;
        if (mbedtls_x509_crt_parse_der(crt, CFDataGetBytePtr(der), (size_t)CFDataGetLength(der)) == 0) n++;
        CFRelease(der);
    }
    CFRelease(anchors);
    return n;
}
#endif

static Config *system_client;
static int64_t system_handle; // never freed
static pthread_mutex_t system_lock = PTHREAD_MUTEX_INITIALIZER;

static Config *client_config(const char *ca_file) {
    Config *c = config_new(MBEDTLS_SSL_IS_CLIENT);
    mbedtls_ssl_conf_authmode(&c->conf, MBEDTLS_SSL_VERIFY_REQUIRED);
    char e[200];
    if (ca_file) {
        if (!may_read(ca_file)) {
            config_put(c);
            return NULL;
        }
        int r = mbedtls_x509_crt_parse_file(&c->cert, ca_file);
        if (r < 0) {
            const char *no = unreadable(ca_file);
            if (no)
                set_err("could not read the certificate authorities \"%s\": %s", ca_file, no);
            else
                set_err("\"%s\" has no valid PEM certificates (%s)", ca_file, why(r, e, sizeof e));
            config_put(c);
            return NULL;
        }
    } else {
        // SSL_CERT_FILE / SSL_CERT_DIR, as OpenSSL and Go read them: these instead of the
        // system's. A mistake in one of them mustn't bring back the others, which whoever
        // set it doesn't want to trust.
        int loaded = 0;
        char *f = bx_env_copy("SSL_CERT_FILE"), *d = bx_env_copy("SSL_CERT_DIR");
        int file = f && *f, folder = d && *d;
        int r = file ? mbedtls_x509_crt_parse_file(&c->cert, f) : 0;
        if (file && r >= 0) loaded = 1;
        if (folder && mbedtls_x509_crt_parse_path(&c->cert, d) >= 0 && c->cert.version) loaded = 1;
        if (!loaded && (file || folder)) {
            const char *no = unreadable(file ? f : d);
            if (no) set_err("could not read the certificate authorities in %s, \"%s\": %s", file ? "SSL_CERT_FILE" : "SSL_CERT_DIR", file ? f : d, no);
            else if (file) set_err("SSL_CERT_FILE, \"%s\", has no valid PEM certificates (%s)", f, why(r, e, sizeof e));
            else set_err("SSL_CERT_DIR, \"%s\", has no valid PEM certificates", d);
            free(f);
            free(d);
            config_put(c);
            return NULL;
        }
        free(f);
        free(d);
#ifdef __APPLE__
        if (!loaded && keychain_roots(&c->cert) > 0) loaded = 1;
#endif
        for (size_t i = 0; !loaded && i < sizeof ROOT_FILES / sizeof *ROOT_FILES; i++)
            if (mbedtls_x509_crt_parse_file(&c->cert, ROOT_FILES[i]) >= 0 && c->cert.version) loaded = 1;
        if (!loaded) {
            set_err("no trusted certificate authorities found on this system (install the ca-certificates "
                    "package, or set SSL_CERT_FILE to a PEM file of them)");
            config_put(c);
            return NULL;
        }
    }
    mbedtls_ssl_conf_ca_chain(&c->conf, &c->cert, NULL);
    return c;
}

// A client configuration trusting `ca_file` (PEM), or the system's
// certificate authorities when it's "". The system one is made once and
// shared. 0 on failure.
int64_t bx_ssl_client(const BxStr *ca_file) {
    if (!ready()) return 0;
    if (ca_file->len > 0) {
        char p[1024];
        if (!whole(ca_file, sizeof p, "the path of the certificate authorities")) return 0;
        Config *c = client_config(cstr(ca_file, p, sizeof p));
        return c ? handle_new(c, 0) : 0;
    }
    pthread_mutex_lock(&system_lock);
    if (!system_client) {
        system_client = client_config(NULL);
        if (system_client) {
            system_client->maker = 0; // everybody's
            system_handle = handle_new(system_client, 0);
        }
    }
    int64_t h = system_handle;
    pthread_mutex_unlock(&system_lock);
    return h;
}

// A client configuration of its own, never the shared one: for settings
// that belong to one connection, like ALPN. `ca_file` "" means the
// system's certificate authorities. 0 on failure.
int64_t bx_ssl_client_own(const BxStr *ca_file) {
    if (!ready()) return 0;
    char p[1024];
    if (!whole(ca_file, sizeof p, "the path of the certificate authorities")) return 0;
    Config *c = client_config(ca_file->len > 0 ? cstr(ca_file, p, sizeof p) : NULL);
    return c ? handle_new(c, 0) : 0;
}

/*
  mTLS, a client's side: the certificate (PEM chain) and private key this
  client shows the server. On a configuration of its own
  (bx_ssl_client_own). 0 on success; -1 with the error set.
*/
int64_t bx_ssl_client_cert(int64_t cfg, const BxStr *cert_path, const BxStr *key_path) {
    Config *c = cfg == system_handle ? NULL : config_get(cfg);
    int64_t r = -1;
    if (c && c->client) r = own_pair(c, &c->other, cert_path, key_path);
    else set_err("a client certificate needs a client configuration of its own");
    if (c) config_put(c);
    return r;
}

/*
  Sets the ALPN protocols of a configuration of its own (client or server):
  `list` is their names, comma-separated, most wanted first ("h2,http/1.1").
  0 on success; -1 with the error set if the list isn't valid.
*/
static int64_t set_alpn(Config *c, const BxStr *list) {
    if (list->len == 0 || list->len >= (int64_t)sizeof c->alpn_buf) {
        set_err("give between 1 and 8 ALPN protocols, %d bytes in all at most", (int)sizeof c->alpn_buf - 1);
        return -1;
    }
    memcpy(c->alpn_buf, list->data, (size_t)list->len);
    c->alpn_buf[list->len] = 0;
    int n = 0;
    char *start = c->alpn_buf;
    for (char *q = c->alpn_buf;; q++) {
        if (*q == ',' || *q == 0) {
            int end = *q == 0;
            *q = 0;
            size_t len = strlen(start);
            if (len == 0 || len > 255 || n == 8) {
                set_err("give between 1 and 8 ALPN protocols, none of them empty");
                return -1;
            }
            c->alpn[n++] = start;
            start = q + 1;
            if (end) break;
        }
    }
    c->alpn[n] = NULL;
    if (mbedtls_ssl_conf_alpn_protocols(&c->conf, c->alpn) != 0) {
        set_err("Mbed TLS refused the ALPN protocols");
        return -1;
    }
    return 0;
}

int64_t bx_ssl_set_alpn(int64_t cfg, const BxStr *list) {
    if (cfg == system_handle) {
        set_err("ALPN needs a configuration of its own");
        return -1;
    }
    Config *c = config_get(cfg);
    if (!c) {
        set_err("no such TLS configuration");
        return -1;
    }
    int64_t r = set_alpn(c, list);
    config_put(c);
    return r;
}

// Frees a client configuration of its own (the system one stays). The session made with it
// goes on with it: whoever connects gives it back as soon as there is one (std/tls.bx).
void bx_ssl_client_free(int64_t cfg) {
    if (cfg != system_handle) config_close(cfg);
}

// ---------------------------------------------------------------- sessions

/*
  A session can be shared by processes on different threads: one reading
  while another writes (a client's reader process and its writer), or one
  closing it while another reads. mbedTLS allows one call at a time on a
  context, so `lock` is held for each call. Each call is short: none ever
  waits inside (a read or write with nothing to do returns WANT_READ/WRITE
  and the process parks after the lock is released).

  `refs` counts the handle and every call under way: closing takes the
  handle away at once, and the memory is freed when the last call ends,
  never under a call still using it.
*/
typedef struct {
    mbedtls_ssl_context ssl;
    int64_t fd;
    int64_t sock; // the socket's handle (sched.c): it may be closed apart from the session
    int client;
    Config *cfg; // holds a reference to it
    char host[256];
    BxNames names; // what the authorities on the way may sign for
    pthread_mutex_t lock;
    _Atomic int64_t refs;
    int closed; // under `lock`: said goodbye, socket closed
    // Data bx_tls_gone decrypted while looking: the next read returns it.
    char *early;
    int64_t early_len;
    BxHello hello; // server: what the client said first
    // Several processes may write (bx_ssl_write). Whose record waits for room, and
    // how much of its data it holds; and what others sent for a process meanwhile.
    struct Paid {
        uint64_t who; // the process, and which bytes of what: after a write that
        const void *data; // it gave up (its time was over), the next one is another
        int64_t from, len;
        char *copy; // the bytes themselves, once it gave up (bx_ssl_write_left)
    } waits, *paid;
    int npaid, cpaid;
} Session;

// The session behind handle `h`, with a reference for the caller (give it
// back with session_put), or NULL if it was closed. `take` also takes the
// handle away (its own reference then belongs to the caller too).
static Session *session_get(int64_t h, int take) {
    pthread_mutex_lock(&slot_lock);
    int64_t i = slot_of(h, 1);
    Session *s = i < 0 ? NULL : slot_ptr[i];
    if (s) {
        s->refs++;
        if (take) slot_give_back(i);
    }
    pthread_mutex_unlock(&slot_lock);
    return s;
}

static void session_put(Session *s) {
    if (--s->refs > 0) return;
    mbedtls_ssl_free(&s->ssl);
    free(s->early);
    free(s->waits.copy);
    for (int i = 0; i < s->npaid; i++) free(s->paid[i].copy);
    free(s->paid);
    bx_hello_end(&s->hello);
    config_put(s->cfg);
    pthread_mutex_destroy(&s->lock);
    free(s);
}

// The session, locked and still open, or NULL (then nothing is held).
static Session *session_use(int64_t h) {
    Session *s = session_get(h, 0);
    if (!s) return NULL;
    pthread_mutex_lock(&s->lock);
    if (s->closed) {
        pthread_mutex_unlock(&s->lock);
        session_put(s);
        return NULL;
    }
    return s;
}

static void session_done(Session *s) {
    pthread_mutex_unlock(&s->lock);
    session_put(s);
}

// The simulated network of seeded runs (simnet.c).
int bx_simnet_is(int64_t fd);
int64_t bx_simnet_recv(int64_t fd, char *buf, int64_t max);
int64_t bx_simnet_send(int64_t fd, const char *data, int64_t len);
int bx_simnet_ready(int64_t fd);
int64_t bx_net_peer_gone_fd(int64_t fd);


// A node of theirs can crash at any of these, and the process that runs be one of its:
// it stops when the session's lock is free again (session_left).
extern int bx_sim_held;      // sched.c
int bx_sim_stopping(void);   // sched.c
void bx_sim_check_stop(void); // sched.c

static void session_left(Session *s) {
    session_done(s);
    bx_sim_check_stop();
}

static int sim_send(Session *s, const unsigned char *buf, size_t len) {
    if (bx_sim_stopping()) return MBEDTLS_ERR_NET_SEND_FAILED;
    bx_sim_held = 1;
    int64_t n = bx_simnet_send(s->fd, (const char *)buf, (int64_t)len);
    bx_sim_held = 0;
    return n < 0 ? MBEDTLS_ERR_NET_SEND_FAILED : (int)n;
}

static int send_held(Session *s, const unsigned char *buf, size_t len) {
    if (bx_simnet_is(s->fd)) return sim_send(s, buf, len);
    for (;;) {
        ssize_t n = send((int)s->fd, buf, len, 0);
        if (n >= 0) {
            bx_fd_moved(s->fd);
            bx_fd_took(s->fd, n);
            return (int)n;
        }
        if (errno == EINTR) continue;
        if (errno == EAGAIN) {
            if (bx_fd_given_up(s->fd)) return MBEDTLS_ERR_NET_SEND_FAILED;
            if (!s->client) bx_fd_greets(s->fd, mbedtls_ssl_is_handshake_over(&s->ssl));
            if (!bx_fd_wait(s->fd, 1)) continue;
            return MBEDTLS_ERR_SSL_WANT_WRITE;
        }
        return MBEDTLS_ERR_NET_SEND_FAILED;
    }
}

// The socket may be closed through another copy of it, and its number be
// another socket's by now: so it's held (bx_fd_hold).
static int bio_send(void *ctx, const unsigned char *buf, size_t len) {
    Session *s = ctx;
    int n = bx_fd_hold(s->sock) == s->fd ? send_held(s, buf, len) : MBEDTLS_ERR_NET_SEND_FAILED;
    bx_fd_let();
    return n;
}

static int recv_held(Session *s, unsigned char *buf, size_t len) {
    if (bx_simnet_is(s->fd)) {
        if (bx_sim_stopping()) return MBEDTLS_ERR_NET_RECV_FAILED;
        bx_sim_held = 1;
        int64_t n = bx_simnet_recv(s->fd, (char *)buf, (int64_t)len);
        bx_sim_held = 0;
        if (n >= 0) return (int)n;
        return n == -2 ? MBEDTLS_ERR_SSL_WANT_READ : MBEDTLS_ERR_NET_RECV_FAILED;
    }
    for (;;) {
        if (bx_fd_late(s->fd)) return 0; // http.serve's time limits
        ssize_t n = recv((int)s->fd, buf, len, 0);
        if (n > 0) bx_fd_moved(s->fd);
        if (n >= 0) return (int)n; // 0: the other side closed
        if (errno == EINTR) continue;
        if (errno == EAGAIN) {
            if (!s->client) bx_fd_greets(s->fd, mbedtls_ssl_is_handshake_over(&s->ssl));
            if (!bx_fd_wait(s->fd, 0)) continue;
            return MBEDTLS_ERR_SSL_WANT_READ;
        }
        return MBEDTLS_ERR_NET_RECV_FAILED;
    }
}

static int bio_recv(void *ctx, unsigned char *buf, size_t len) {
    Session *s = ctx;
    int n = bx_fd_hold(s->sock) == s->fd ? recv_held(s, buf, len) : MBEDTLS_ERR_NET_RECV_FAILED;
    bx_fd_let();
    if (n > 0 && !s->client && !s->hello.done) bx_hello_take(&s->hello, buf, (size_t)n);
    return n;
}

// A TLS session on a connected socket. `host`: for a client, the name the
// server's certificate must be for (also sent as SNI). 0 on failure.
int64_t bx_ssl_session(int64_t cfg, int64_t sock, const BxStr *host) {
    Config *c = config_get(cfg);
    if (!c) {
        set_err("the TLS configuration was already freed");
        return 0;
    }
    int64_t fd = bx_fd_of(sock);
    if (fd < 0) {
        set_err("the connection is closed");
        config_put(c);
        return 0;
    }
    if (!whole(host, sizeof ((Session *)0)->host, "the host")) {
        config_put(c);
        return 0;
    }
    Session *s = calloc(1, sizeof *s);
    if (!s) bx_fatal("out of memory");
    s->fd = fd;
    s->sock = sock;
    s->client = c->client;
    s->refs = 1; // the handle's
    pthread_mutex_init(&s->lock, NULL);
    cstr(host, s->host, sizeof s->host);
    mbedtls_ssl_init(&s->ssl);
    char e[200];
    int r = mbedtls_ssl_setup(&s->ssl, &c->conf);
    if (r == 0 && s->client) r = mbedtls_ssl_set_hostname(&s->ssl, s->host);
    if (r != 0) {
        set_err("could not start TLS (%s)", why(r, e, sizeof e));
        mbedtls_ssl_free(&s->ssl);
        pthread_mutex_destroy(&s->lock);
        free(s);
        config_put(c);
        return 0;
    }
    s->cfg = c; // (with the reference taken above)
    s->names.host = s->host;
    mbedtls_ssl_set_verify(&s->ssl, bx_names_look, &s->names);
    mbedtls_ssl_set_bio(&s->ssl, s, bio_send, bio_recv, NULL);
    return handle_new(s, 1);
}

// Why a certificate wasn't accepted, in words.
static void verify_err(Session *s) {
    uint32_t flags = mbedtls_ssl_get_verify_result(&s->ssl);
    const char *what = "it isn't trusted";
    if (flags & MBEDTLS_X509_BADCERT_CN_MISMATCH)
        what = "it is for a different name";
    else if (flags & MBEDTLS_X509_BADCERT_EXPIRED)
        what = "it has expired";
    else if (flags & MBEDTLS_X509_BADCERT_FUTURE)
        what = "it isn't valid yet";
    else if (flags & MBEDTLS_X509_BADCERT_NOT_TRUSTED)
        what = "it isn't signed by a trusted certificate authority";
    else if (flags & MBEDTLS_X509_BADCERT_REVOKED)
        what = "it has been revoked";
    else if (s->names.refused)
        what = "an authority that signed it may not sign for this name";
    set_err("the certificate of \"%s\" was refused: %s", s->host, what);
}

// Mbed TLS closes without a word on a TLS 1.2 visitor that shows no certificate
// where one is needed.
static void say_no(Session *s, int r) {
    if (r == MBEDTLS_ERR_SSL_NO_CLIENT_CERTIFICATE && mbedtls_ssl_get_version_number(&s->ssl) == MBEDTLS_SSL_VERSION_TLS1_2)
        mbedtls_ssl_send_alert_message(&s->ssl, MBEDTLS_SSL_ALERT_LEVEL_FATAL, MBEDTLS_SSL_ALERT_MSG_HANDSHAKE_FAILURE);
}

// The handshake: 0 when done, -2 when the caller must park and call again,
// -1 on failure, -3 when the other side went away in the middle of it (worth
// another try, which a refused certificate isn't).
int64_t bx_ssl_handshake(int64_t sess) {
    Session *s = session_use(sess);
    if (!s) {
        set_err("the connection is closed");
        return -1;
    }
    bx_fd_own(s->fd);
    int r = mbedtls_ssl_handshake(&s->ssl);
    if (r == 0) {
        session_done(s);
        return 0;
    }
    say_no(s, r);
    if (r == MBEDTLS_ERR_SSL_WANT_READ || r == MBEDTLS_ERR_SSL_WANT_WRITE) {
        // -2 says "park" already: a flag left set would make the next
        // write park with nothing to wake it.
        bx_current()->io_wait = 0;
        session_done(s);
        return -2;
    }
    char e[200];
    if (r == MBEDTLS_ERR_X509_CERT_VERIFY_FAILED)
        verify_err(s);
    else if (s->client)
        set_err("the TLS handshake with \"%s\" failed (%s)", s->host, why(r, e, sizeof e));
    else
        set_err("the TLS handshake with a client failed (%s)", why(r, e, sizeof e));
    session_left(s);
    int gone = r == MBEDTLS_ERR_SSL_CONN_EOF || r == MBEDTLS_ERR_NET_CONN_RESET || r == MBEDTLS_ERR_NET_RECV_FAILED ||
               r == MBEDTLS_ERR_NET_SEND_FAILED || r == MBEDTLS_ERR_SSL_PEER_CLOSE_NOTIFY;
    return gone ? -3 : -1;
}

static _Thread_local unsigned char read_buf[65536];

// Up to `max` bytes as a String?; none at the end of the stream, on error,
// or when the caller must park and retry (bx_io_wait_needed() tells which).
void *bx_ssl_read(int64_t sess, int64_t max) {
    Session *s = session_use(sess);
    if (!s) {
        bx_current()->io_broken = 1;
        return NULL; // closed
    }
    bx_fd_own(s->fd);
    if (s->early) {
        // What bx_tls_gone read (one record, at most 16 KB; every caller
        // asks for 64 KB).
        void *got = bx_str_from(s->early, s->early_len);
        free(s->early);
        s->early = NULL;
        session_done(s);
        return got;
    }
    if (max <= 0) max = 1;
    if (max > (int64_t)sizeof read_buf) max = sizeof read_buf;
    void *out = NULL;
    for (;;) {
        int n = mbedtls_ssl_read(&s->ssl, read_buf, (size_t)max);
        if (n > 0) {
            out = bx_str_from((const char *)read_buf, n);
            break;
        }
        // TLS 1.3 messages that carry no data (session tickets): read on.
        if (n == MBEDTLS_ERR_SSL_RECEIVED_NEW_SESSION_TICKET) continue;
        say_no(s, n);
        // Ended, failed, or WANT_READ/WRITE (wait registered). Only the
        // other side's goodbye is a proper end: anyone on the way can close
        // the connection under it, to cut what it carries.
        bx_current()->io_broken = n != MBEDTLS_ERR_SSL_PEER_CLOSE_NOTIFY; // 0: closed without it
        break;
    }
    if (out) session_done(s);
    else session_left(s);
    return out;
}

// `p` went out while another process wrote.
static void paid_add(Session *s, struct Paid p) {
    if (s->npaid == s->cpaid) {
        s->cpaid = s->cpaid ? s->cpaid * 2 : 4;
        s->paid = realloc(s->paid, (size_t)s->cpaid * sizeof *s->paid);
        if (!s->paid) bx_fatal("out of memory");
    }
    s->paid[s->npaid++] = p;
}

static int same_write(const struct Paid *p, uint64_t who, const void *data, int64_t from) {
    return p->who == who && p->data == data && p->from == from;
}

// How many bytes of this write went out since its last try.
static int64_t paid_take(Session *s, uint64_t who, const BxStr *data, int64_t from) {
    for (int i = 0; i < s->npaid; i++) {
        struct Paid *p = &s->paid[i];
        if (p->who != who) continue;
        int64_t n = 0;
        if (!p->copy) {
            n = same_write(p, who, data, from) ? p->len : 0;
        } else if (from < data->len) {
            // It gave up, and was told that these bytes didn't go. If it goes on with them,
            // in whatever value it has them now, they are what the other side got.
            n = p->len < data->len - from ? p->len : data->len - from;
            if (memcmp(p->copy, data->data + from, (size_t)n)) n = 0;
            if (n && n < p->len) { // only the first of them: the next write goes on
                p->len -= n;
                memmove(p->copy, p->copy + n, (size_t)p->len);
                return n;
            }
        }
        free(p->copy);
        *p = s->paid[--s->npaid];
        return n;
    }
    return 0;
}

int mbedtls_ssl_flush_output(mbedtls_ssl_context *ssl); // Mbed TLS's own (ssl_misc.h)

// Writes `data` from byte `from` on. Returns how far it got (the caller
// parks and retries when bx_io_wait_needed()), or -1 if the connection is
// broken.
int64_t bx_ssl_write(int64_t sess, const BxStr *data, int64_t from) {
    Session *s = session_use(sess);
    if (!s) return -1; // closed
    bx_fd_own(s->fd);
    uint64_t me = bx_proc_now_serial();
    if (from < 0) from = 0;
    int64_t done = from + paid_take(s, me, data, from);
    /*
      A record that found no room waits inside Mbed TLS, and the next write sends
      it and says that *its* bytes went. When that is another process's, its own
      would be lost, and the first one's sent twice. So what waits goes out first,
      and is noted as sent for the process it belongs to. Also for this one, when it gave
      up in between: then it may go on with the same bytes in another value.
    */
    int goes_on = s->ssl.MBEDTLS_PRIVATE(out_left) && !s->waits.copy && same_write(&s->waits, me, data, done);
    if (s->waits.who && !goes_on) {
        int n = mbedtls_ssl_flush_output(&s->ssl);
        if (n) {
            session_left(s);
            return n == MBEDTLS_ERR_SSL_WANT_WRITE ? done : -1;
        }
        paid_add(s, s->waits);
        done += paid_take(s, me, data, done);
    }
    s->waits = (struct Paid){0};
    while (done < data->len) {
        int n = mbedtls_ssl_write(&s->ssl, (const unsigned char *)data->data + done, (size_t)(data->len - done));
        if (n > 0) {
            done += n;
            continue;
        }
        if (n == MBEDTLS_ERR_SSL_WANT_WRITE && s->ssl.MBEDTLS_PRIVATE(out_left)) {
            int64_t most = mbedtls_ssl_get_max_out_record_payload(&s->ssl);
            s->waits = (struct Paid){me, data, done, data->len - done < most ? data->len - done : most, NULL};
        }
        if (n != MBEDTLS_ERR_SSL_WANT_READ && n != MBEDTLS_ERR_SSL_WANT_WRITE) done = -1;
        say_no(s, n); // (the first write of all shakes hands)
        break;
    }
    if (done == data->len) bx_fd_took_all(s->fd);
    session_left(s);
    return done;
}

// This process gives up on writing `data` (its time was over), and goes on later or not. What
// waits inside Mbed TLS still goes out: its bytes are kept, to know them when it does go on.
void bx_ssl_write_left(int64_t sess, const BxStr *data) {
    Session *s = session_use(sess);
    if (!s) return;
    struct Paid *w = &s->waits;
    int is_it = w->who == bx_proc_now_serial() && w->data == data && w->from + w->len <= data->len;
    if (is_it && s->ssl.MBEDTLS_PRIVATE(out_left)) {
        w->copy = malloc((size_t)w->len);
        if (!w->copy) bx_fatal("out of memory");
        memcpy(w->copy, data->data + w->from, (size_t)w->len);
        w->data = NULL;
    }
    session_done(s);
}

// Reads without ever waiting, nor asking to be woken: for bx_tls_gone.
static int recv_now_held(Session *s, unsigned char *buf, size_t len) {
    if (bx_simnet_is(s->fd)) {
        if (!bx_simnet_ready(s->fd)) return MBEDTLS_ERR_SSL_WANT_READ;
        int64_t n = bx_simnet_recv(s->fd, (char *)buf, (int64_t)len);
        return n >= 0 ? (int)n : MBEDTLS_ERR_NET_RECV_FAILED;
    }
    ssize_t n = recv((int)s->fd, buf, len, MSG_DONTWAIT);
    if (n >= 0) return (int)n; // 0: the other side closed
    return errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR ? MBEDTLS_ERR_SSL_WANT_READ
                                                                      : MBEDTLS_ERR_NET_RECV_FAILED;
}

static int bio_recv_now(void *ctx, unsigned char *buf, size_t len) {
    Session *s = ctx;
    int n = bx_fd_hold(s->sock) == s->fd ? recv_now_held(s, buf, len) : MBEDTLS_ERR_NET_RECV_FAILED;
    bx_fd_let();
    return n;
}

static int bio_send_now(void *ctx, const unsigned char *buf, size_t len);

/*
  Whether the other side of session `h` has gone: it said goodbye
  (close_notify), closed the connection or broke it. Without waiting. A
  TLS client says goodbye in an encrypted record that only reading can
  tell from data, so this reads what has arrived: data (a request sent
  early) is kept for the next bx_ssl_read, and means the client is there.
*/
int64_t bx_tls_gone(int64_t h) {
    Session *s = session_use(h);
    if (!s) return 1;
    int64_t gone = 0;
    if (!s->early) {
        mbedtls_ssl_set_bio(&s->ssl, s, bio_send_now, bio_recv_now, NULL);
        int n;
        do { // a server's session tickets carry no data: look past them
            n = mbedtls_ssl_read(&s->ssl, read_buf, sizeof read_buf);
        } while (n == MBEDTLS_ERR_SSL_RECEIVED_NEW_SESSION_TICKET);
        mbedtls_ssl_set_bio(&s->ssl, s, bio_send, bio_recv, NULL);
        if (n > 0) {
            s->early = malloc((size_t)n);
            if (!s->early) bx_fatal("out of memory");
            memcpy(s->early, read_buf, (size_t)n);
            s->early_len = n;
        } else {
            gone = n != MBEDTLS_ERR_SSL_WANT_READ;
        }
    }
    // Who sent more and then left is gone too.
    if (s->early) {
        gone = bx_net_peer_gone_fd(bx_fd_hold(s->sock));
        bx_fd_let();
    }
    session_done(s);
    return gone;
}

// Open, and the other side sent nothing: for a connection that waits for its next
// request (idle.c), where whatever comes is nobody's answer.
int64_t bx_tls_quiet(int64_t h) {
    if (bx_tls_gone(h)) return 0;
    Session *s = session_use(h);
    if (!s) return 0;
    int64_t ok = !s->early;
    session_done(s);
    return ok;
}

// Sends without ever waiting: for the goodbye message.
static int send_now_held(Session *s, const unsigned char *buf, size_t len) {
    if (bx_simnet_is(s->fd)) return sim_send(s, buf, len);
    ssize_t n = send((int)s->fd, buf, len, 0);
    if (n >= 0) return (int)n;
    return errno == EAGAIN || errno == EINTR ? MBEDTLS_ERR_SSL_WANT_WRITE : MBEDTLS_ERR_NET_SEND_FAILED;
}

static int bio_send_now(void *ctx, const unsigned char *buf, size_t len) {
    Session *s = ctx;
    int n = bx_fd_hold(s->sock) == s->fd ? send_now_held(s, buf, len) : MBEDTLS_ERR_NET_SEND_FAILED;
    bx_fd_let();
    return n;
}

static int bio_recv_never(void *ctx, unsigned char *buf, size_t len) {
    (void)ctx, (void)buf, (void)len;
    return MBEDTLS_ERR_SSL_WANT_READ;
}

// A visitor turned away in the handshake is told why (an alert), and had sent
// more by then: closing with that unread makes the system send a reset, which
// takes the alert away before it's read. Only what is here already: it never waits.
static void drop_arrived(Session *s) {
    if (bx_simnet_is(s->fd)) return;
    char old[4096];
    for (int i = 0; i < 16; i++)
        if (recv((int)s->fd, old, sizeof old, 0) <= 0) return;
}

// Says goodbye (best effort: never waits), frees the session and closes
// the socket.
// Closing twice, or a handle already closed, does nothing.
//
// Another process may be using the session: the lock waits for its call
// to end, and closing the socket wakes it if it's waiting to read or
// write, to find the connection closed. The memory goes with the last
// reference.
void bx_ssl_close(int64_t sess) {
    Session *s = session_get(sess, 1);
    if (!s) return;
    pthread_mutex_lock(&s->lock);
    if (!s->closed) {
        s->closed = 1;
        mbedtls_ssl_set_bio(&s->ssl, s, bio_send_now, bio_recv_never, NULL);
        mbedtls_ssl_close_notify(&s->ssl);
        if (!s->client && !mbedtls_ssl_is_handshake_over(&s->ssl)) drop_arrived(s);
        bx_net_close(s->sock);
    }
    pthread_mutex_unlock(&s->lock);
    session_put(s); // the caller's
    session_put(s); // the handle's
}

// The protocol ALPN agreed on for a session ("" if none was).
BxStr *bx_ssl_alpn(int64_t sess) {
    Session *s = session_use(sess);
    if (!s) return bx_str_from("", 0);
    const char *p = mbedtls_ssl_get_alpn_protocol(&s->ssl);
    BxStr *out = bx_str_from(p ? p : "", p ? (int64_t)strlen(p) : 0);
    session_done(s);
    return out;
}

// The key exchange a session used, by its name ("" before the handshake).
BxStr *bx_ssl_key_exchange(int64_t sess) {
    Session *s = session_use(sess);
    if (!s) return bx_str_from("", 0);
    const char *name = "";
    for (int i = 0; i < N_EXCHANGES; i++)
        if (EXCHANGES[i].id == s->ssl.bx_group) name = EXCHANGES[i].name;
    BxStr *out = bx_str_from(name, (int64_t)strlen(name));
    session_done(s);
    return out;
}

// Text about a session: 0 the TLS version, "TLS 1.3"; 1 its cipher; 2 the
// name of the site the client asked for, on a server; 3 the client's JA4
// fingerprint, on a server. "" when there's none, or before the handshake.
BxStr *bx_ssl_about(int64_t sess, int64_t what) {
    Session *s = session_use(sess);
    if (!s) return bx_str_from("", 0);
    const char *text = "";
    if (mbedtls_ssl_is_handshake_over(&s->ssl)) {
        if (what == 0) text = mbedtls_ssl_get_version_number(&s->ssl) == MBEDTLS_SSL_VERSION_TLS1_3 ? "TLS 1.3" : "TLS 1.2";
        if (what == 1) text = mbedtls_ssl_get_ciphersuite(&s->ssl);
        if (what == 2) text = s->hello.site;
        if (what == 3) text = s->hello.ja4;
    }
    BxStr *out = bx_str_from(text, (int64_t)strlen(text));
    session_done(s);
    return out;
}

static void *seconds_text(const mbedtls_x509_time *t) {
    char text[40];
    int n = snprintf(text, sizeof text, "%04d-%02d-%02dT%02d:%02d:%02dZ", t->year, t->mon, t->day, t->hour, t->min, t->sec);
    return bx_str_from(text, n);
}

static void *hex_text(const uint8_t *p, size_t n) {
    char text[200];
    size_t k = 0;
    for (size_t i = 0; i < n && k + 2 < sizeof text; i++) k += (size_t)sprintf(text + k, "%02x", p[i]);
    return bx_str_from(text, (int64_t)k);
}

// The certificate the other side showed: its subject, issuer, serial number,
// SHA-256, and the two moments it's valid between. An empty list for none.
void *bx_ssl_peer_certificate(int64_t sess) {
    Session *s = session_use(sess);
    const mbedtls_x509_crt *crt = s ? mbedtls_ssl_get_peer_cert(&s->ssl) : NULL;
    BxList *l = bx_list_new(1, crt ? 6 : 0);
    if (crt) {
        char name[1024];
        uint8_t h[32];
        int n = mbedtls_x509_dn_gets(name, sizeof name, &crt->subject);
        l->items[0] = bx_str_from(name, n > 0 ? n : 0);
        n = mbedtls_x509_dn_gets(name, sizeof name, &crt->issuer);
        l->items[1] = bx_str_from(name, n > 0 ? n : 0);
        l->items[2] = hex_text(crt->serial.p, crt->serial.len);
        mbedtls_sha256(crt->raw.p, crt->raw.len, h, 0);
        l->items[3] = hex_text(h, sizeof h);
        l->items[4] = seconds_text(&crt->valid_from);
        l->items[5] = seconds_text(&crt->valid_to);
    }
    if (s) session_done(s);
    return l;
}

// The subject of the certificate the other side showed, like
// "CN=montreal-payments, O=Shop": a server's, or a client's with mutual
// TLS. "" when it showed none (or the handshake hasn't happened yet).
BxStr *bx_ssl_peer_subject(int64_t sess) {
    Session *s = session_use(sess);
    if (!s) return bx_str_from("", 0);
    const mbedtls_x509_crt *crt = mbedtls_ssl_get_peer_cert(&s->ssl);
    char buf[1024];
    int n = crt ? mbedtls_x509_dn_gets(buf, sizeof buf, &crt->subject) : 0;
    BxStr *out = bx_str_from(n > 0 ? buf : "", n > 0 ? n : 0);
    session_done(s);
    return out;
}

// bx_net_keep, for a TLS connection.
int64_t bx_ssl_keep(int64_t sess) {
    Session *s = session_use(sess);
    if (!s) return 0;
    int64_t kept = bx_net_keep(s->sock);
    session_done(s);
    return kept;
}

// Does the configuration `c` go with the process `p`, which ended? A server's goes with the
// socket that listens with it. Any other (a client's that has no session yet, a server's
// whose socket is closed already) goes with the process that made it, when that one crashed
// or was stopped.
static int goes_with(const Config *c, uint64_t p) {
    int64_t listener = __atomic_load_n(&c->listener, __ATOMIC_ACQUIRE);
    int goes = listener ? bx_fd_goes_with(bx_fd_of(listener), p) : -1;
    return goes >= 0 ? goes : c->maker == p && bx_fd_forgotten(-1, p);
}

static void close_configs(uint64_t p) {
    int64_t i = 0;
    for (;;) {
        Config *c = NULL;
        pthread_mutex_lock(&slot_lock);
        for (; i < slot_count && !c; i++) {
            if (slot_session[i] || (slot_gen[i] & 0x80000000) || !goes_with(slot_ptr[i], p)) continue;
            c = slot_ptr[i];
            slot_give_back(i);
        }
        pthread_mutex_unlock(&slot_lock);
        if (!c) return;
        config_put(c);
    }
}

// Process `p` ended: close the TLS sessions on sockets it used last (freeing
// them, and closing their sockets), or those it forgot (bx_fd_claim).
static void close_owned(uint64_t p) {
    int64_t n = 0, cap = 0, *hs = NULL;
    pthread_mutex_lock(&slot_lock);
    for (int64_t i = 0; i < slot_count; i++) {
        if (!slot_session[i] || (slot_gen[i] & 0x80000000)) continue;
        Session *s = slot_ptr[i];
        if (!bx_fd_claim(s->fd, p)) continue;
        if (n == cap) {
            cap = cap ? cap * 2 : 8;
            hs = realloc(hs, (size_t)cap * sizeof *hs);
            if (!hs) bx_fatal("out of memory");
        }
        hs[n++] = ((int64_t)(slot_gen[i] & 0x7fffffff) << 32) | (i + 1);
    }
    pthread_mutex_unlock(&slot_lock);
    for (int64_t k = 0; k < n; k++) bx_ssl_close(hs[k]);
    free(hs);
    close_configs(p);
}

// The socket handle of a session, or -1 when it's closed (sched.c's
// conns_given).
extern int64_t (*bx_tls_socket)(int64_t session);
static int64_t session_socket(int64_t sess) {
    Session *s = session_use(sess);
    if (!s) return -1;
    int64_t sock = s->sock;
    session_done(s);
    return sock;
}

// The address at the other end, "" once it's gone.
BxStr *bx_net_peer(int64_t h);
int64_t bx_net_patience(int64_t h, int64_t ms); // sched.c
int64_t bx_ssl_patience(int64_t sess, int64_t ms) { return bx_net_patience(session_socket(sess), ms); }
BxStr *bx_ssl_peer_address(int64_t sess) { return bx_net_peer(session_socket(sess)); }

static void cleanup_on(void) {
    bx_tls_cleanup = close_owned;
    bx_tls_socket = session_socket;
}

// The same, for tls's read_bytes and write_bytes (binary data).
void *bx_ssl_read_bytes(int64_t session, int64_t max) { return bx_ssl_read(session, max); }
int64_t bx_ssl_write_bytes(int64_t session, const BxStr *data, int64_t from) { return bx_ssl_write(session, data, from); }

int64_t bx_tls_socket_of(int64_t session) { return session_socket(session); }
