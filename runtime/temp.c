// fs.temp_dir: one folder for this program's temporary files, which only
// its user can open, and which goes away with the program.
//
// "Goes away" also when the program crashes or is killed: a helper (this
// same executable, started again) waits on a pipe that only the program
// holds. The system closes it when the program ends, however it ends, and
// the helper then removes the folder. It's started again rather than
// forked, so it doesn't keep a copy of the program's memory.
//
// With a sandbox ("temp": true) the folder is made before the system's
// rules start, and it's the only place added to them: the rest of /tmp
// stays closed. Without one, it's made the first time it's asked for.
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <pthread.h>
#include <signal.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>
#if defined(__APPLE__)
#include <mach-o/dyld.h>
#endif

#include "bx.h"

int bx_remove_tree(const char *p, int own); // fs.c
int bx_sandbox_on(void);                             // sandbox.c

// The helper's name: what `ps` shows, and how it knows what it is.
static char HELPER[] = "binx: removes a program's temporary folder when it ends";

static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static char dir[PATH_MAX]; // "" until there is one
static size_t dir_len;

#if defined(__APPLE__)
static struct stat own_file; // this program's file, as it was at the start
#endif

// First thing in main: when this is the helper, it never returns.
void bx_temp_helper(int argc, char **argv);
void bx_temp_helper(int argc, char **argv) {
    if (argc != 2 || strcmp(argv[0], HELPER) != 0) {
#if defined(__APPLE__)
        char self[PATH_MAX];
        uint32_t size = sizeof self;
        if (_NSGetExecutablePath(self, &size) == 0) stat(self, &own_file);
#endif
        return;
    }
    // Ctrl+C, a closed terminal or `kill` aimed at the whole group is for
    // the program; this one still has to clean up after it.
    setsid();
    signal(SIGINT, SIG_IGN);
    signal(SIGTERM, SIG_IGN);
    signal(SIGHUP, SIG_IGN);
    if (chdir("/") != 0) _exit(1);
    for (int fd = 3; fd < 256; fd++) close(fd);
    char c;
    ssize_t n;
    do n = read(0, &c, 1);
    while (n > 0 || (n < 0 && errno == EINTR));
    // A program that it started may still be writing in there: a file that comes between the
    // last look and the end keeps the folder. For ten minutes, more and more slowly.
    int gone, pause = 20;
    for (int waited = 0; (gone = bx_remove_tree(argv[1], 1) == 0) == 0 && waited < 600000; waited += pause) {
        pause = pause < 5000 ? pause * 2 : 5000;
        usleep((useconds_t)pause * 1000);
    }
    _exit(!gone);
}

static int start_helper(char *path) {
    char self[PATH_MAX];
    char *args[] = {HELPER, path, NULL, NULL, NULL, NULL}, *none[] = {NULL};
#if defined(__APPLE__)
    uint32_t size = sizeof self;
    if (_NSGetExecutablePath(self, &size) != 0) return ENAMETOOLONG;
    // An update replaced this program's file while it runs, or took it away: what is
    // there now may be anything. The system's shell does the same work.
    struct stat now;
    if (stat(self, &now) != 0 || now.st_dev != own_file.st_dev || now.st_ino != own_file.st_ino) {
        static char flag[] = "-c", work[] = "trap '' INT TERM HUP; cd / && read -r _; n=0; "
                                      "until /bin/rm -rf -- \"$0\" || [ $n = 300 ]; do n=$((n + 1)); /bin/sleep 2; done";
        snprintf(self, sizeof self, "/bin/sh");
        args[1] = flag, args[2] = work, args[3] = path;
    }
#else
    snprintf(self, sizeof self, "/proc/self/exe");
#endif
    int ends[2];
    if (pipe(ends) != 0) return errno;
    // The end that's held isn't passed on to anyone: neither to the helper
    // nor to a program started with `command`.
    fcntl(ends[0], F_SETFD, FD_CLOEXEC);
    fcntl(ends[1], F_SETFD, FD_CLOEXEC);
    posix_spawn_file_actions_t files;
    posix_spawn_file_actions_init(&files);
    posix_spawn_file_actions_adddup2(&files, ends[0], 0);
    posix_spawn_file_actions_addopen(&files, 1, "/dev/null", O_WRONLY, 0);
    posix_spawn_file_actions_addopen(&files, 2, "/dev/null", O_WRONLY, 0);
    posix_spawnattr_t how;
    posix_spawnattr_init(&how);
#ifdef POSIX_SPAWN_CLOEXEC_DEFAULT
    // macOS: only the three files above. A connection that the helper kept open would
    // never end for the client, whatever this program closes.
    posix_spawnattr_setflags(&how, POSIX_SPAWN_CLOEXEC_DEFAULT);
#endif
    pid_t pid;
    int e = posix_spawn(&pid, self, &files, &how, args, none);
    posix_spawnattr_destroy(&how);
    posix_spawn_file_actions_destroy(&files);
    close(ends[0]);
    if (e) close(ends[1]);
    return e;
}

// Makes the folder. 0, or the system's reason.
static int make(void) {
    const char *base = getenv("TMPDIR");
    if (!base || base[0] != '/') base = "/tmp";
    char real[PATH_MAX], p[PATH_MAX];
    if (!realpath(base, real)) return errno;
    int n = snprintf(p, sizeof p, "%s/binx-XXXXXX", strcmp(real, "/") ? real : "");
    if (n < 0 || (size_t)n >= sizeof p) return ENAMETOOLONG;
    if (!mkdtemp(p)) return errno; // for its owner only (0700)
    int e = start_helper(p);
    if (e) {
        rmdir(p);
        return e;
    }
    memcpy(dir, p, (size_t)n + 1);
    __atomic_store_n(&dir_len, (size_t)n, __ATOMIC_RELEASE);
    return 0;
}

// sandbox.c, before the rules start ("temp": true). The folder.
const char *bx_temp_start(void);
const char *bx_temp_start(void) {
    int e = make();
    if (e) {
        char msg[200];
        snprintf(msg, sizeof msg, "can't make the program's temporary folder (binx.json's \"sandbox\": \"temp\"): %s", strerror(e));
        bx_fatal(msg);
    }
    return dir;
}

// Is `p` (a whole path) this folder, or in it?
int bx_temp_has(const char *p);
int bx_temp_has(const char *p) {
    size_t n = __atomic_load_n(&dir_len, __ATOMIC_ACQUIRE);
    return n && strncmp(p, dir, n) == 0 && (p[n] == '/' || !p[n]);
}

// The system's cleaners remove what nobody used for some days (10 on Linux, 3 on macOS),
// and a server may run for months. The same name again: the sandbox and the helper know
// that one. Somebody else may have taken it meanwhile, in a folder everybody writes to.
static int again(void) {
    struct stat st;
    if (mkdir(dir, 0700) == 0) return 0;
    if (errno != EEXIST) return errno;
    if (lstat(dir, &st) != 0) return errno;
    return S_ISDIR(st.st_mode) && st.st_uid == geteuid() && !(st.st_mode & 022) ? 0 : EEXIST;
}

// fs.temp_dir: NULL with the reason as the process's error.
BxStr *bx_fs_temp_dir(void);
BxStr *bx_fs_temp_dir(void) {
    char msg[200];
    pthread_mutex_lock(&lock);
    int e = 0, closed = !dir_len && bx_sandbox_on();
    if (dir_len) e = again();
    else if (!closed) e = make();
    pthread_mutex_unlock(&lock);
    if (!e && !closed) return bx_str_from(dir, (int64_t)dir_len);
    int n = closed ? snprintf(msg, sizeof msg, "no temporary folder: binx.json's \"sandbox\" doesn't allow one (add \"temp\": true)")
                   : snprintf(msg, sizeof msg, "can't make a temporary folder: %s", strerror(e));
    bx_err_say(bx_tls_worker->current, msg, n);
    return NULL;
}
