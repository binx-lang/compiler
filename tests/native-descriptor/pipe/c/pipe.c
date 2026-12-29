// Pipes that the C has, for os.descriptor (tests/native.rs).
#include <fcntl.h>
#include <unistd.h>
#include "binx.h"

static int ends[8][2];

int64_t pipe_open(int64_t n) {
    if (pipe(ends[n]) != 0) return -1;
    for (int i = 0; i < 2; i++) fcntl(ends[n][i], F_SETFL, O_NONBLOCK);
    return ends[n][0];
}

int64_t pipe_number(int64_t n) { return ends[n][0]; }

int64_t pipe_other(int64_t n) { return ends[n][1]; }

int64_t pipe_say(int64_t n, binx_text t) { return write(ends[n][1], t.data, t.len); }

// Takes at most `most` bytes, and says how many: -1 when there is nothing yet.
int64_t pipe_take(int64_t n, int64_t most) {
    char buf[65536];
    return read(ends[n][0], buf, (size_t)most);
}

void pipe_close(int64_t n, int64_t end) { close(ends[n][end]); }

int64_t file_open(binx_text path) { return open(path.data, O_RDONLY); }
