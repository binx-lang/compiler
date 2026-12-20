// The sandbox (binx.json "sandbox"): at start, before any process runs, a
// program asks the operating system to stop it from doing more than it
// declared. A bug in its own code, a package or the C code it carries
// (the runtime, Mbed TLS) then can't reach beyond that, even when it's
// exploited: no network unless allowed, no files outside the listed
// folders, never starting another program.
//
//   Linux: Landlock (files; Linux 5.13 or newer) and seccomp (the rest).
//   macOS: the system sandbox, with a profile written here.
//
// If the system can't enforce it, the program refuses to start (or, with
// "unsupported": "warn", starts with a warning): a sandbox that silently
// does nothing would be worse than none.
//
// The compiler writes the settings into bx_opt_sandbox (empty: no
// sandbox), one per line:
//   net 0|1
//   miss refuse|warn
//   r <folder>        may read it
//   w <folder>        may read and write it
// Relative folders are taken from the working directory at start.

#include "bx.h"

#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

extern const char bx_opt_sandbox[];
extern const int64_t bx_opt_top;

static int on, allow_net, warn_only;

// Is the network allowed? (For clearer error messages.)
int bx_sandbox_denies_net(void) { return on && !allow_net; }
int bx_sandbox_on(void) { return on; }

#define MAX_PATHS 64
static char *paths[MAX_PATHS];
static int writable[MAX_PATHS];
static int npaths;

static void add_path(const char *p, int w) {
    if (npaths == MAX_PATHS) bx_fatal("binx.json's sandbox lists more than 64 folders");
    char full[PATH_MAX];
    // A path cut short would open a different folder: refuse it instead.
    int n;
    if (p[0] == '/') {
        n = snprintf(full, sizeof full, "%s", p);
    } else {
        char cwd[PATH_MAX];
        if (!getcwd(cwd, sizeof cwd)) bx_fatal("the sandbox can't find the working directory");
        n = snprintf(full, sizeof full, "%s/%s", cwd, p);
    }
    if (n < 0 || (size_t)n >= sizeof full) bx_fatal("a folder in binx.json's sandbox has a path longer than the system allows");
    // The real path: symbolic links resolved (macOS's /tmp is /private/tmp).
    char real[PATH_MAX];
    paths[npaths] = strdup(realpath(full, real) ? real : full);
    writable[npaths] = w;
    npaths++;
}

// Files the runtime itself reads (certificates, time zones, name lookup).
static const char *const SYSTEM_READ[] = {
    "/etc/ssl", "/etc/pki", "/etc/ca-certificates", "/usr/share/ca-certificates", "/usr/local/share/certs",
    "/etc/resolv.conf", "/etc/hosts", "/etc/nsswitch.conf", "/etc/localtime", "/usr/share/zoneinfo",
    "/private/etc/ssl", "/private/etc/resolv.conf", "/private/etc/hosts", "/private/etc/localtime",
    "/private/var/db/timezone", "/var/db/timezone", "/dev/urandom", "/dev/random", "/dev/null", "/proc/self",
    "/sys/devices/system/cpu", "/etc/gai.conf", "/etc/host.conf", "/etc/services", "/lib", "/lib64", "/usr/lib",
    "/usr/lib64",
};

static void unsupported(const char *why) {
    char msg[600];
    snprintf(msg, sizeof msg,
             "the sandbox binx.json asks for can't be enforced on this system: %s. Run it on a system that supports "
             "it, or set \"sandbox\": {\"unsupported\": \"warn\"} to start without it",
             why);
    if (!warn_only) bx_fatal(msg);
    fflush(stdout);
    fprintf(stderr, "warning: %s\n", msg);
}

#if defined(__APPLE__)

int sandbox_init(const char *profile, uint64_t flags, char **errorbuf);

static void quote(char *out, size_t cap, size_t *at, const char *s) {
    // A Scheme string: backslash and quote escaped.
    if (*at < cap) out[(*at)++] = '"';
    for (; *s && *at + 2 < cap; s++) {
        if (*s == '"' || *s == '\\') out[(*at)++] = '\\';
        out[(*at)++] = *s;
    }
    if (*at < cap) out[(*at)++] = '"';
}

static void put(char *out, size_t cap, size_t *at, const char *s) {
    size_t n = strlen(s);
    if (*at + n >= cap) bx_fatal("binx.json's sandbox is too long");
    memcpy(out + *at, s, n);
    *at += n;
}

// Measuring the runtime (ci/coverage.sh): its counters' folder, read (the
// counters of each run go to a file of their own) and written.
static void put_counters(char *prof, size_t cap, size_t *at) {
#ifdef BX_RUNTIME_COVERAGE
    const char *counters = getenv("BINX_RUNTIME_PROFILE");
    if (counters && *counters) {
        char dir[1024];
        snprintf(dir, sizeof dir, "%s", counters);
        char *slash = strrchr(dir, '/');
        if (slash) *slash = 0;
        put(prof, cap, at, " (subpath ");
        quote(prof, cap, at, dir);
        put(prof, cap, at, ")");
    }
#else
    (void)prof;
    (void)cap;
    (void)at;
#endif
}

static void enforce(void) {
    static char prof[16384];
    size_t at = 0, cap = sizeof prof;
    put(prof, cap, &at, "(version 1)\n(allow default)\n(deny process-exec*)\n(deny process-fork)\n");
    if (!allow_net) {
        put(prof, cap, &at, "(deny network*)\n(allow network* (remote unix-socket))\n(allow network* (local unix-socket))\n");
    }
    // Files: nothing but what's listed, plus the system's own.
    put(prof, cap, &at, "(deny file-read-data)\n(deny file-write*)\n(allow file-read-data");
    put(prof, cap, &at, " (subpath \"/System\") (subpath \"/usr/lib\") (subpath \"/usr/share\") (subpath \"/Library/Preferences\")");
    for (size_t i = 0; i < sizeof SYSTEM_READ / sizeof *SYSTEM_READ; i++) {
        put(prof, cap, &at, " (subpath ");
        quote(prof, cap, &at, SYSTEM_READ[i]);
        put(prof, cap, &at, ")");
    }
    for (int i = 0; i < npaths; i++) {
        put(prof, cap, &at, " (subpath ");
        quote(prof, cap, &at, paths[i]);
        put(prof, cap, &at, ")");
    }
    put_counters(prof, cap, &at);
    put(prof, cap, &at, ")\n(allow file-write* (literal \"/dev/null\") (literal \"/dev/stdout\") (literal \"/dev/stderr\")");
    for (int i = 0; i < npaths; i++) {
        if (!writable[i]) continue;
        put(prof, cap, &at, " (subpath ");
        quote(prof, cap, &at, paths[i]);
        put(prof, cap, &at, ")");
    }
    put_counters(prof, cap, &at);
    put(prof, cap, &at, ")\n");
    prof[at] = 0;
    char *err = NULL;
    if (sandbox_init(prof, 0, &err) != 0) unsupported(err ? err : "the system sandbox refused the profile");
}

#elif defined(__linux__)

#include <stddef.h>
#include <sys/prctl.h>
#include <sys/stat.h>
#include <sys/syscall.h>

// The kernel's interfaces, written out (they never change): the C library
// a program is built with may not carry the kernel's headers.
struct bx_sock_filter {
    uint16_t code;
    uint8_t jt, jf;
    uint32_t k;
};
struct bx_sock_fprog {
    unsigned short len;
    struct bx_sock_filter *filter;
};
#define LD_W_ABS 0x20
#define JEQ_K 0x15
#define JSET_K 0x45
#define RET_K 0x06
#define S_ARCH 4
#define S_NR 0
#define S_ARG0 16
#define RET_ALLOW 0x7fff0000u
#define RET_KILL 0x80000000u
#define RET_ERRNO(e) (0x00050000u | (uint32_t)(e))
#if defined(__aarch64__)
#define MY_ARCH 0xC00000B7u
#elif defined(__x86_64__)
#define MY_ARCH 0xC000003Eu
#endif

#define LL_CREATE 444
#define LL_ADD 445
#define LL_RESTRICT 446
#define LL_VERSION 1u
#define LL_PATH_BENEATH 1
#define FS_EXECUTE (1ull << 0)
#define FS_WRITE_FILE (1ull << 1)
#define FS_READ_FILE (1ull << 2)
#define FS_READ_DIR (1ull << 3)
#define FS_REMOVE_DIR (1ull << 4)
#define FS_REMOVE_FILE (1ull << 5)
#define FS_MAKE_CHAR (1ull << 6)
#define FS_MAKE_DIR (1ull << 7)
#define FS_MAKE_REG (1ull << 8)
#define FS_MAKE_SOCK (1ull << 9)
#define FS_MAKE_FIFO (1ull << 10)
#define FS_MAKE_BLOCK (1ull << 11)
#define FS_MAKE_SYM (1ull << 12)
#define FS_REFER (1ull << 13)
#define FS_TRUNCATE (1ull << 14)

struct ll_ruleset {
    uint64_t handled_access_fs;
};
struct __attribute__((packed)) ll_path_beneath {
    uint64_t allowed_access;
    int32_t parent_fd;
};

static int landlock(void) {
    long abi = syscall(LL_CREATE, NULL, 0, LL_VERSION);
    if (abi < 1) return -1;
    uint64_t read = FS_READ_FILE | FS_READ_DIR;
    uint64_t write = FS_WRITE_FILE | FS_REMOVE_DIR | FS_REMOVE_FILE | FS_MAKE_CHAR | FS_MAKE_DIR | FS_MAKE_REG |
                     FS_MAKE_SOCK | FS_MAKE_FIFO | FS_MAKE_BLOCK | FS_MAKE_SYM;
    if (abi >= 2) write |= FS_REFER;
    if (abi >= 3) write |= FS_TRUNCATE;
    struct ll_ruleset rs = {.handled_access_fs = read | write | FS_EXECUTE};
    int fd = (int)syscall(LL_CREATE, &rs, sizeof rs, 0);
    if (fd < 0) return -1;
    for (int pass = 0; pass < 2; pass++) {
        int n = pass == 0 ? (int)(sizeof SYSTEM_READ / sizeof *SYSTEM_READ) : npaths;
        for (int i = 0; i < n; i++) {
            const char *p = pass == 0 ? SYSTEM_READ[i] : paths[i];
            int dir = open(p, O_PATH | O_CLOEXEC);
            if (dir < 0) continue; // not on this system
            struct ll_path_beneath pb = {.allowed_access = pass == 1 && writable[i] ? read | write : read,
                                         .parent_fd = dir};
            // A file (not a folder) takes only file rights.
            struct stat st;
            if (fstat(dir, &st) == 0 && !S_ISDIR(st.st_mode))
                pb.allowed_access &= FS_READ_FILE | FS_WRITE_FILE | (abi >= 3 ? FS_TRUNCATE : 0);
            long r = syscall(LL_ADD, fd, LL_PATH_BENEATH, &pb, 0);
            close(dir);
            if (r < 0) {
                close(fd);
                return -1;
            }
        }
    }
    if (prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) < 0 || syscall(LL_RESTRICT, fd, 0) < 0) {
        close(fd);
        return -1;
    }
    close(fd);
    return 0;
}

static int seccomp(void) {
    struct bx_sock_filter f[64];
    int n = 0;
#define STMT(c, kk) (f[n++] = (struct bx_sock_filter){(c), 0, 0, (kk)})
#define JUMP(c, kk, t, e) (f[n++] = (struct bx_sock_filter){(c), (t), (e), (kk)})
    STMT(LD_W_ABS, S_ARCH);
    JUMP(JEQ_K, MY_ARCH, 1, 0);
    STMT(RET_K, RET_KILL);
    STMT(LD_W_ABS, S_NR);
    // Never: starting other programs, or another process of this one.
    JUMP(JEQ_K, SYS_execve, 0, 1);
    STMT(RET_K, RET_ERRNO(EPERM));
    JUMP(JEQ_K, SYS_execveat, 0, 1);
    STMT(RET_K, RET_ERRNO(EPERM));
#ifdef SYS_fork
    JUMP(JEQ_K, SYS_fork, 0, 1);
    STMT(RET_K, RET_ERRNO(EPERM));
#endif
#ifdef SYS_vfork
    JUMP(JEQ_K, SYS_vfork, 0, 1);
    STMT(RET_K, RET_ERRNO(EPERM));
#endif
    JUMP(JEQ_K, SYS_ptrace, 0, 1);
    STMT(RET_K, RET_ERRNO(EPERM));
    // clone3's flags are out of reach of a filter: the C library falls back
    // to clone, whose flags are checked: threads only.
    JUMP(JEQ_K, 435 /* clone3 */, 0, 1);
    STMT(RET_K, RET_ERRNO(ENOSYS));
    JUMP(JEQ_K, SYS_clone, 0, 4);
    STMT(LD_W_ABS, S_ARG0);
    JUMP(JSET_K, 0x00010000 /* CLONE_THREAD */, 1, 0);
    STMT(RET_K, RET_ERRNO(EPERM));
    STMT(RET_K, RET_ALLOW);
    if (!allow_net) {
        // Sockets: only local ones (AF_UNIX), for binx top.
        JUMP(JEQ_K, SYS_socket, 0, 4);
        STMT(LD_W_ABS, S_ARG0);
        JUMP(JEQ_K, 1 /* AF_UNIX */, 1, 0);
        STMT(RET_K, RET_ERRNO(EPERM));
        STMT(RET_K, RET_ALLOW);
    }
    STMT(RET_K, RET_ALLOW);
    struct bx_sock_fprog prog = {(unsigned short)n, f};
    if (prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) < 0) return -1;
    return prctl(PR_SET_SECCOMP, 2 /* SECCOMP_MODE_FILTER */, &prog, 0, 0);
}

static void enforce(void) {
    if (landlock() < 0) {
        unsupported(errno == ENOSYS || errno == EOPNOTSUPP
                        ? "it has no Landlock (Linux 5.13 or newer, with Landlock turned on)"
                        : "Landlock refused the rules");
    }
    if (seccomp() < 0) unsupported("it has no seccomp filters");
}

#else
static void enforce(void) { unsupported("BinX has no sandbox for this system yet"); }
#endif

// BINX_SANDBOX_CHECK=1 ./app: try what the sandbox should stop, say what
// happened to each, and exit without running the program. For whoever
// must show the sandbox holds (an auditor, a CI job).
#include <netinet/in.h>
#include <sys/socket.h>
#include <sys/wait.h>

static const char *verdict(int ok) { return ok ? "allowed" : "blocked"; }

static void self_check(void) {
    // The network: a connection to this machine's discard port. Refused
    // (nothing listening) means the network was allowed.
    int s = socket(AF_INET, SOCK_STREAM, 0);
    int net_ok = 0;
    if (s >= 0) {
        struct sockaddr_in a;
        memset(&a, 0, sizeof a);
        a.sin_family = AF_INET;
        a.sin_port = htons(9);
        a.sin_addr.s_addr = htonl(0x7f000001);
        net_ok = connect(s, (struct sockaddr *)&a, sizeof a) == 0 || (errno != EPERM && errno != EACCES);
        close(s);
    }
    // Files the sandbox doesn't list: the system's user list, and a new
    // file in /tmp.
    int fd = open("/etc/passwd", O_RDONLY);
    int read_ok = fd >= 0;
    if (fd >= 0) close(fd);
    char tmp[64];
    snprintf(tmp, sizeof tmp, "/tmp/binx-sandbox-check-%d", (int)getpid());
    fd = open(tmp, O_CREAT | O_WRONLY | O_EXCL, 0600);
    int write_ok = fd >= 0;
    if (fd >= 0) {
        close(fd);
        unlink(tmp);
    }
    // Another process.
    pid_t pid = fork();
    if (pid == 0) _exit(0);
    if (pid > 0) waitpid(pid, NULL, 0);
    printf("sandbox: %s\n", on ? "on" : "off (binx.json has no \"sandbox\")");
    printf("  network:                %s\n", verdict(net_ok));
    printf("  reading /etc/passwd:    %s\n", verdict(read_ok));
    printf("  writing a file in /tmp: %s\n", verdict(write_ok));
    printf("  starting a process:     %s\n", verdict(pid > 0));
    fflush(stdout);
    bx_cov_flush();
    _exit(0);
}

// Called once by main(), before the worker threads start: the rules then
// hold for every thread.
void bx_sandbox_apply(void) {
    const char *s = bx_opt_sandbox;
    const char *check = getenv("BINX_SANDBOX_CHECK");
    int checking = check && check[0] && strcmp(check, "0") != 0;
    if (!s[0]) {
        if (checking) self_check();
        return;
    }
    on = 1;
    while (*s) {
        const char *e = strchr(s, '\n');
        size_t n = e ? (size_t)(e - s) : strlen(s);
        char line[PATH_MAX + 8];
        if (n >= sizeof line) n = sizeof line - 1;
        memcpy(line, s, n);
        line[n] = 0;
        if (!strcmp(line, "net 1")) allow_net = 1;
        else if (!strcmp(line, "miss warn")) warn_only = 1;
        else if (!strncmp(line, "r ", 2)) add_path(line + 2, 0);
        else if (!strncmp(line, "w ", 2)) add_path(line + 2, 1);
        s = e ? e + 1 : s + n;
    }
    // Files the tools ask for: coverage (binx test) and profiles (binx
    // profile) are written at exit.
    const char *tool_out[] = {getenv("BINX_COVERAGE"), getenv("BINX_PROFILE")};
    for (int i = 0; i < 2; i++) {
        if (!tool_out[i] || !tool_out[i][0]) continue;
        char dir[PATH_MAX];
        int n = snprintf(dir, sizeof dir, "%s", tool_out[i]);
        if (n < 0 || (size_t)n >= sizeof dir) bx_fatal("the coverage or profile file has a path longer than the system allows");
        char *slash = strrchr(dir, '/');
        if (slash) *slash = 0;
        add_path(slash ? dir : ".", 1);
    }
    // binx top's socket, when the program has one (runtime/sched.c).
    if (bx_opt_top) {
        char dir[64];
        snprintf(dir, sizeof dir, "/tmp/binx-%u", (unsigned)getuid());
        mkdir(dir, 0700);
        add_path(dir, 1);
    }
    // A .env file where it runs: env.get reads it (std/env.bx).
    if (access(".env", F_OK) == 0) add_path(".env", 0);
    enforce();
    if (checking) self_check();
}
