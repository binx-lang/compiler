// Running other programs, for std/command.bx.
//
// A program starts with posix_spawn (never fork: this program has threads),
// with pipes for its standard input, output and error. The pipes don't
// block: a BinX process reading or writing one parks until it is ready
// (bx_fd_wait), and every other process keeps running. There is no shell:
// the arguments reach the program as they are, so nothing in them can ever
// be read as a command.
//
// Each program started has an id of its own, never given again, in a
// table: a BinX value is copied freely, so a copy that writes, stops or
// waits after the program was waited for finds nothing, instead of reaching
// a pipe or a process id the system has since given to something else.

#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <signal.h>
#include <spawn.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>

#include "bx.h"

extern char **environ;

int64_t bx_fd_wait(int64_t fd, int64_t dir);
void bx_fd_forget(int64_t fd);
int64_t bx_fd_handle(int64_t fd);
int64_t bx_fd_of(int64_t h);
int64_t bx_fd_take(int64_t h);
int64_t bx_fd_hold(int64_t h);
void bx_fd_let(void);
void bx_fd_unused(int64_t fd);
void bx_cmd_close_input(int64_t id);

// ---------------------------------------------------------------- strings

// A BinX string as a C string (malloc'd, ending in a zero).
static char *c_string(const BxStr *s) {
    char *out = malloc((size_t)s->len + 1);
    if (!out) bx_fatal("out of memory");
    memcpy(out, s->data, (size_t)s->len);
    out[s->len] = 0;
    return out;
}

static void free_strings(char **a) {
    for (char **p = a; *p; p++) free(*p);
    free(a);
}

// The length of the name in "NAME=value".
static size_t name_len(const char *kv, size_t len) {
    const char *eq = memchr(kv, '=', len);
    return eq ? (size_t)(eq - kv) : len;
}

// The program's environment: this program's own (unless `inherit` is 0),
// with `vars` ("NAME=value") added, each replacing one of the same name.
static char **environment(const BxList *vars, int64_t inherit) {
    bx_lock(&bx_env_lock);
    int64_t own = 0;
    if (inherit)
        while (environ[own]) own++;
    char **out = calloc((size_t)(own + vars->len + 1), sizeof *out);
    if (!out) bx_fatal("out of memory");

    int64_t n = 0;
    for (int64_t i = 0; i < own; i++) {
        size_t k = name_len(environ[i], strlen(environ[i]));
        int replaced = 0;
        for (int64_t j = 0; j < vars->len && !replaced; j++) {
            const BxStr *v = (const BxStr *)vars->items[j];
            replaced = name_len(v->data, (size_t)v->len) == k && memcmp(v->data, environ[i], k) == 0;
        }
        if (replaced) continue;
        out[n] = strdup(environ[i]);
        if (!out[n]) bx_fatal("out of memory");
        n++;
    }
    bx_unlock(&bx_env_lock);
    for (int64_t j = 0; j < vars->len; j++) {
        const BxStr *v = (const BxStr *)vars->items[j];
        size_t k = name_len(v->data, (size_t)v->len);
        int replaced = 0; // by a later one
        for (int64_t i = j + 1; i < vars->len && !replaced; i++) {
            const BxStr *w = (const BxStr *)vars->items[i];
            replaced = name_len(w->data, (size_t)w->len) == k && memcmp(w->data, v->data, k) == 0;
        }
        if (!replaced) out[n++] = c_string(v);
    }
    return out;
}

// ---------------------------------------------------------------- the table

typedef struct {
    int64_t id;
    pid_t pid;
    int64_t status; // -1 while it runs (see bx_cmd_status)
    int64_t input;  // the handle of its input's pipe
    int starting;   // `start` or `run` hasn't given it to anybody yet
    int64_t claimed; // the ticket of the `wait` that took it: no other may
    int found_over; // it ended before anybody waited: its input is closed already
    int enough;     // it ended, and what it left behind isn't waited for (bx_cmd_enough)
    // This side of its output and its errors, and how each stands.
    int64_t outs[2];
    enum { UNREAD, READ, DONE } reads[2];
} Child;

static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static Child *children;
static int64_t n_children, cap_children, last_id;

// Under the lock.
static Child *find(int64_t id) {
    for (int64_t i = 0; i < n_children; i++)
        if (children[i].id == id) return &children[i];
    return NULL;
}

// A number that was never given before: for a program about to start, or for a `wait`.
int64_t bx_cmd_ticket(void) {
    pthread_mutex_lock(&lock);
    int64_t t = ++last_id;
    pthread_mutex_unlock(&lock);
    return t;
}

// Under the lock: asks the system, without waiting, whether it ended.
static void refresh(Child *c) {
    if (c->status != -1) return;
    int st = 0;
    pid_t r;
    do {
        r = waitpid(c->pid, &st, WNOHANG);
    } while (r < 0 && errno == EINTR);
    // Something else in this program asked first (a library's C): it ended, nobody knows how.
    if (r < 0 && errno == ECHILD) c->status = 255;
    if (r == c->pid) c->status = WIFSIGNALED(st) ? 1000 + WTERMSIG(st) : WEXITSTATUS(st);
}

// Programs that ended while nobody waited for them: the system keeps each one as
// a zombie until it's asked, and its input takes one of this program's files. So
// each new start asks for those before it. (How they ended stays, for `wait`.)
static void look_after_others(void) {
    int64_t few[32];
    int n;
    do {
        n = 0;
        pthread_mutex_lock(&lock);
        for (int64_t i = 0; i < n_children && n < 32; i++) {
            Child *c = &children[i];
            if (c->claimed || c->found_over) continue;
            refresh(c);
            if (c->status == -1) continue;
            c->found_over = 1;
            few[n++] = c->id;
        }
        pthread_mutex_unlock(&lock);
        for (int i = 0; i < n; i++) bx_cmd_close_input(few[i]);
    } while (n == 32);
}

// Does it run with nobody waiting for it? (Else, once it ended, this sees to it.)
int64_t bx_cmd_alone(int64_t id) {
    pthread_mutex_lock(&lock);
    Child *c = find(id);
    int alone = c && !c->claimed, over = 0;
    if (alone) {
        refresh(c);
        over = c->status != -1;
        if (over) c->found_over = 1;
    }
    pthread_mutex_unlock(&lock);
    if (over) bx_cmd_close_input(id);
    return alone && !over;
}

// ---------------------------------------------------------------- pipes

static void close_pipe(int p[2]) {
    if (p[0] >= 0) close(p[0]);
    if (p[1] >= 0) close(p[1]);
}

// A pipe whose two ends close by themselves in any program started later
// (another process of this program may start one at the same moment).
static int new_pipe(int p[2]) {
    p[0] = p[1] = -1;
#if defined(__linux__)
    return pipe2(p, O_CLOEXEC);
#else
    if (pipe(p) < 0) return -1;
    fcntl(p[0], F_SETFD, FD_CLOEXEC);
    fcntl(p[1], F_SETFD, FD_CLOEXEC);
    return 0;
#endif
}

static void no_wait(int fd) {
    int fl = fcntl(fd, F_GETFL);
    if (fl >= 0) fcntl(fd, F_SETFL, fl | O_NONBLOCK);
}

// ---------------------------------------------------------------- finding it

/*
  Why the program couldn't start is found here, before starting it, and
  not only from posix_spawn: where it can't tell (an emulator turns the
  vfork glibc uses into a fork, as Docker does for Intel images on an ARM
  Mac), the program would just exit with 127, and BinX's NotFound,
  Forbidden and Unavailable would turn into a mysterious exit code.
*/

// `name` in `folder` ("" for as it is), as one path the caller frees.
static char *in_folder(const char *folder, const char *name, size_t len) {
    size_t f = strlen(folder);
    char *p = malloc(f + len + 2);
    if (!p) bx_fatal("out of memory");
    if (f) {
        memcpy(p, folder, f);
        p[f] = '/';
    }
    memcpy(p + (f ? f + 1 : 0), name, len);
    p[(f ? f + 1 : 0) + len] = 0;
    return p;
}

// `p` from the root (the program starts in its own folder, so a path
// relative to this one's wouldn't do), freeing `p`.
static char *absolute(char *p) {
    if (p[0] == '/') return p;
    char here[4096];
    if (!getcwd(here, sizeof here)) return p;
    char *full = in_folder(here, p, strlen(p));
    free(p);
    return full;
}

// 0 when `path` is a file that may run, else why not (ENOENT, EACCES).
static int runnable(const char *path) {
    struct stat st;
    if (stat(path, &st) < 0) return errno == ENOENT || errno == ENOTDIR ? ENOENT : errno;
    if (!S_ISREG(st.st_mode) || access(path, X_OK) < 0) return EACCES;
    return 0;
}

/*
  The path to start `program` from, as execvp finds it: as it is when it
  has a "/", else the first match in this program's PATH. A relative one
  is relative to `folder` (the program starts there). NULL with `*why` set
  when there's none that may run.
*/
static char *find_program(const char *program, const char *folder, int *why) {
    const char *base = folder ? folder : "";
    if (strchr(program, '/')) {
        char *p = program[0] == '/' ? in_folder("", program, strlen(program))
                                    : in_folder(base, program, strlen(program));
        *why = runnable(p);
        if (*why == 0) return absolute(p);
        free(p);
        return NULL;
    }
    char *own = bx_env_copy("PATH");
    const char *path = own && *own ? own : "/usr/bin:/bin";
    int seen_denied = 0;
    for (const char *at = path;;) {
        const char *end = strchr(at, ':');
        size_t n = end ? (size_t)(end - at) : strlen(at);
        // An empty entry is the current folder.
        char *dirname = n ? in_folder("", at, n) : in_folder("", ".", 1);
        char *full = dirname[0] == '/' ? in_folder(dirname, program, strlen(program)) : NULL;
        if (!full) {
            char *rel = in_folder(base, dirname, strlen(dirname));
            full = in_folder(rel, program, strlen(program));
            free(rel);
        }
        free(dirname);
        int r = runnable(full);
        if (r == 0) {
            *why = 0;
            free(own);
            return absolute(full);
        }
        if (r == EACCES) seen_denied = 1;
        free(full);
        if (!end) break;
        at = end + 1;
    }
    free(own);
    *why = seen_denied ? EACCES : ENOENT;
    return NULL;
}

// E2BIG when the arguments and environment are more than the system
// starts a program with, else 0.
static int too_big(char **argv, char **envp) {
    long max = sysconf(_SC_ARG_MAX);
    size_t total = 0;
    for (int k = 0; k < 2; k++) {
        for (char **s = k ? envp : argv; *s; s++) {
            size_t n = strlen(*s) + 1;
#ifdef __linux__
            // Linux also limits each one (MAX_ARG_STRLEN: 32 pages).
            if (n > 32 * 4096) return E2BIG;
#endif
            total += n + sizeof(char *);
        }
    }
    return max > 0 && total > (size_t)max ? E2BIG : 0;
}

// ---------------------------------------------------------------- starting

/*
  Starts `program` with `args`, in the folder `dir` ("" for this program's),
  with `vars` in its environment (and this program's own unless `inherit` is
  0). The program is looked up in PATH unless it has a "/".

  Gives [id, output, errors]: its id in the table, and this side of the
  pipes of its standard output and error. On failure, [-errno].

  The id is `ticket`, known before the program starts: so somebody can watch over it
  from its first moment (std/command.bx, goes_with).
*/
void *bx_cmd_start(int64_t ticket, const BxStr *program, const BxList *args, const BxList *vars, int64_t inherit,
                   const BxStr *dir) {
    // Writing to a program that ended must fail, not end this one (the
    // program itself starts with the default: see below).
    signal(SIGPIPE, SIG_IGN);
    // And how a program ended must be there to ask for. (Who started this one may have
    // chosen to ignore it: on Linux that's handed on.)
    signal(SIGCHLD, SIG_DFL);
    look_after_others();

    BxList *out = bx_list_new(0, 0);
    char *asked = c_string(program);
    int allowed = bx_act(ACT_RUN, asked);
    free(asked);
    if (!allowed) {
        bx_list_push(out, (void *)(intptr_t)-EACCES, LIST_VALS);
        return out;
    }
    int in[2] = {-1, -1}, o[2] = {-1, -1}, e[2] = {-1, -1};
    if (new_pipe(in) < 0 || new_pipe(o) < 0 || new_pipe(e) < 0) {
        int err = errno;
        close_pipe(in);
        close_pipe(o);
        close_pipe(e);
        bx_list_push(out, (void *)(intptr_t)-err, LIST_VALS);
        return out;
    }

    char *path = c_string(program);
    char **argv = calloc((size_t)args->len + 2, sizeof *argv);
    if (!argv) bx_fatal("out of memory");
    argv[0] = c_string(program);
    for (int64_t i = 0; i < args->len; i++) argv[i + 1] = c_string((const BxStr *)args->items[i]);
    char **envp = environment(vars, inherit);
    char *folder = dir->len ? c_string(dir) : NULL;

    posix_spawn_file_actions_t fa;
    posix_spawn_file_actions_init(&fa);
    posix_spawn_file_actions_adddup2(&fa, in[0], 0);
    posix_spawn_file_actions_adddup2(&fa, o[1], 1);
    posix_spawn_file_actions_adddup2(&fa, e[1], 2);
    // The _np name works on every macOS and glibc BinX supports; macOS 26
    // renamed it (POSIX 2024), and keeps the old one.
#if defined(__clang__)
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
#endif
    if (folder) posix_spawn_file_actions_addchdir_np(&fa, folder);
#if defined(__clang__)
#pragma clang diagnostic pop
#endif

    // The program starts with the default handling of every signal (this
    // one ignores SIGPIPE), none of them blocked.
    posix_spawnattr_t at;
    posix_spawnattr_init(&at);
    sigset_t all, none;
    sigfillset(&all);
    sigemptyset(&none);
    posix_spawnattr_setsigdefault(&at, &all);
    posix_spawnattr_setsigmask(&at, &none);
    short flags = POSIX_SPAWN_SETSIGDEF | POSIX_SPAWN_SETSIGMASK;
#ifdef POSIX_SPAWN_CLOEXEC_DEFAULT
    // macOS: the program gets only the three files given above. Its pipes
    // are made in two steps there (pipe, then close-on-start), so a program
    // started by another thread in between would otherwise keep one open.
    flags |= POSIX_SPAWN_CLOEXEC_DEFAULT;
#endif
    posix_spawnattr_setflags(&at, flags);

    // Found first (see "finding it"), then started from where it was found.
    int rc = 0;
    char *found = find_program(path, folder, &rc);
    if (rc == 0) rc = too_big(argv, envp);
    pid_t pid = -1;
    if (rc == 0) rc = posix_spawn(&pid, found, &fa, &at, argv, envp);
    free(found);

    posix_spawn_file_actions_destroy(&fa);
    posix_spawnattr_destroy(&at);
    free(path);
    free(folder);
    free_strings(argv);
    free_strings(envp);

    // The program's ends of the pipes are its own now.
    close(in[0]);
    close(o[1]);
    close(e[1]);
    if (rc != 0) {
        close(in[1]);
        close(o[0]);
        close(e[0]);
        bx_list_push(out, (void *)(intptr_t)-rc, LIST_VALS);
        return out;
    }

    no_wait(in[1]);
    no_wait(o[0]);
    no_wait(e[0]);

    pthread_mutex_lock(&lock);
    if (n_children == cap_children) {
        cap_children = cap_children ? cap_children * 2 : 16;
        children = realloc(children, (size_t)cap_children * sizeof *children);
        if (!children) bx_fatal("out of memory");
    }
    children[n_children++] = (Child){.id = ticket, .pid = pid, .status = -1, .input = bx_fd_handle(in[1]), .starting = 1, .outs = {o[0], e[0]}};
    pthread_mutex_unlock(&lock);

    bx_list_push(out, (void *)(intptr_t)ticket, LIST_VALS);
    bx_list_push(out, (void *)(intptr_t)o[0], LIST_VALS);
    bx_list_push(out, (void *)(intptr_t)e[0], LIST_VALS);
    return out;
}

// ---------------------------------------------------------------- input

// The handle of its input, or -1 when there is no such program. `over`: whether
// its input is closed because it ended.
static int64_t input_of(int64_t id, int *over) {
    pthread_mutex_lock(&lock);
    Child *c = find(id);
    int64_t h = c ? c->input : -1;
    if (over) *over = c && c->found_over;
    pthread_mutex_unlock(&lock);
    return h;
}

/*
  Writes `data` to its input, from `off` on: how far it got (its length when
  all is written), -1 when its input is closed on this side (or the program
  was waited for), -2 when it doesn't read any more (it closed its input, or
  ended). When the program must read first, bx_io_wait_needed() says so: the
  caller parks, then goes on from there.
*/
int64_t bx_cmd_write(int64_t id, const BxStr *data, int64_t off) {
    int over;
    int64_t h = input_of(id, &over), closed = over ? -2 : -1;
    for (;;) {
        if (off >= data->len) return bx_fd_of(h) < 0 ? closed : off;
        int64_t fd = bx_fd_hold(h);
        if (fd < 0) return closed;
        ssize_t n = write((int)fd, data->data + off, (size_t)(data->len - off));
        int why = errno;
        bx_fd_let();
        errno = why;
        if (n > 0) {
            off += n;
        } else if (n < 0 && errno == EAGAIN) {
            if (bx_fd_wait(fd, 1)) return off;
        } else if (!(n < 0 && errno == EINTR)) {
            return -2;
        }
    }
}

// Closes its input: it reads the end. Once only, whichever copy asks.
void bx_cmd_close_input(int64_t id) {
    int64_t fd = bx_fd_take(input_of(id, NULL));
    if (fd < 0) return;
    bx_fd_unused(fd);
    bx_fd_forget(fd);
    close((int)fd);
}

// ---------------------------------------------------------------- output

static _Thread_local char cmd_buf[65536]; // per worker thread, reused

// May the caller read `fd`, an output of program `id`? 1 for the first that asks: it
// closes it too (bx_cmd_close_output). 0 for any other, and for a number that isn't one.
int64_t bx_cmd_take_output(int64_t id, int64_t fd) {
    int mine = 0;
    pthread_mutex_lock(&lock);
    Child *c = find(id);
    for (int i = 0; c && i < 2; i++)
        if (c->outs[i] == fd && c->reads[i] == UNREAD) {
            c->reads[i] = READ;
            mine = 1;
        }
    pthread_mutex_unlock(&lock);
    return mine;
}

// Under the lock: who reads its outputs looks again.
static void wake_readers(const Child *c) {
    for (int i = 0; i < 2; i++)
        if (c->reads[i] == READ) bx_fd_kick(c->outs[i]);
}

/*
  A program may end and leave another behind that still has its outputs open
  (`sh -c "server &"`). They'd never end, so after a moment `wait` says it's enough:
  what the program itself wrote is all in the pipe by then, and the reader stops as soon
  as that's empty. Called again until it has (1): it may have looked just before.
*/
int64_t bx_cmd_enough(int64_t id) {
    pthread_mutex_lock(&lock);
    Child *c = find(id);
    int over = !c || (c->reads[0] == DONE && c->reads[1] == DONE);
    if (!over) {
        c->enough = 1;
        wake_readers(c);
    }
    pthread_mutex_unlock(&lock);
    return over;
}

static int left_open(int64_t id) {
    pthread_mutex_lock(&lock);
    Child *c = find(id);
    int enough = !c || c->enough; // (gone from the table: nobody can ask for the rest)
    pthread_mutex_unlock(&lock);
    return enough;
}

// The next bytes the program wrote to `fd`; NULL once it closed it (or
// ended), and when there are none yet: bx_io_wait_needed() then says so, and
// the caller parks and asks again. Only `collect` reads it, once, then closes it.
void *bx_cmd_read(int64_t id, int64_t fd) {
    for (;;) {
        ssize_t n = read((int)fd, cmd_buf, sizeof cmd_buf);
        if (n > 0) return bx_str_from(cmd_buf, (int64_t)n);
        if (n < 0 && errno == EAGAIN) {
            if (left_open(id)) return NULL;
            if (bx_fd_wait(fd, 0)) return NULL;
        } else if (!(n < 0 && errno == EINTR)) {
            return NULL;
        }
    }
}

void bx_cmd_close_output(int64_t id, int64_t fd) {
    pthread_mutex_lock(&lock);
    Child *c = find(id);
    for (int i = 0; c && i < 2; i++)
        if (c->outs[i] == fd) c->reads[i] = DONE;
    pthread_mutex_unlock(&lock);
    bx_fd_forget(fd);
    close((int)fd);
}

// ---------------------------------------------------------------- the end

/*
  Whether it ended, without waiting: -1 while it runs, its exit code (0 to
  255) once it exited, 1000 + the signal's number when a signal ended it,
  -2 when there is no such program (it was waited for).
*/
int64_t bx_cmd_status(int64_t id) {
    pthread_mutex_lock(&lock);
    Child *c = find(id);
    int64_t status = -2;
    if (c) {
        refresh(c);
        status = c->status;
    }
    pthread_mutex_unlock(&lock);
    return status;
}

// 1 for the first `wait` (it then owns the program's outputs), 0 for any
// other, at the same time or after. `ticket` is that wait's own number.
int64_t bx_cmd_claim(int64_t id, int64_t ticket) {
    pthread_mutex_lock(&lock);
    Child *c = find(id);
    int64_t first = c && !c->claimed;
    if (first) c->claimed = ticket;
    pthread_mutex_unlock(&lock);
    return first;
}

// `start` is done: whoever called it has the program now.
void bx_cmd_given(int64_t id) {
    pthread_mutex_lock(&lock);
    Child *c = find(id);
    if (c) c->starting = 0;
    pthread_mutex_unlock(&lock);
}

// Is it lost when the process that called `start`, `run` or the `wait` with this ticket
// ends now? Not when it was given to somebody, or when another one waits for it.
int64_t bx_cmd_lost(int64_t id, int64_t ticket) {
    pthread_mutex_lock(&lock);
    Child *c = find(id);
    int64_t lost = c && (c->claimed ? c->claimed == ticket : c->starting);
    pthread_mutex_unlock(&lock);
    return lost;
}

// Its process id as the system knows it, or -1 once it was waited for.
int64_t bx_cmd_pid(int64_t id) {
    pthread_mutex_lock(&lock);
    Child *c = find(id);
    int64_t pid = c ? c->pid : -1;
    pthread_mutex_unlock(&lock);
    return pid;
}

// Sends `sig` (15 asks it to stop, 9 makes it) while it runs; never to a
// process that ended, whose id the system may have given again.
void bx_cmd_signal(int64_t id, int64_t sig) {
    pthread_mutex_lock(&lock);
    Child *c = find(id);
    if (c) {
        refresh(c);
        if (c->status == -1) kill(c->pid, (int)sig);
    }
    pthread_mutex_unlock(&lock);
}

// `wait` took how it ended: it leaves the table (its input closed, and the outputs that
// nobody came to read).
void bx_cmd_release(int64_t id) {
    bx_cmd_close_input(id);
    Child gone = {.reads = {DONE, DONE}};
    pthread_mutex_lock(&lock);
    Child *c = find(id);
    if (c) {
        gone = *c;
        wake_readers(c); // they find it gone, and stop
        *c = children[--n_children];
    }
    pthread_mutex_unlock(&lock);
    for (int i = 0; i < 2; i++)
        if (gone.reads[i] == UNREAD) bx_cmd_close_output(id, gone.outs[i]);
}

// The reason a start failed, from its errno.
void *bx_cmd_reason(int64_t err) {
    const char *s = strerror((int)err);
    return bx_str_from(s, (int64_t)strlen(s));
}
