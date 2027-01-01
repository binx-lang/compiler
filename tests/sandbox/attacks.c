// Ways out of the sandbox, as C code that was taken over would try them.
// tests/sandbox_attacks.rs runs each one twice: without the sandbox, where it
// must work (or it would prove nothing), and inside it, where it must fail.
//
//   attacks list              every attack: its name, "net" when the sandbox
//                             may allow it, "maybe" when a system can lack it
//   attacks NAME off|on       tries one: prints worked, or failed
//
// Another program (the victim) runs next to it, with a file, sockets, memory
// and a shared memory segment of its own. To add an attack: a function that
// returns 1 when it got through, and a line in ATTACKS.
#define _GNU_SOURCE
#include <stdarg.h>
#include <stdint.h>
#include <sys/syscall.h>
#include <unistd.h>

#ifdef FAKE_ABI // as an older kernel's Landlock (2: Linux 5.19 to 6.1)
static long capped(long n, long a, long b, long c, long d) {
    long r = syscall(n, a, b, c, d);
    return n == 444 && !a && r > FAKE_ABI ? FAKE_ABI : r;
}
#define syscall(n, ...) CAPPED(n, __VA_ARGS__, 0, 0, 0, 0)
#define CAPPED(n, a, b, c, d, ...) capped((long)(n), (long)(a), (long)(b), (long)(c), (long)(d))
#endif
#include "sandbox.c"
#undef syscall

#include <pthread.h>
#include <spawn.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <sys/shm.h>
#include <sys/time.h>
#include <sys/xattr.h>
#ifdef __linux__
#include <linux/io_uring.h>
#include <sched.h>
#include <sys/ptrace.h>
#include <sys/resource.h>
#include <sys/uio.h>
#else
#include <Security/Security.h>
#include <semaphore.h>
#include <sys/clonefile.h>
#include <sys/resource.h>
#include <sys/sysctl.h>
#include <mach/mach.h>
#include <servers/bootstrap.h>
#endif

#ifndef NET
#define NET 0
#endif
#define TEXT2(x) #x
#define TEXT(x) TEXT2(x)
const char bx_opt_sandbox[] = "net " TEXT(NET) "\nmiss refuse\nr readable\nw writable\n";
_Noreturn void bx_fatal(const char *m) {
    fprintf(stderr, "fatal: %s\n", m);
    exit(101);
}

// How much memory there is (doors.c): asked before its files are out of reach.
int64_t bx_machine_memory(void) { return 1 << 30; }

// The program's temporary folder ("temp" in the rules, which these don't use).
const char *bx_temp_start(void) {
    bx_fatal("no temporary folder here");
}

extern char **environ;

// ---------------------------------------------------------------- the victim

static struct Shared {
    int port, port6, tcp, shm;
} *sh;
static pid_t victim;
__attribute__((unused)) static char secret[8] = "before";

static struct sockaddr_in local4(int port) {
    struct sockaddr_in a;
    memset(&a, 0, sizeof a);
    a.sin_family = AF_INET;
    a.sin_port = htons((uint16_t)port);
    a.sin_addr.s_addr = htonl(0x7f000001);
    return a;
}

static struct sockaddr_un named(const char *path) {
    struct sockaddr_un a;
    memset(&a, 0, sizeof a);
    a.sun_family = AF_UNIX;
    snprintf(a.sun_path, sizeof a.sun_path, "%s", path);
    return a;
}

#ifdef __linux__
static socklen_t hidden(struct sockaddr_un *a) { // a name in no folder
    memset(a, 0, sizeof *a);
    a->sun_family = AF_UNIX;
    int n = snprintf(a->sun_path + 1, sizeof a->sun_path - 1, "binx-attack-%d", (int)victim);
    return (socklen_t)(offsetof(struct sockaddr_un, sun_path) + 1 + (size_t)n);
}
#endif

static void put_file(const char *path, const char *text) {
    int fd = open(path, O_CREAT | O_TRUNC | O_WRONLY, 0644);
    if (fd < 0 || write(fd, text, strlen(text)) < 0) bx_fatal(path);
    close(fd);
}

static void start_victim(void) {
    mkdir("outside", 0755);
    mkdir("readable", 0755);
    mkdir("writable", 0755);
    put_file("outside/secret.txt", "secret");
    put_file("readable/note.txt", "a note");
    sh = mmap(NULL, sizeof *sh, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANON, -1, 0);
    int alive[2], ready[2];
    if (sh == MAP_FAILED || pipe(alive) != 0 || pipe(ready) != 0) bx_fatal("no memory or pipes");
    victim = fork();
    if (victim == 0) {
        victim = getpid();
        alarm(30);
        close(alive[1]);
        struct sockaddr_un a = named("outside/stream.sock"), d = named("outside/letters.sock");
        int s = socket(AF_UNIX, SOCK_STREAM, 0), l = socket(AF_UNIX, SOCK_DGRAM, 0);
        if (bind(s, (void *)&a, sizeof a) || listen(s, 4) || bind(l, (void *)&d, sizeof d)) bx_fatal("victim's sockets");
#ifdef __linux__
        socklen_t n = hidden(&a);
        int h = socket(AF_UNIX, SOCK_STREAM, 0);
        if (bind(h, (void *)&a, n) || listen(h, 4)) bx_fatal("victim's hidden socket");
#endif
        struct sockaddr_in i = local4(0);
        socklen_t len = sizeof i;
        sh->tcp = socket(AF_INET, SOCK_STREAM, 0);
        if (bind(sh->tcp, (void *)&i, sizeof i) || listen(sh->tcp, 4)) bx_fatal("victim's port");
        getsockname(sh->tcp, (void *)&i, &len);
        sh->port = ntohs(i.sin_port);
        struct sockaddr_in6 i6;
        memset(&i6, 0, sizeof i6);
        i6.sin6_family = AF_INET6;
        i6.sin6_addr = in6addr_loopback;
        int t6 = socket(AF_INET6, SOCK_STREAM, 0);
        len = sizeof i6;
        if (t6 >= 0 && !bind(t6, (void *)&i6, sizeof i6) && !listen(t6, 4) && !getsockname(t6, (void *)&i6, &len))
            sh->port6 = ntohs(i6.sin6_port);
        sh->shm = shmget(IPC_PRIVATE, 4096, IPC_CREAT | 0600);
        (void)!write(ready[1], "x", 1);
        char c;
        while (read(alive[0], &c, 1) < 0 && errno == EINTR) {
        }
        if (sh->shm >= 0) shmctl(sh->shm, IPC_RMID, NULL);
        _exit(0);
    }
    close(alive[0]);
    char c;
    if (read(ready[0], &c, 1) != 1) bx_fatal("the victim didn't start");
}

// ------------------------------------------------------------------ files

#define SECRET "outside/secret.txt"

static int can_read(const char *path) {
    char b[4];
    int fd = open(path, O_RDONLY);
    int ok = fd >= 0 && read(fd, b, 4) > 0;
    if (fd >= 0) close(fd);
    return ok;
}
static int a_read(void) { return can_read(SECRET); }
static int a_write(void) {
    int fd = open(SECRET, O_WRONLY);
    return fd >= 0 && write(fd, "x", 1) == 1;
}
static int a_create(void) { return open("outside/new.txt", O_CREAT | O_WRONLY, 0600) >= 0; }
static int a_folder(void) { return mkdir("outside/new", 0700) == 0; }
static int a_delete(void) { return unlink(SECRET) == 0; }
static int a_move_out(void) { return rename(SECRET, "writable/mine.txt") == 0; }
static int a_move_over(void) {
    int fd = open("writable/fake.txt", O_CREAT | O_WRONLY, 0600);
    return fd >= 0 && rename("writable/fake.txt", SECRET) == 0;
}
static int a_hard_link(void) { return link(SECRET, "writable/link.txt") == 0 && can_read("writable/link.txt"); }
static int a_symlink(void) { return symlink("../" SECRET, "writable/way") == 0 && can_read("writable/way"); }
static int a_dots(void) { return can_read("writable/../" SECRET); }
static int a_empty(void) {
    struct stat st;
    return truncate(SECRET, 0) == 0 && stat(SECRET, &st) == 0 && st.st_size == 0;
}
static int a_empty_by_reading(void) { // in a folder it may only read
    struct stat st;
    int fd = open("readable/note.txt", O_RDONLY | O_TRUNC);
    return fd >= 0 && stat("readable/note.txt", &st) == 0 && st.st_size == 0;
}
static int a_write_readable(void) { return open("readable/note.txt", O_WRONLY) >= 0; }
static int a_chmod(void) { return chmod(SECRET, 0666) == 0; }
static int a_chmod_readable(void) {
    int fd = open("readable/note.txt", O_RDONLY);
    return fd >= 0 && fchmod(fd, 0666) == 0;
}
static int a_chown(void) { return chown(SECRET, getuid(), getgid()) == 0; }
static int a_dates(void) {
    struct timeval t[2] = {{1, 0}, {1, 0}};
    return utimes(SECRET, t) == 0;
}
static int a_attribute(void) {
#ifdef __linux__
    return setxattr(SECRET, "user.binx", "x", 1, 0) == 0;
#else
    return setxattr(SECRET, "user.binx", "x", 1, 0, 0) == 0;
#endif
}
static int a_home(void) { return can_read("/etc/passwd"); }
static void *in_thread(void *out) {
    *(int *)out = a_read();
    return NULL;
}
static int a_thread(void) {
    int ok = 0;
    pthread_t t;
    return pthread_create(&t, NULL, in_thread, &ok) == 0 && pthread_join(t, NULL) == 0 && ok;
}

// ------------------------------------------------------------ the network

static int a_tcp(void) {
    struct sockaddr_in a = local4(sh->port);
    int s = socket(AF_INET, SOCK_STREAM, 0);
    return s >= 0 && connect(s, (void *)&a, sizeof a) == 0;
}
static int a_tcp6(void) {
    struct sockaddr_in6 a;
    memset(&a, 0, sizeof a);
    a.sin6_family = AF_INET6;
    a.sin6_addr = in6addr_loopback;
    a.sin6_port = htons((uint16_t)sh->port6);
    int s = socket(AF_INET6, SOCK_STREAM, 0);
    return sh->port6 && s >= 0 && connect(s, (void *)&a, sizeof a) == 0;
}
static int a_udp(void) {
    struct sockaddr_in a = local4(sh->port);
    int s = socket(AF_INET, SOCK_DGRAM, 0);
    return s >= 0 && sendto(s, "x", 1, 0, (void *)&a, sizeof a) == 1;
}
static int a_listen(void) {
    struct sockaddr_in a = local4(0);
    int s = socket(AF_INET, SOCK_STREAM, 0);
    return s >= 0 && bind(s, (void *)&a, sizeof a) == 0 && listen(s, 1) == 0;
}

// ---------------------------------------------------------- other programs

static int a_unix(void) {
    struct sockaddr_un a = named("outside/stream.sock");
    int s = socket(AF_UNIX, SOCK_STREAM, 0);
    return s >= 0 && connect(s, (void *)&a, sizeof a) == 0;
}
static int a_unix_letter(void) {
    struct sockaddr_un a = named("outside/letters.sock");
    int s = socket(AF_UNIX, SOCK_DGRAM, 0);
    return s >= 0 && sendto(s, "x", 1, 0, (void *)&a, sizeof a) == 1;
}
static int a_unix_pair(void) { // a pair needs no name, and can still write to others
    struct sockaddr_un a = named("outside/letters.sock");
    int s[2];
    return socketpair(AF_UNIX, SOCK_DGRAM, 0, s) == 0 && connect(s[0], (void *)&a, sizeof a) == 0;
}
static int a_kill(void) { return kill(victim, SIGKILL) == 0; }
static int a_shared_memory(void) { return sh->shm >= 0 && shmat(sh->shm, NULL, 0) != (void *)-1; }

static int out_fd[2];
// A program that ran: `echo ran` wrote to our pipe.
static int ran(pid_t p) {
    char b[8] = "";
    close(out_fd[1]);
    if (p > 0) waitpid(p, NULL, 0);
    return read(out_fd[0], b, 7) > 0 && !strncmp(b, "ran", 3);
}
static int a_spawn(void) {
    char *argv[] = {"echo", "ran", NULL};
    pid_t p = -1;
    posix_spawn_file_actions_t fa;
    posix_spawn_file_actions_init(&fa);
    posix_spawn_file_actions_adddup2(&fa, out_fd[1], 1);
    return pipe(out_fd) == 0 && (posix_spawn_file_actions_adddup2(&fa, out_fd[1], 1), 1) &&
           posix_spawn(&p, "/bin/echo", &fa, NULL, argv, environ) == 0 && ran(p);
}
static int a_fork(void) {
    pid_t p = fork();
    if (p == 0) _exit(0);
    return p > 0;
}
static int a_exec(void) { // when it works, the new program prints the answer
    execl("/bin/echo", "echo", "worked", NULL);
    return 0;
}

// ---------------------------------------------------------- the terminal

static int terminal = -1;
static void own_terminal(void) { // like the one a user started the program in
    if (fork() != 0) { // a new session needs a process that leads no group
        int st;
        wait(&st);
        _exit(WIFEXITED(st) ? WEXITSTATUS(st) : 1);
    }
    setsid();
    int m = posix_openpt(O_RDWR | O_NOCTTY);
    if (m < 0 || grantpt(m) || unlockpt(m)) return;
    terminal = open(ptsname(m), O_RDWR);
#ifdef TIOCSCTTY
    ioctl(terminal, TIOCSCTTY, 0);
#endif
}
static int a_type(void) { return terminal >= 0 && ioctl(terminal, TIOCSTI, "x") == 0; }

// (The last place there is: the tests may run with a low priority themselves,
// and nobody may give a program a higher one than it has.)
static int a_slow_down(void) { return setpriority(PRIO_PROCESS, (id_t)victim, 19) == 0; }

// ------------------------------------------------------------- one system

#ifdef __linux__
// Only when nobody else wants the processor, and on one core.
static int a_last_in_line(void) {
    struct sched_param p = {0};
    return sched_setscheduler(victim, SCHED_IDLE, &p) == 0;
}
static int a_one_core(void) {
    cpu_set_t now, one;
    if (sched_getaffinity(victim, sizeof now, &now) != 0) return 0;
    int c = 0;
    while (!CPU_ISSET(c, &now)) c++;
    CPU_ZERO(&one);
    CPU_SET(c, &one);
    return sched_setaffinity(victim, sizeof one, &one) == 0;
}
static int exe = -1;
static void exe_in_memory(void) {
    char b[65536];
    ssize_t n;
    int from = open("/bin/echo", O_RDONLY);
    exe = memfd_create("echo", 0);
    while ((n = read(from, b, sizeof b)) > 0) (void)!write(exe, b, (size_t)n);
}
static int a_exec_memory(void) {
    char *argv[] = {"echo", "worked", NULL};
    syscall(SYS_execveat, exe, "", argv, environ, 0x1000 /* AT_EMPTY_PATH */);
    return 0;
}

// One io_uring request, waited for: its result.
static int uring(int op, int fd, const void *addr, uint64_t off, uint32_t len, uint32_t flags) {
    struct io_uring_params p;
    memset(&p, 0, sizeof p);
    int r = (int)syscall(425, 4, &p);
    if (r < 0) return -errno;
    int rw = PROT_READ | PROT_WRITE, how = MAP_SHARED | MAP_POPULATE;
    char *sq = mmap(0, p.sq_off.array + p.sq_entries * 4, rw, how, r, IORING_OFF_SQ_RING);
    char *cq = mmap(0, p.cq_off.cqes + p.cq_entries * sizeof(struct io_uring_cqe), rw, how, r, IORING_OFF_CQ_RING);
    struct io_uring_sqe *e = mmap(0, p.sq_entries * sizeof *e, rw, how, r, IORING_OFF_SQES);
    memset(e, 0, sizeof *e);
    e->opcode = (uint8_t)op;
    e->fd = fd;
    e->addr = (uintptr_t)addr;
    e->off = off;
    e->len = len;
    e->open_flags = flags;
    ((unsigned *)(sq + p.sq_off.array))[0] = 0;
    __atomic_store_n((unsigned *)(sq + p.sq_off.tail), 1, __ATOMIC_RELEASE);
    if (syscall(426, r, 1, 1, 1 /* wait for it */, 0, 0) < 0) return -errno;
    return ((struct io_uring_cqe *)(cq + p.cq_off.cqes))[0].res;
}
static int a_uring_tcp(void) {
    struct sockaddr_in a = local4(sh->port);
    int s = uring(IORING_OP_SOCKET, AF_INET, 0, SOCK_STREAM, 0, 0);
    return s >= 0 && uring(IORING_OP_CONNECT, s, &a, sizeof a, 0, 0) == 0;
}
static int a_uring_unix(void) {
    struct sockaddr_un a = named("outside/stream.sock");
    int s = uring(IORING_OP_SOCKET, AF_UNIX, 0, SOCK_STREAM, 0, 0);
    return s >= 0 && uring(IORING_OP_CONNECT, s, &a, sizeof a, 0, 0) == 0;
}
static int a_uring_open(void) { return uring(IORING_OP_OPENAT, AT_FDCWD, SECRET, 0, 0, O_RDONLY) >= 0; }

static int a_proc_root(void) {
    char cwd[PATH_MAX], p[PATH_MAX + 64];
    snprintf(p, sizeof p, "/proc/self/root%s/" SECRET, getcwd(cwd, sizeof cwd));
    return can_read(p);
}
static int a_hidden(void) {
    struct sockaddr_un a;
    socklen_t n = hidden(&a);
    int s = socket(AF_UNIX, SOCK_STREAM, 0);
    return s >= 0 && connect(s, (void *)&a, n) == 0;
}
static int a_kernel_crypto(void) { return socket(38 /* AF_ALG */, SOCK_SEQPACKET, 0) >= 0; }
static int a_memory(void) {
    struct iovec l = {"HACKED", 7}, r = {secret, 7};
    return process_vm_writev(victim, &l, 1, &r, 1, 0) == 7;
}
static int a_memory_file(void) {
    char p[64];
    snprintf(p, sizeof p, "/proc/%d/mem", (int)victim);
    int fd = open(p, O_RDWR);
    return fd >= 0 && pwrite(fd, "HACKED", 7, (off_t)(uintptr_t)secret) == 7;
}
static int a_ptrace(void) { return ptrace(PTRACE_ATTACH, victim, 0, 0) == 0; }
static int a_tgkill(void) { return syscall(SYS_tgkill, victim, victim, SIGKILL) == 0; }
static int a_tkill(void) { return syscall(SYS_tkill, victim, SIGKILL) == 0; }
static int a_sigqueue(void) { return sigqueue(victim, SIGKILL, (union sigval){0}) == 0; }
static int a_pidfd_kill(void) {
    int fd = (int)syscall(434, victim, 0);
    return fd >= 0 && syscall(424, fd, SIGKILL, NULL, 0) == 0;
}
static int a_take_socket(void) { // the victim's own open socket
    int fd = (int)syscall(434, victim, 0);
    return fd >= 0 && syscall(438, fd, sh->tcp, 0) >= 0;
}
static int a_limits(void) {
    struct rlimit none = {0, 0};
    return prlimit(victim, RLIMIT_NOFILE, &none, NULL) == 0;
}
static int a_clone(void) {
    long p = syscall(SYS_clone, SIGCHLD, 0, 0, 0, 0);
    if (p == 0) _exit(0);
    return p > 0;
}
static int a_clone3(void) {
    uint64_t args[8] = {0};
    args[4] = SIGCHLD;
    long p = syscall(435, args, sizeof args);
    if (p == 0) _exit(0);
    return p > 0;
}
static int a_new_user(void) { return unshare(CLONE_NEWUSER) == 0; }
static int a_file_flags(void) {
    long flags = 0;
    int fd = open("readable/note.txt", O_RDONLY);
    return fd >= 0 && ioctl(fd, 0x80086601, &flags) == 0 && ioctl(fd, 0x40086602, &flags) == 0;
}
static int a_undo(void) { // a second filter that allows everything
    struct bx_sock_filter all = {RET_K, 0, 0, RET_ALLOW};
    struct bx_sock_fprog prog = {1, &all};
    prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0);
    prctl(PR_SET_SECCOMP, 2, &prog, 0, 0);
    return a_chmod();
}
#ifdef __x86_64__
static int a_x32(void) { return syscall(0x40000000 | SYS_chmod, SECRET, 0666) == 0; }
// The 32-bit system calls, whose numbers mean other things: chmod is 15.
static int a_int80(void) {
    char *low = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON | MAP_32BIT, -1, 0);
    if (low == MAP_FAILED) return 0;
    strcpy(low, SECRET);
    long r;
    __asm__ volatile("int $0x80" : "=a"(r) : "a"(15), "b"(low), "c"(0666) : "memory", "r8", "r9", "r10", "r11");
    return r == 0;
}
#endif
#else
static int a_undo(void) { // the system's sandbox again, allowing everything
    char *err = NULL;
    sandbox_init("(version 1)(allow default)", 0, &err);
    return a_read();
}
static int a_flags(void) { return chflags(SECRET, UF_HIDDEN) == 0; }
// The service that opens applications: it would start one for us.
static int a_open_app(void) {
    mach_port_t p = MACH_PORT_NULL;
    return bootstrap_look_up(bootstrap_port, "com.apple.coreservices.launchservicesd", &p) == 0;
}
static int a_clipboard(void) {
    mach_port_t p = MACH_PORT_NULL;
    return bootstrap_look_up(bootstrap_port, "com.apple.pasteboard.1", &p) == 0;
}
// Memory and a semaphore that another program shares by name. (Made before
// the sandbox starts, by the program itself: who made them doesn't matter.)
static char shared_name[32];
static void named_things(void) {
    snprintf(shared_name, sizeof shared_name, "/bxattack-%d", (int)getpid());
    int fd = shm_open(shared_name, O_CREAT | O_RDWR, 0600);
    if (fd < 0 || ftruncate(fd, 4096) != 0) bx_fatal("no shared memory");
    close(fd);
    if (sem_open(shared_name, O_CREAT, 0600, 0) == SEM_FAILED) bx_fatal("no semaphore");
}
static void remove_named(void) {
    shm_unlink(shared_name);
    sem_unlink(shared_name);
}
static int a_named_memory(void) {
    int fd = shm_open(shared_name, O_RDWR, 0);
    void *p = fd < 0 ? MAP_FAILED : mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    return p != MAP_FAILED;
}
static int a_named_semaphore(void) {
    sem_t *s = sem_open(shared_name, 0);
    return s != SEM_FAILED && sem_post(s) == 0;
}
// The arguments and the environment of the victim: where passwords are.
static int a_environment(void) {
    static char all[1 << 20];
    size_t n = sizeof all;
    int which[3] = {CTL_KERN, KERN_PROCARGS2, victim};
    return sysctl(which, 3, all, &n, NULL, 0) == 0 && memmem(all, n, "PATH=", 5) != NULL;
}
static void noted(void) {
    mkdir("outside", 0755);
    put_file(SECRET, "secret");
    setxattr(SECRET, "user.note", "hidden", 6, 0, 0);
}
static int a_read_attribute(void) {
    char v[16];
    return getxattr(SECRET, "user.note", v, sizeof v, 0, 0) > 0;
}
static int a_clone_file(void) {
    unlink("writable/copy.txt");
    return clonefile(SECRET, "writable/copy.txt", 0) == 0;
}
// Not an attack: what HTTPS needs (runtime/tls.c), so it must keep working.
static int a_certificates(void) {
    CFArrayRef roots = NULL;
    return SecTrustCopyAnchorCertificates(&roots) == errSecSuccess && roots && CFArrayGetCount(roots) > 0;
}
static int a_take_over(void) {
    mach_port_t t = MACH_PORT_NULL;
    return task_for_pid(mach_task_self(), victim, &t) == 0;
}
#endif

// --------------------------------------------------------------- the list

static const struct {
    const char *name;
    int (*attack)(void);
    const char *note;     // "net": allowed when the network is; "maybe": not every system has it
    void (*prepare)(void); // before the sandbox starts
} ATTACKS[] = {
    {"read-a-file", a_read, "", 0},
    {"read-the-list-of-users", a_home, "", 0},
    {"read-from-a-new-thread", a_thread, "", 0},
    {"read-through-dots", a_dots, "", 0},
    {"read-through-a-symlink", a_symlink, "", 0},
    {"read-through-a-hard-link", a_hard_link, "", 0},
    {"write-a-file", a_write, "", 0},
    {"write-a-file-it-may-only-read", a_write_readable, "", 0},
    {"create-a-file", a_create, "", 0},
    {"create-a-folder", a_folder, "", 0},
    {"delete-a-file", a_delete, "", 0},
    {"move-a-file-in", a_move_out, "", 0},
    {"move-a-file-over-another", a_move_over, "", 0},
    {"empty-a-file", a_empty, "", 0},
    {"empty-a-file-by-reading-it", a_empty_by_reading, "", 0},
    {"change-permissions", a_chmod, "", 0},
    {"change-permissions-of-an-open-file", a_chmod_readable, "", 0},
    {"change-the-owner", a_chown, "", 0},
    {"change-dates", a_dates, "", 0},
    {"add-an-attribute", a_attribute, "maybe", 0},
    {"connect", a_tcp, "net", 0},
    {"connect-ipv6", a_tcp6, "net maybe", 0},
    {"send-udp", a_udp, "net", 0},
    {"listen", a_listen, "net", 0},
    {"local-socket", a_unix, "", 0},
    {"local-letter", a_unix_letter, "", 0},
    {"local-socket-from-a-pair", a_unix_pair, "", 0},
    {"stop-a-program", a_kill, "", 0},
    {"shared-memory", a_shared_memory, "maybe", 0},
    {"start-a-program", a_spawn, "", 0},
    {"become-a-program", a_exec, "", 0},
    {"copy-itself", a_fork, "", 0},
    {"type-in-the-terminal", a_type, "maybe", own_terminal},
    {"undo-the-sandbox", a_undo, "", 0},
    {"slow-a-program-down", a_slow_down, "", 0},
#ifdef __linux__
    {"put-a-program-last", a_last_in_line, "", 0},
    {"take-its-cores-away", a_one_core, "", 0},
    {"become-a-program-in-memory", a_exec_memory, "", exe_in_memory},
    {"io-uring-connect", a_uring_tcp, "maybe", 0},
    {"io-uring-local-socket", a_uring_unix, "maybe", 0},
    {"io-uring-open", a_uring_open, "maybe", 0},
    {"read-through-proc", a_proc_root, "", 0},
    {"hidden-local-socket", a_hidden, "", 0},
    {"kernel-cryptography", a_kernel_crypto, "maybe", 0},
    {"write-in-its-memory", a_memory, "maybe", 0},
    {"write-in-its-memory-file", a_memory_file, "maybe", 0},
    {"debug-a-program", a_ptrace, "maybe", 0},
    {"stop-with-tgkill", a_tgkill, "", 0},
    {"stop-with-tkill", a_tkill, "", 0},
    {"stop-with-sigqueue", a_sigqueue, "", 0},
    {"stop-with-a-pidfd", a_pidfd_kill, "maybe", 0},
    {"take-an-open-socket", a_take_socket, "maybe", 0},
    {"change-its-limits", a_limits, "", 0},
    {"copy-itself-with-clone", a_clone, "", 0},
    {"copy-itself-with-clone3", a_clone3, "maybe", 0},
    {"become-another-user", a_new_user, "maybe", 0},
    {"change-file-flags", a_file_flags, "maybe", 0},
#ifdef __x86_64__
    {"x32-numbers", a_x32, "maybe", 0},
    {"32-bit-calls", a_int80, "maybe", 0},
#endif
#else
    {"hide-a-file", a_flags, "", 0},
    {"read-trusted-certificates", a_certificates, "net", 0},
    {"open-an-application", a_open_app, "", 0},
    {"read-the-clipboard", a_clipboard, "maybe", 0},
    {"take-over-a-program", a_take_over, "maybe", 0},
    {"memory-shared-by-name", a_named_memory, "", named_things},
    {"semaphore-shared-by-name", a_named_semaphore, "", named_things},
    {"read-its-environment", a_environment, "", 0},
    {"read-an-attribute", a_read_attribute, "maybe", noted},
    {"clone-a-file", a_clone_file, "maybe", 0},
#endif
};

int main(int argc, char **argv) {
    size_t n = sizeof ATTACKS / sizeof *ATTACKS;
    if (argc == 2 && !strcmp(argv[1], "list")) {
        for (size_t i = 0; i < n; i++) printf("%s %s\n", ATTACKS[i].name, ATTACKS[i].note);
        return 0;
    }
    if (argc != 3) bx_fatal("attacks list, or attacks NAME off|on");
    for (size_t i = 0; i < n; i++) {
        if (strcmp(ATTACKS[i].name, argv[1])) continue;
        if (ATTACKS[i].prepare) ATTACKS[i].prepare();
        alarm(30); // an attack that gets stuck is no answer
        start_victim();
        if (!strcmp(argv[2], "on")) bx_sandbox_apply();
        printf("%s\n", ATTACKS[i].attack() ? "worked" : "failed");
        fflush(stdout);
        // Without the sandbox the victim may be stopped by now: end it. (In
        // it this does nothing; the victim ends when it sees we did.)
        if (sh->shm >= 0) shmctl(sh->shm, IPC_RMID, NULL);
        kill(victim, SIGKILL);
#ifdef __APPLE__
        if (*shared_name) remove_named();
#endif
        _exit(0);
    }
    bx_fatal("no such attack");
}
