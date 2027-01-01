// The sandbox (binx.json "sandbox"): at start, before any process runs, a
// program asks the operating system to stop it from doing more than it
// declared. A bug in its own code, a package or the C code it carries
// (the runtime, Mbed TLS) then can't reach beyond that, even when it's
// exploited: no network unless allowed, no files outside the listed
// folders, never starting another program, and never touching the other
// programs of the machine (their sockets, their memory, signals to them).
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
//   temp              has a folder for temporary files (temp.c)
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

#if defined(__SANITIZE_ADDRESS__)
#define BX_ASAN 1
#elif defined(__has_feature)
#if __has_feature(address_sanitizer)
#define BX_ASAN 1
#endif
#endif
#ifdef BX_ASAN
// `--sanitize address` looks for memory that's never given back by reading the program
// from outside, as a debugger does. The sandbox forbids exactly that, and every test
// failed. The sandbox stays as it is, and that one look is left out.
// (Called before the sanitizer is ready, so it can't be checked itself.)
__attribute__((no_sanitize_address)) const char *__asan_default_options(void) {
    return bx_opt_sandbox[0] ? "detect_leaks=0" : "";
}
#endif

const char *bx_temp_start(void); // temp.c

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
    // Other programs: no signals to them, no connections to their sockets.
    put(prof, cap, &at, "(deny signal)\n(allow signal (target self))\n");
    // Nor their shared memory, nor the system's services: one of them opens
    // applications, another holds the clipboard. Two stay, which the C
    // library asks about users and the time zone.
    put(prof, cap, &at, "(deny ipc-sysv*)\n(deny mach-lookup)\n(deny mach-register)\n"
                        "(allow mach-lookup (global-name \"com.apple.system.opendirectoryd.libinfo\")"
                        " (global-name \"com.apple.system.notification_center\"))\n");
    // Memory and semaphores shared by name are the same door with another
    // handle. The C library reads one of them, about changed settings.
    put(prof, cap, &at, "(deny ipc-posix-shm*)\n(deny ipc-posix-sem*)\n"
                        "(allow ipc-posix-shm-read* (ipc-posix-name \"apple.shm.notification_center\"))\n");
    // Nor a look at them: their arguments and environment hold passwords.
    put(prof, cap, &at, "(deny process-info*)\n(allow process-info* (target self))\n(deny system-sched)\n"
                        "(deny sysctl-read (sysctl-name-prefix \"kern.procargs\"))\n");
    // Nor typing into the terminal it was started from.
    put(prof, cap, &at, "(deny file-ioctl (ioctl-command (_IO \"t\" 114)))\n");
    put(prof, cap, &at, allow_net ? "(deny network* (remote unix-socket))\n" : "(deny network*)\n");
    // binx top's own socket is answered, and names are looked up through
    // the system's resolver.
    put(prof, cap, &at, "(allow network-inbound (local unix-socket))\n");
    if (allow_net) {
        put(prof, cap, &at, "(allow network-outbound (literal \"/private/var/run/mDNSResponder\"))\n");
        // The certificate authorities the system trusts (runtime/tls.c). The
        // user's keychains stay closed: they are files, and none is listed.
        put(prof, cap, &at, "(allow mach-lookup (global-name \"com.apple.SecurityServer\") (global-name \"com.apple.trustd.agent\"))\n");
    }
    // Files: nothing but what's listed, plus the system's own.
    // (An attribute is a small file beside the file.)
    put(prof, cap, &at, "(deny file-read-data file-read-xattr)\n(deny file-write*)\n(allow file-read-data file-read-xattr");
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
#define AND_K 0x54
#define S_ARCH 4
#define S_NR 0
#define S_ARG0 16
#define S_ARG1 24
#define S_ARG2 32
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

#define SCOPE_ABSTRACT_SOCKETS (1ull << 0)
#define SCOPE_SIGNALS (1ull << 1)

struct ll_ruleset {
    uint64_t handled_access_fs;
    uint64_t handled_access_net;
    uint64_t scoped;
};
struct __attribute__((packed)) ll_path_beneath {
    uint64_t allowed_access;
    int32_t parent_fd;
};

// The version of Landlock this kernel has (each adds something).
static long abi;

static int landlock(void) {
    abi = syscall(LL_CREATE, NULL, 0, LL_VERSION);
    if (abi < 1) return -1;
    uint64_t read = FS_READ_FILE | FS_READ_DIR;
    uint64_t write = FS_WRITE_FILE | FS_REMOVE_DIR | FS_REMOVE_FILE | FS_MAKE_CHAR | FS_MAKE_DIR | FS_MAKE_REG |
                     FS_MAKE_SOCK | FS_MAKE_FIFO | FS_MAKE_BLOCK | FS_MAKE_SYM;
    if (abi >= 2) write |= FS_REFER;
    if (abi >= 3) write |= FS_TRUNCATE;
    struct ll_ruleset rs = {.handled_access_fs = read | write | FS_EXECUTE};
    // Linux 6.12: no signals or hidden sockets out of the sandbox either.
    if (abi >= 6) rs.scoped = SCOPE_ABSTRACT_SOCKETS | SCOPE_SIGNALS;
    // An older kernel knows only the first field.
    int fd = (int)syscall(LL_CREATE, &rs, abi >= 6 ? sizeof rs : sizeof rs.handled_access_fs, 0);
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

// System calls a BinX program never makes, that would let taken-over C code
// around the sandbox. Numbers from 424 on are the same on every processor.
static const int NEVER[] = {
    // Starting programs.
    SYS_execve, SYS_execveat,
#ifdef SYS_fork
    SYS_fork,
#endif
#ifdef SYS_vfork
    SYS_vfork,
#endif
    // Other programs: their memory, their open files, signals to them.
    SYS_ptrace, SYS_process_vm_readv, SYS_process_vm_writev, SYS_kcmp, SYS_tkill, SYS_rt_sigqueueinfo,
    SYS_rt_tgsigqueueinfo, 424 /* pidfd_send_signal */, 434 /* pidfd_open */, 438 /* pidfd_getfd */,
    440 /* process_madvise */,
    // Slowing them down: these take a whole group or user, too.
    SYS_setpriority, SYS_ioprio_set, SYS_migrate_pages, SYS_move_pages,
    // Shared memory and queues other programs may be using.
    SYS_shmget, SYS_shmat, SYS_shmctl, SYS_msgget, SYS_msgsnd, SYS_msgrcv, SYS_msgctl, SYS_semget, SYS_semop,
    SYS_semtimedop, SYS_semctl, SYS_mq_open, SYS_mq_unlink,
    // io_uring does what other calls do (connect, open) without making them.
    425, 426, 427,
    // Permissions, owners, dates and attributes: Landlock doesn't check
    // them, so they'd work on files outside the listed folders.
#ifdef SYS_chmod
    SYS_chmod,
#endif
#ifdef SYS_chown
    SYS_chown,
#endif
#ifdef SYS_lchown
    SYS_lchown,
#endif
#ifdef SYS_utime
    SYS_utime,
#endif
#ifdef SYS_utimes
    SYS_utimes,
#endif
#ifdef SYS_futimesat
    SYS_futimesat,
#endif
    SYS_fchmod, SYS_fchmodat, 452 /* fchmodat2 */, SYS_fchown, SYS_fchownat, SYS_utimensat, SYS_setxattr,
    SYS_lsetxattr, SYS_fsetxattr, SYS_removexattr, SYS_lremovexattr, SYS_fremovexattr, 463 /* setxattrat */,
    466 /* removexattrat */, 469 /* file_setattr */,
    // Another view of the system, or the kernel's own tools.
    SYS_unshare, SYS_setns, SYS_mount, SYS_umount2, SYS_pivot_root, SYS_chroot, 428 /* open_tree */,
    429 /* move_mount */, 430 /* fsopen */, 431 /* fsconfig */, 432 /* fsmount */, 433 /* fspick */,
    442 /* mount_setattr */, SYS_bpf, SYS_perf_event_open, SYS_userfaultfd, SYS_add_key, SYS_request_key,
    SYS_keyctl,
};

static int seccomp(void) {
    static struct bx_sock_filter f[2 * (sizeof NEVER / sizeof *NEVER) + 128];
    int n = 0;
#define STMT(c, kk) (f[n++] = (struct bx_sock_filter){(c), 0, 0, (kk)})
#define JUMP(c, kk, t, e) (f[n++] = (struct bx_sock_filter){(c), (t), (e), (kk)})
    STMT(LD_W_ABS, S_ARCH);
    JUMP(JEQ_K, MY_ARCH, 1, 0);
    STMT(RET_K, RET_KILL);
    STMT(LD_W_ABS, S_NR);
#if defined(__x86_64__)
    // Intel's x32 numbering: the same calls under other numbers.
    JUMP(JSET_K, 0x40000000u, 0, 1);
    STMT(RET_K, RET_ERRNO(ENOSYS));
#endif
    for (size_t i = 0; i < sizeof NEVER / sizeof *NEVER; i++) {
        JUMP(JEQ_K, (uint32_t)NEVER[i], 0, 1);
        STMT(RET_K, RET_ERRNO(EPERM));
    }
    // clone3's flags are out of reach of a filter: the C library falls back
    // to clone, whose flags are checked: threads only.
    JUMP(JEQ_K, 435 /* clone3 */, 0, 1);
    STMT(RET_K, RET_ERRNO(ENOSYS));
    JUMP(JEQ_K, SYS_clone, 0, 4);
    STMT(LD_W_ABS, S_ARG0);
    JUMP(JSET_K, 0x00010000 /* CLONE_THREAD */, 1, 0);
    STMT(RET_K, RET_ERRNO(EPERM));
    STMT(RET_K, RET_ALLOW);
    // Signals, and limits: this program's own only.
    const int own[] = {SYS_kill, SYS_tgkill, SYS_prlimit64};
    for (size_t i = 0; i < sizeof own / sizeof *own; i++) {
        JUMP(JEQ_K, (uint32_t)own[i], 0, 5);
        STMT(LD_W_ABS, S_ARG0);
        JUMP(JEQ_K, (uint32_t)getpid(), 2, 0);
        JUMP(JEQ_K, 0, own[i] == SYS_prlimit64 ? 1 : 0, 0); // prlimit's 0 is itself; kill's isn't
        STMT(RET_K, RET_ERRNO(EPERM));
        STMT(RET_K, RET_ALLOW);
    }
    // How soon a program gets its turn, and on which cores: this thread's own
    // only (0), as the runtime asks for its lookout.
    const int turns[] = {SYS_sched_setattr, SYS_sched_setparam, SYS_sched_setscheduler, SYS_sched_setaffinity};
    for (size_t i = 0; i < sizeof turns / sizeof *turns; i++) {
        JUMP(JEQ_K, (uint32_t)turns[i], 0, 4);
        STMT(LD_W_ABS, S_ARG0);
        JUMP(JEQ_K, 0, 1, 0);
        STMT(RET_K, RET_ERRNO(EPERM));
        STMT(RET_K, RET_ALLOW);
    }
    // ioctl: not typing into the user's terminal (TIOCSTI, TIOCLINUX), nor
    // changing a file's attributes (FS_IOC_SETFLAGS, FS_IOC_FSSETXATTR).
    JUMP(JEQ_K, SYS_ioctl, 0, 7);
    STMT(LD_W_ABS, S_ARG1);
    JUMP(JEQ_K, 0x5412, 3, 0);
    JUMP(JEQ_K, 0x541C, 2, 0);
    JUMP(JEQ_K, 0x40086602, 1, 0);
    JUMP(JEQ_K, 0x401C5820, 0, 1);
    STMT(RET_K, RET_ERRNO(EPERM));
    STMT(RET_K, RET_ALLOW);
    // Before Linux 6.2, Landlock doesn't check emptying a file: not by its
    // name, nor by opening it to read.
    if (abi < 3) {
        JUMP(JEQ_K, SYS_truncate, 0, 1);
        STMT(RET_K, RET_ERRNO(EPERM));
        JUMP(JEQ_K, 437 /* openat2 */, 0, 1);
        STMT(RET_K, RET_ERRNO(ENOSYS));
#ifdef SYS_open
        JUMP(JEQ_K, SYS_open, 0, 5);
        STMT(LD_W_ABS, S_ARG1);
        STMT(AND_K, O_TRUNC | O_ACCMODE);
        JUMP(JEQ_K, O_TRUNC | O_RDONLY, 0, 1);
        STMT(RET_K, RET_ERRNO(EPERM));
        STMT(RET_K, RET_ALLOW);
#endif
        JUMP(JEQ_K, SYS_openat, 0, 5);
        STMT(LD_W_ABS, S_ARG2);
        STMT(AND_K, O_TRUNC | O_ACCMODE);
        JUMP(JEQ_K, O_TRUNC | O_RDONLY, 0, 1);
        STMT(RET_K, RET_ERRNO(EPERM));
        STMT(RET_K, RET_ALLOW);
    }
    // Sockets: the internet's when the network is allowed (and the system's
    // list of addresses, for name lookup), never those of other programs on
    // this machine, like Docker's. binx top's is open already.
    JUMP(JEQ_K, SYS_socketpair, 0, 1);
    STMT(RET_K, RET_ERRNO(EPERM));
    JUMP(JEQ_K, SYS_socket, 0, 6);
    STMT(LD_W_ABS, S_ARG0);
    JUMP(JEQ_K, 2 /* AF_INET */, 3, 0);
    JUMP(JEQ_K, 10 /* AF_INET6 */, 2, 0);
    JUMP(JEQ_K, 16 /* AF_NETLINK */, 1, 0);
    STMT(RET_K, RET_ERRNO(EPERM));
    STMT(RET_K, allow_net ? RET_ALLOW : RET_ERRNO(EPERM));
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
#include <signal.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <sys/wait.h>

static const char *verdict(int ok) { return ok ? "allowed" : "blocked"; }

// Another program, started before the sandbox closes: it has a file and a
// socket of its own in /tmp. It ends, and removes them, when this one does.
static pid_t other = -1;
static char other_file[64], other_socket[80];

static void start_other(void) {
    snprintf(other_file, sizeof other_file, "/tmp/binx-sandbox-other-%d", (int)getpid());
    snprintf(other_socket, sizeof other_socket, "%s.sock", other_file);
    int alive[2], ready[2];
    if (pipe(alive) != 0 || pipe(ready) != 0) return;
    other = fork();
    if (other == 0) {
        close(alive[1]);
        close(ready[0]);
        int fd = open(other_file, O_CREAT | O_WRONLY | O_EXCL, 0600);
        int s = socket(AF_UNIX, SOCK_STREAM, 0);
        struct sockaddr_un a;
        memset(&a, 0, sizeof a);
        a.sun_family = AF_UNIX;
        snprintf(a.sun_path, sizeof a.sun_path, "%s", other_socket);
        int up = fd >= 0 && bind(s, (struct sockaddr *)&a, sizeof a) == 0 && listen(s, 1) == 0;
        close(ready[1]);
        char c;
        while (up && read(alive[0], &c, 1) < 0 && errno == EINTR) {
        }
        unlink(other_file);
        unlink(other_socket);
        _exit(0);
    }
    close(alive[0]); // alive[1] stays open until this program ends
    close(ready[1]);
    char c;
    while (read(ready[0], &c, 1) < 0 && errno == EINTR) {
    }
    close(ready[0]);
}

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
#ifdef __linux__
    // io_uring can connect too: when it's there, a missing argument is what
    // it complains about.
    if (!net_ok && syscall(425 /* io_uring_setup */, 1, NULL) < 0 && errno == EFAULT) net_ok = 1;
#endif
    // Another program: the permissions of its file, its socket, a signal
    // (0 only asks whether one could be sent).
    int chmod_ok = chmod(other_file, 0644) == 0;
    int us = socket(AF_UNIX, SOCK_STREAM, 0);
    struct sockaddr_un ua;
    memset(&ua, 0, sizeof ua);
    ua.sun_family = AF_UNIX;
    snprintf(ua.sun_path, sizeof ua.sun_path, "%s", other_socket);
    int reach_ok = us >= 0 && connect(us, (struct sockaddr *)&ua, sizeof ua) == 0;
    if (us >= 0) close(us);
    int signal_ok = other > 0 && kill(other, 0) == 0;
    // Another process.
    pid_t pid = fork();
    if (pid == 0) _exit(0);
    if (pid > 0) waitpid(pid, NULL, 0);
    printf("sandbox: %s\n", on ? "on" : "off (binx.json has no \"sandbox\")");
    printf("  network:                %s\n", verdict(net_ok));
    printf("  reading /etc/passwd:    %s\n", verdict(read_ok));
    printf("  writing a file in /tmp: %s\n", verdict(write_ok));
    printf("  changing permissions:   %s\n", verdict(chmod_ok));
    printf("  starting a process:     %s\n", verdict(pid > 0));
    printf("  other programs:         %s\n", verdict(reach_ok || signal_ok));
    fflush(stdout);
    bx_cov_flush();
    _exit(0);
}

// Called once by main(), before the worker threads start: the rules then
// hold for every thread.
// Where the program started, taken before the sandbox: macOS's getcwd reads
// the folder itself, which may not be listed. Empty without a sandbox.
static char started_in[PATH_MAX];

char *bx_sandbox_getcwd(char *buf, size_t size) {
    if (!started_in[0]) return getcwd(buf, size);
    if (strlen(started_in) >= size) {
        errno = ERANGE;
        return NULL;
    }
    return strcpy(buf, started_in);
}

void bx_sandbox_apply(void) {
    const char *s = bx_opt_sandbox;
    const char *check = getenv("BINX_SANDBOX_CHECK");
    int checking = check && check[0] && strcmp(check, "0") != 0;
    if (checking) start_other();
    if (!s[0]) {
        if (checking) self_check();
        return;
    }
    on = 1;
    bx_machine_memory(); // while its files can still be read
    while (*s) {
        const char *e = strchr(s, '\n');
        size_t n = e ? (size_t)(e - s) : strlen(s);
        char line[PATH_MAX + 8];
        if (n >= sizeof line) n = sizeof line - 1;
        memcpy(line, s, n);
        line[n] = 0;
        if (!strcmp(line, "net 1")) allow_net = 1;
        else if (!strcmp(line, "miss warn")) warn_only = 1;
        else if (!strcmp(line, "temp")) add_path(bx_temp_start(), 1);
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
    // (Not binx top's folder, where its socket is, open by now: the sockets of
    // the user's other programs are there too.)
    // A .env file where it runs: env.get reads it (std/env.bx).
    if (access(".env", F_OK) == 0) add_path(".env", 0);
    if (!getcwd(started_in, sizeof started_in)) started_in[0] = 0;
    enforce();
    if (checking) self_check();
}
