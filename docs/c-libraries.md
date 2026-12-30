# Using C libraries

Most of what has been written for computers in fifty years is in C: image formats, hardware, science, the database nobody made a package for. A BinX package can bring C code and offer it as ordinary BinX functions. Whoever uses the package never sees any C.

If BinX can already do it, write it in BinX: [BinX's checks don't reach inside C](#what-c-can-do-to-a-program).

## A first package

A package called `checksum`, with one C function. Its C files go in the folder `c`:

```
checksum/
  binx.json
  checksum.bx
  c/checksum.c
```

`checksum.bx` declares the C function with `extern fn`, and offers a BinX function that uses it:

```
extern fn sum_bytes(data: Bytes) -> Int

// The sum of every byte, as old file formats use it to notice damage.
fn of(data: Bytes) -> Int {
  sum_bytes(data)
}
```

`c/checksum.c` has the function itself. `binx.h` is written by BinX:

```c
#include "binx.h"

int64_t sum_bytes(binx_bytes data) {
    int64_t sum = 0;
    for (size_t i = 0; i < data.len; i++) sum += data.data[i];
    return sum;
}
```

A program uses it like any package:

```
import checksum

fn main() {
  print("{checksum.of("Montreal".to_bytes())}")   // 834
}
```

An `extern fn` can only be called in the file that declares it, so a package always decides what it offers and how.

**A project needs the package allowed.** `binx add` says that it brings C code and asks; the answer is in the project's `binx.json`, and without it nothing builds:

```json
"permissions": {
  "checksum": ["c"]
}
```

Your own project can have C too, in its own folder `c` next to `binx.json`. It needs no permission.

## What crosses over

Only plain values. `binx.h` has the exact shape each of your functions must have, taken from the `extern fn` lines, so **C that doesn't agree with its declaration doesn't compile**.

| In BinX | As a parameter in C | As the result in C |
|---|---|---|
| `Int` | `int64_t` | `int64_t` |
| `Float` | `double` | `double` |
| `Bool` | `bool` | `bool` |
| `String` | `binx_text`: `data` and `len`, with a 0 after the text | `binx_result` |
| `Bytes` | `binx_bytes`: `data` and `len`, no 0 after them | `binx_result` |
| `Int?`, `Float?`, `Bool?` | a pointer, `NULL` for `none` | returns `bool` (is there a value?) and writes it through a last parameter |
| `String?`, `Bytes?` | as above, with `data` `NULL` for `none` | `binx_result`, `binx_none()` for `none` |
| nothing | | `void` |

Lists, Maps and your own types don't cross: send their parts, or JSON.

**Giving text or bytes back**: `binx_give(data, len)` copies them. What you allocated stays yours to free:

```c
binx_result shout(binx_text text) {
    char *big = malloc(text.len + 1);
    for (size_t i = 0; i < text.len; i++) big[i] = toupper((unsigned char)text.data[i]);
    binx_result answer = binx_give(big, text.len);
    free(big);
    return answer;
}
```

**Something that can be missing** is a `?`, and failures are made in BinX, where the message belongs:

```c
bool first_number(binx_text text, int64_t *found) {
    const char *p = text.data;
    while (*p && !isdigit((unsigned char)*p)) p++;
    if (!*p) return false;
    *found = strtoll(p, NULL, 10);
    return true;
}
```

```
extern fn first_number(text: String) -> Int?

fn order_number(subject: String) -> Int! {
  match first_number(subject) {
    some(n) -> n
    none -> Invalid("there's no order number in \"{subject}\"")
  }
}
```

**What BinX checks** when C answers: a `String` must be UTF-8, and a type without `?` must have a value. If not, the process stops with a message that names the function. For text you can't be sure of, declare `Bytes` and use `to_string()`.

**What the C must keep to**: read what it's given, never write to it, and don't keep a pointer to it after returning. Copy what you need later.

## Settings

In the package's own `binx.json`, all optional:

```json
"c": {
  "libraries": ["z"],
  "frameworks": ["CoreServices"],
  "defines": ["WIDTH=8"],
  "parallel": true
}
```

| Setting | What it does |
|---|---|
| `"libraries"` | Libraries installed on the computer, by the name after `-l`: `"z"` is zlib. The program can then only be built on the system it's for, not with `--target`. To avoid that, put the library's own `.c` files in `c/` |
| `"frameworks"` | A Mac's own libraries, by their name in `/System/Library/Frameworks`: `"WebKit"`, `"CoreServices"`. On Linux they're left out, so one package can serve both: put the code that uses them between `#ifdef __APPLE__` and `#endif` |
| `"defines"` | Names the C code is compiled with, like `-D` |
| `"parallel"` | `true`: these functions may run on several cores at once. Without it they run **one at a time**, because much C keeps things in shared variables. Set it when every function works only with what it's given |

There's no setting for other compiler options: some of them run programs, and a package mustn't do that while you build.

**A long call keeps its core.** While C runs, BinX can't let another process have a turn on that core. The other cores go on.

## A library that's installed: zlib

```json
{
  "name": "adler",
  "edition": "2027",
  "c": {"libraries": ["z"], "parallel": true}
}
```

```
extern fn adler(data: Bytes) -> Int

fn of(data: Bytes) -> Int {
  adler(data)
}
```

```c
#include <zlib.h>
#include "binx.h"

int64_t adler(binx_bytes data) {
    return (int64_t)adler32_z(adler32(0, NULL, 0), data.data, data.len);
}
```

`adler.of("Montreal".to_bytes())` is `242615107`, computed by zlib.

## Waiting for something that C has

Some C code hands out a *file descriptor*: a number for something that will have news later, like the changes in a folder (`inotify`), a serial port, or the connection of a database's library. Don't wait in C, and don't ask again and again. `os.descriptor(fd)` lets a process sleep until the system says that there is something, and thousands of other processes go on meanwhile:

```
import os

extern fn port_open(path: String) -> Int
extern fn port_read() -> String

fn listen(path: String) -> ! {
  let port = os.descriptor(port_open(path))?
  while port.readable() {
    print(port_read())
  }
}
```

| | |
|---|---|
| `readable()`, `writable()` | Waits until a read, or a write, in C has no need to wait. Also true when the other side has closed: the read says so |
| `readable_within(ms)`, `writable_within(ms)` | The same, at most so long: `false` when the time is up |
| `close()` | Ends the waiting, that of other processes too: they get `false`. The descriptor itself stays open, C closes it |
| `is_open()` | Whether `close()` wasn't called yet |

- The C opens it with `O_NONBLOCK`, so that a read that finds nothing says so instead of waiting.
- C doesn't have to read all there is: what is left makes the next `readable()` true at once.
- The wait ends by itself when the process that called `os.descriptor` crashes or is stopped.
- It's `Invalid` when the number isn't open, and for [isolated](#in-a-program-of-its-own-isolated) C: its numbers belong to another program.

## Memory that C keeps for each thread

Any thread of the program may run your function, and several at the same time. A buffer that's `static` would be shared by all of them, so C code often gives each thread its own. For a large one, keep only a pointer and ask for the memory at the first use:

```c
static __thread uint8_t *room;

if (room == NULL) room = malloc(500000);
```

The array itself (`static __thread uint8_t room[500000]`) works too, but on Linux every thread pays for it when it starts, also those that never call your function.

## What C can do to a program

BinX code can't corrupt memory. C can, and nothing written in C is held by BinX's rules. So:

| Risk | What holds it |
|---|---|
| C that comes in without you noticing | `binx add` asks, `binx.json` must allow it, and `binx check --permissions` lists every C function. `binx sbom` marks packages with C code |
| Someone changing the C later | `binx.lock`'s checksum covers every file in `c/`, and the build uses no others from the package |
| C doing what the package may not (`"permissions"`) | [The sandbox](sandbox.md). C can call the system by itself, so `"permissions"` can't stop it. The sandbox is the system's own, and holds C too |
| A mistake with memory | [`"isolated"`](#in-a-program-of-its-own-isolated) keeps it out of your program. `binx test --sanitize address` watches the package's C as well, and names the line. Without it, a crash says whose C it was |

**A crash in C stops the whole program**, not one process: it may have damaged any of its memory. Unless it runs somewhere else:

## C that a Linux program can't have inside

On Linux, BinX makes a program of one file, with the C library in it. A few calls of that library load more of it while the program runs, and in such a program they can crash: the names of users and groups (`getpwuid_r`, `getgrgid_r`), and opening a library (`dlopen`). The build stops and names the call. Two ways out:

- **Do it another way in the C.** The names of users are lines of `/etc/passwd`, and those of groups are in `/etc/group`.
- **Build with [`--system-libc`](deploying.md)**, for a program that runs only where the system has that library.

On a Mac the same C works, so run a package's tests on Linux too before you publish it.

## In a program of its own: `"isolated"`

```json
"c": "isolated"
```

In your project's `binx.json`, this runs the C of every package in a helper, a second program that BinX starts and ends with yours. Nothing changes in the code, nor in the package:

- **A crash there stops only the BinX process that made the call**, with a message that names the function. The rest goes on, a [supervisor](concurrency.md) can start that process again, and the next call gets a new helper. What the C kept in its variables starts again too.
- **C can't touch your program's memory**, not even by mistake: it gets a copy of what the call sends.
- **The helper is under the same [sandbox](sandbox.md)** as the program.

It costs time: about 5 µs for a call that takes 0.01 µs inside the program (measured on an Apple M-series Mac). For resizing a photo that's nothing; for a million small calls it's five seconds. A package whose C is `"parallel"` gets a helper for each core.

With settings of your own C beside it, write `"c": {"packages": "isolated"}`. Your own C always runs inside your program. So does everything under `--sanitize`, which watches one program.

## No C at all: `"forbidden"`

For a program where that matters:

```json
"c": "forbidden"
```

Any package that brings some then stops the build, whatever `"permissions"` says. If your project has C of its own and settings for it, write `"c": {"packages": "forbidden"}`.

## Not yet

- **C++, Rust and assembly** in `c/`: only `.c` files are compiled.
- **C calling back into BinX**, and handles that live in C between calls (a pointer can't cross; keep a table in C and give its number).
- **The interpreter and the playground** have no C: use `binx run` or `binx build`.
