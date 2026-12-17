# Concurrency

BinX runs code in **lightweight processes**, in the spirit of Erlang and Go. A process is far cheaper than an operating-system thread: a million of them fit in about 320 MB. You write ordinary code that looks blocking, and there's no `async`/`await`.

## Starting processes

```
fn greet(name: String) {
  print("hello, {name}")
}

fn main() {
  spawn greet("Ana")
  spawn greet("Rui")
}
```

- `spawn f(args)` starts `f(args)` as a new process and continues at once.
- Only your own functions can be spawned.
- The program ends when `main` returns. Other processes still running at that point stop with it. To wait for them, have them report on a channel (below).

## Channels

Processes share nothing. They communicate by sending values through channels:

```
fn square_all(input: Channel[Int], output: Channel[Int]) {
  for n in input {              # until input is closed and empty
    output.send(n * n)
  }
  output.close()
}

fn main() {
  let input: Channel[Int] = channel()
  let output: Channel[Int] = channel()
  spawn square_all(input, output)
  for n in 1..4 {
    input.send(n)
  }
  input.close()
  for sq in output {
    print(sq)                 # 1, 4, 9
  }
}
```

| Operation | Meaning |
|---|---|
| `let ch: Channel[T] = channel()` | A new channel carrying `T` values |
| `ch.send(x)` | Adds a message. Never waits: channels have no fixed capacity. Sending on a closed channel stops the process. |
| `ch.receive() -> T?` | Waits for the next message. `none` once the channel is closed and empty. |
| `for x in ch` | Receives until the channel is closed and empty |
| `ch.close()` | No more messages. Waiting receivers wake up with `none`. |

Values are **copied** when they're sent and when they're passed to `spawn`. Afterwards the sender and the receiver each have their own data, so two processes can never change the same value. Data races, and the locks to prevent them, don't exist in BinX code.

## Waiting without blocking

Network operations (`conn.read()`, `server.accept()`), `time.sleep` and `ch.receive()` look blocking, but they only park the calling process. The thread carries on running other processes, and the parked process resumes when its socket is ready, its timer fires or a message arrives. Ten thousand idle connections cost ten thousand small processes, not ten thousand threads.

## Crashes stay inside their process

When a process panics (overflow, a bad index, division by zero, a bad string slice, stack overflow), only that process stops, as in Erlang:

```
panic: list index out of bounds: the index is 7, but the list has 5 items (indexes 0 to 4) (at server.bx:42)
  --> server.bx:42:21
   |
42 |   let user = users[id]
   |                    ^^
   = help: a list's indexes go from 0 to `len() - 1`: check `i < xs.len()` first, or loop with `for x in xs`
       this process stopped; the rest of the program goes on
```

The runtime releases every value the process was holding and closes the sockets it had open, so nothing leaks. In a web server, one request that triggers a bug produces one dropped connection, and every other connection keeps going.

A panic in `main` ends the whole program with exit status 101.

## Knowing when a process ends, and why

`spawn` used as a value gives a `Process`. The [`process`](stdlib.md#process-know-when-processes-end-and-restart-them) module waits for it, or watches it (a monitor, as in Erlang):

```
import process

fn main() {
  let worker = spawn import_orders("orders.csv")
  match worker.wait() {
    Finished -> print("imported")
    Crashed(message) -> print("the import stopped: {message}")
  }
}
```

- `p.wait()` waits until the process has ended and gives `Finished` or `Crashed(message)`, the message with its file and line. Any number of processes can wait for the same one, and waiting for one that ended long ago answers at once.
- `p.watch(exits)` sends the same answer to a `Channel[process.Exit]` once the process ends, so one channel can hear about many processes.
- A `Process` is a value like a channel: keep it in a list, pass it to another process, send it on a channel. Copies refer to the same process.
- `spawn f(args)` on its own line, as before, keeps no handle and costs nothing extra.

## Supervisors: restart what crashes

"Let it crash" works because someone notices and restarts. `process.supervise` does that, as an Erlang supervisor does:

```
import process

fn main() {
  let config = load_config()
  let result = process.supervise([
    spawn mailer(config),
    spawn importer(config),
  ])
  match result {
    Finished -> print("all done")
    Crashed(message) -> panic(message)
  }
}
```

- When a child crashes, it's started again: the same function, with the arguments it was first given (a `Process` keeps its own copy of them; `p.restart()` does this by hand).
- `supervise` returns `Finished` once every child has finished normally.
- **It gives up when restarting doesn't help:** after 5 restarts within 10 seconds it stops restarting and returns `Crashed`, with the last crash. Something is wrong that a restart won't fix (the database is gone, the config is broken), and looping forever would hide it. `process.supervise_with(children, max_restarts, seconds)` sets your own limit.
- **Trees:** run a supervisor in a process of its own, and `panic` when it gives up, to have a supervisor above restart the whole group.
- **Not yet:** when a supervisor gives up, the children still running keep running (stopping a process from outside, and links, are next on the [roadmap](roadmap.md)).

## Deadlock detection

If every process is waiting on a channel, and no socket or timer can ever wake one, the program stops instead of hanging:

```
panic: deadlock: every process is waiting on a channel, and nothing can wake them
```

## How it works

- **M:N scheduling.** BinX starts one worker thread per CPU core (change this with `BINX_WORKERS`; see [cli.md](cli.md)) and spreads processes across them. Each worker has its own run queue. An idle worker steals up to 64 processes from a busy one.
- **Small, growable stacks.** A process starts with a 256-byte stack, and its record is 72 bytes. Every function checks for stack room on entry with two instructions. When the stack runs out, it's moved to a block twice as large. BinX has no pointers into the stack, so moving is always safe. A stack can grow up to 1 GB; past that the process stops with `stack overflow (is there a function that calls itself forever?)`.
- **Preemption without counters.** A monitor thread checks the workers every 10 ms. When one process has run for a whole time slice, the monitor lowers that worker's stack limit. The process's next function call or loop turn then fails the stack check it was already doing and yields. A busy loop can't freeze the other processes, and normal code pays nothing extra.
- **Compute functions on their own stack.** Functions that only compute (numbers, true/false and lists of them) are compiled by LLVM, the optimizer behind C's clang and Rust. LLVM code can't have its stack moved, so a process calling one switches to a large, fixed compute stack: 16 MB of address space, of which only the pages actually used take memory. Those functions check the time slice every 4,096 loop turns and on entry to recursive functions, so they stay preemptible too.
- **`--no-preempt`.** Turns time slicing off for the whole program: processes switch only when they wait or finish, like Rust's tokio. See [cli.md](cli.md).
- **I/O with kqueue (macOS) or epoll (Linux).** Each worker waits on its own network events and timers, so there's no single shared I/O queue to fight over.
- **Memory without atomics.** A process's values are only ever touched by one thread at a time, so reference counting uses plain, cheap instructions. Channels and Process handles are the only shared objects.
- **Freed memory goes back to whoever needs it.** Each worker keeps its own lists of free memory blocks, so allocating takes no lock. When one worker frees much more than it allocates (a process starts short-lived ones that finish elsewhere), it hands the surplus to a shared pool, 256 blocks at a time, where the other workers take it back. 960,000 short processes run in under 48 MB (a test checks it).

## Performance

The same programs on the same M1 Mac (details in `bench/compare/README.md`):

| 1,000,000 processes alive at once | Total time | Peak memory |
|---|---|---|
| **BinX** | **0.95 s** | **323 MB** |
| Rust + tokio | 1.05 s | 501 MB |
| Go | 2.15 s | 2.6 GB |
| Erlang/OTP 29 | 2.50 s | 2.4 GB |
| Elixir 1.20 | 2.92 s | 2.5 GB |

| JSON web server, 2,000 connections | Requests/s | Memory |
|---|---|---|
| **BinX** | **128,600** | **5 MB** |
| Rust + tokio | 114,900 | 34 MB |
| Go (`net/http`) | 93,800 | 76 MB |
| Erlang/OTP 29 | 86,200 | 154 MB |
| Elixir 1.20 | 86,500 | 170 MB |
