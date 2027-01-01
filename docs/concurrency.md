# Concurrency

BinX runs code in **lightweight processes**, each isolated from the others. A process is far cheaper than an operating-system thread: a million of them fit in about 353 MB. You write ordinary code that looks blocking, and there's no `async`/`await`.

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
- Any named function can be spawned, yours or a library's, or a function kept in a variable, but not a built-in like `print`.
- The program ends when `main` returns. Other processes still running at that point stop with it. To wait for them, have them report on a channel (below).

## Channels

Processes share nothing. They communicate by sending values through channels:

```
fn square_all(input: Channel[Int], output: Channel[Int]) {
  for n in input {              // until input is closed and empty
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
    print(sq)                 // 1, 4, 9
  }
}
```

| Operation | Meaning |
|---|---|
| `let ch: Channel[T] = channel()` | A new channel carrying `T` values, with no limit |
| `let ch: Channel[T] = channel(1000)` | A channel that holds at most 1000 messages. See [channels with a size](#channels-with-a-size-a-slow-reader-slows-the-writer). |
| `ch.send(x)` | Adds a message. On `channel()` it never waits; on `channel(n)` it waits while n messages are waiting. Sending on a closed channel stops the process. |
| `ch.receive() -> T?` | Waits for the next message. `none` once the channel is closed and empty. |
| `let ch: Channel[T] = channel_named("mailer")` | The channel with that name, shared by the whole program: made by the first call, the same one after. See [names](#names-find-a-service-after-it-restarts). |
| `ch.receive_within(ms)` | The same, but waits at most `ms` milliseconds, and answers `Message(x)`, `TimedOut` or `Closed`. See [time limits](#time-limits-dont-wait-forever). |
| `ch.send_within(x, ms) -> Bool` | The same as `send`, but waits at most `ms` milliseconds for room: `false` when the channel stayed full, and then nothing was sent. See [channels with a size](#channels-with-a-size-a-slow-reader-slows-the-writer). |
| `for x in ch` | Receives until the channel is closed and empty |
| `ch.close()` | No more messages. Waiting receivers wake up with `none`. |

Values are **copied** when they're sent and when they're passed to `spawn`. Afterwards the sender and the receiver each have their own data, so two processes can never change the same value. Data races, and the locks to prevent them, don't exist in BinX code.

**A copy is only made when somebody could notice it.** When nothing reads the value after `ch.send(ticket)`, it's handed over as it is, however big:

```binx
type Ticket {
  table: Int
  items: List[String]
}

fn take_orders(tables: Channel[Int], kitchen: Channel[Ticket]) {
  for table in tables {
    let ticket = Ticket(table, ["latte", "croissant"])
    kitchen.send(ticket)  // nothing reads `ticket` afterwards: no copy
  }
}
```

There's nothing to write for it. If the function does read `ticket` later, the receiver gets a copy, as always. A part that something else still holds, like a list that's also in another variable, is copied, and the rest is handed over.

### When there is nothing to send

A channel can't carry optional values: `Channel[Int?]` is an error, because `none` from a channel means it's closed, and nobody could tell the two apart. Say what happened instead, in one of three ways:

```
// 1. An enum, when there's a reason
enum Reading {
  Celsius(degrees: Int)
  Failed
}

// 2. A type with an optional field, when a value may simply be missing
type Measure {
  sensor: String
  celsius: Int?
}

// 3. A failure, with no type of your own
let users: Channel[String!] = channel()
let missing: String! = NotFound("no user 7")
users.send(missing)
```

## Waiting without blocking

Network operations (`conn.read()`, `server.accept()`), `time.sleep` and `ch.receive()` look blocking, but they only park the calling process. The thread carries on running other processes, and the parked process resumes when its socket is ready, its timer fires or a message arrives. Ten thousand idle connections cost ten thousand small processes, not ten thousand threads.

## Time limits: don't wait forever

A process waiting for something that never comes is stuck, and nobody notices. To be told when work stops moving, use a [landmark](stuck-work.md). To stop waiting, every kind of wait has a version with a time limit, in milliseconds:

| Wait | With a time limit |
|---|---|
| `ch.receive()` | `ch.receive_within(5000)`: `Message(x)`, `TimedOut` or `Closed` |
| `ch.send(x)`, on a full channel | `ch.send_within(x, 50)`: `true` when it went in, `false` when there was no room in time |
| `p.wait()` (a process) | `p.wait_within(5000)`: `none` if it's still running (it keeps running; `stop` it if it should end) |
| several channels at once | [`select`](#waiting-for-the-first-of-several-select), with a line `after 5_000 -> ...` |
| `conn.read()` (`net`, `tls`) | `conn.read_within(5000)`: `none` if nothing arrived; the connection stays open |

```
match quotes.receive_within(200) {
  Message(q) -> print(q)
  TimedOut -> print("no quote within 200 ms")
  Closed -> print("no more quotes")
}
```

`TimedOut` means a message may still come: the channel stays open, and a late message is there for the next read. `Closed` means none ever will.

When the reason doesn't matter, `.value()` gives the message, or `none` for both of the others:

```
let price = prices.receive_within(200).value() ?? 0
```

- With no time limit, use `receive()` or `for x in ch`: they wait as long as it takes, which costs nothing. A doorbell may stay silent for a week.
- The answer's type is written `Received[T]`, for a function that returns it: `fn ask(...) -> Received[Int]`.
- Your own enums can have cases named `Message`, `TimedOut` or `Closed` too: a `match` always means the cases of the value it looks at.

- A message that arrives just as the time runs out is never lost: either `receive_within` returns it, or it stays in the channel for the next `receive`. A test races thousands of them to check.
- `0` (or less) takes only what's already there, without waiting.
- On a closed and empty channel, `receive_within` answers `Closed` at once. Messages sent before the close still come first.
- All these waits, and `time.sleep`, share one timer in the runtime, not one per wait: 200,000 sleeping processes take a quarter of a second, and a server can put a limit on every read.

## Waiting for the first of several: `select`

A process often waits for more than one thing: the next job, the word that it's time to stop, or simply the clock. `select` waits for whichever comes first, and does only that line:

```binx
import process

type Job {
  city: String
}

fn work(jobs: Channel[Job], stop: Channel[Bool]) {
  while true {
    select {
      stop.receive() -> return
      job = jobs.receive() -> {
        match job {
          some(j) -> print("packing the order for {j.city}")
          none -> return  // the channel is closed: no more jobs
        }
      }
      after 5_000 -> print("nothing for 5 seconds")
    }
  }
}

fn main() {
  let jobs: Channel[Job] = channel()
  let stop: Channel[Bool] = channel()
  let worker = spawn work(jobs, stop)
  jobs.send(Job("Laval"))
  jobs.close()
  let _ = worker.wait()
}
```

- **Each line receives from a channel.** The name before `=` is what `receive()` gives, a `T?`: `none` when that channel is closed and empty, so the compiler makes you think of it. Leave the name out when only the moment matters, as with `stop`.
- **`after 5_000 ->`** runs when nothing came for that many milliseconds, counted from the start of this `select`. `after 0` looks at what's there and doesn't wait. Without an `after` line, it waits as long as it takes, which costs nothing.
- **When several have something, the first line wins.** You decide what's urgent by the order you write. That holds between processes too: whoever sends to `stop` and then to `jobs` can count on `stop` being seen first, if its line is above. So put the line that ends the loop **first**: a channel that always has a message, or one that is closed (it answers `none` at once, every time), would keep the lines below it waiting for ever.
- **It gives a value**, like `match`: `let word = select { w = words.receive() -> w ?? "", after 100 -> "late" }` (on one line, a `,` goes between). `return`, `break` and `continue` in a line are those of the function and the loop around it.
- **No message is lost.** Only the line that runs takes a message; those in the other channels stay for the next one who asks. If a process is stopped as a message arrives for it, another one waiting there gets it.

**Why not one channel for everything?** Often that's better: an enum with a case for each kind of news, `NewJob(job)` and `Stop`, is one queue in one order. `select` is for channels that already exist, or whose senders shouldn't know of one another.

**For a socket or a file**, let a process read it and send what arrives to a channel. For one channel and a time limit, `receive_within` says it in fewer words.

## Channels with a size: a slow reader slows the writer

On `channel()`, a writer faster than its reader makes messages pile up, and with enough of them the program runs out of memory. Give the channel a size and the writer waits instead:

```
let jobs: Channel[Order] = channel(1000)   // at most 1000 waiting
spawn read_orders(jobs)                     // reads a file of millions of orders, sends each one
for order in jobs {
  save(order)                               // slower than reading: read_orders waits for room
}
```

- A sender waits only while the channel is full, and goes on as soon as a reader takes a message. Waiting senders are woken in the order they began to wait, and one that finds its room already taken by another process keeps its place in the line.
- **When waiting isn't an option**, `ch.send_within(x, ms)` gives up after `ms` milliseconds, and says so. With `0` it doesn't wait at all. So one visitor with a slow connection can't hold up a whole chat room:

  ```
  // Everybody in the room gets the message. Who can't keep up has to leave.
  for visitor in room {
    if not visitor.messages.send_within(message, 0) {
      visitor.connection.stop()
    }
  }
  ```

  The answer must be used, as any answer: a message that didn't go in is never lost in silence. On a closed channel it fails, like `send`.
- Closing the channel wakes waiting senders: their `send` fails, as any send on a closed channel does. A waiting sender can be stopped (`p.stop()`) like any waiting process.
- A channel that's full while nobody will ever read it is a [deadlock](#deadlock-detection), reported as such.
- `channel(0)` or a negative size stops the program: `a channel's size must be at least 1`.

**Require a size everywhere.** For a service that must never grow without bound, binx.json can make a size mandatory in your code:

```json
"processes": {"channels": "sized"}
```

Then every `channel()` without one is a build error at its line, with the fix in the message. The standard library's and packages' own channels don't count.

## Memory limits: a runaway process is stopped

A bug like a loop that never ends while adding to a list would take all of the server's memory. Give processes a limit and only the faulty one is stopped:

```
import process

fn main() {
  let config = load_config()
  process.limit_memory("256 MB")       // this process, and every one it starts from now on
  let _ = process.supervise([spawn mailer(config), spawn importer(config)])
}
```

```
process stopped: it used more than 256 MB, its memory limit
```

- The size has its unit: `"64 MB"`, `"512 KB"`, `"2 GB"`, `"100 B"`, in any case, with or without a space; `"64M"` works too. Anything else stops the program with a message saying what to write.
- A process over its limit stops as [`stop`](#stopping-a-process) stops it, at its next function call or loop turn, with the reason `it used more than 256 MB, its memory limit`. `wait()` gives `Stopped(reason)`. Going over a limit is a fault, not a decision, so [a supervisor restarts it](#supervisors-restart-what-crashes), like a child that crashed. When `main` goes over its limit, the program ends with exit code 101.
- The limit is inherited: processes started after `limit_memory` get the same one. A process can call `limit_memory` itself for a different size (a report worker that needs `"2 GB"`).
- There's no limit unless you set one: any default would be wrong for some program.
- **For the whole project**, set it once in `binx.json`, with no code:

  ```json
  {
    "name": "shop",
    "processes": {"memory": "256 MB"}
  }
  ```

  Every process starts with that limit, except `main`, which starts everything and usually holds the program's shared data. A process can still call `process.limit_memory` for a different size, and the processes it starts after that get its size. Every build lists the setting:

  ```
  settings:
    every process but `main` starts with a memory limit of 256 MB (binx.json "processes")
  ```

  It costs nothing per process: a million processes take the same time and memory with it as without.

### A limit they share: `together`

A limit for each process doesn't stop 100 workers at 256 MB each from using 25 GB together. Give a group one limit they share:

```
import process

fn importer(files: List[String]) {
  process.share_memory("2 GB")         // this process and the ones it starts from now on, together
  process.limit_memory("256 MB")       // and none of them above 256 MB
  for f in files {
    spawn import_file(f)
  }
}
```

Or for the whole program, in `binx.json`, both at once:

```json
"processes": {"memory": {"each": "256 MB", "together": "2 GB"}}
```

#### Both at once

`each` and `together` are two separate ceilings, and both are always checked: **whichever is reached first applies.**

```json
"processes": {"memory": {"each": "256 MB", "together": "2 GB"}}
```

With 20 worker processes and this setting:

| What happens | Which limit acts | Who is stopped |
|---|---|---|
| One worker leaks and reaches 256 MB while the 20 together hold 1 GB | `each` | that worker: `it used more than 256 MB, its memory limit` |
| Every worker grows a little, to 120 MB each: 2.4 GB together, none above 256 MB | `together` | the one holding the most: `its group went over 2 GB, the memory limit its processes share, and it held the most (130.2 MB)` |
| 20 workers at 90 MB each: 1.8 GB together | neither | nobody |

- Stopping one process frees its memory, so the group is usually back under its limit at once; if it's still over, the next biggest is stopped after that one has ended, never several at the same moment.
- When `each` times the number of processes stays under `together`, the shared limit is never reached: it's a safety net for when more processes run than you expected (a burst of requests, a queue that fills up).
- An `each` at or above `together` would never be reached, since the group's limit stops the process first; the build says so in a note.
- Code can still change both for a process: `process.limit_memory` sets its own ceiling, and `process.share_memory` starts a new group for it and the processes it starts afterwards.
- `main` is outside both when they come from `binx.json`: it starts everything and usually holds the program's shared data. Code in `main` can still call `process.limit_memory` or `process.share_memory` for itself.

#### When a group goes over

- When the group goes over, **the process holding the most is stopped**, usually the one that leaks, not whichever small process happened to cross the line (Linux's out-of-memory killer uses the same rule):

  ```
  process stopped: its group went over 2 GB, the memory limit its processes share, and it held the most (1.4 GB)
  ```

  Only one is stopped at a time: once it has ended and freed its memory, the next one over would be next.
- In `binx.json`, `together` covers every process except `main`, so it's a safety net for the whole program: instead of the system killing the program when memory runs out, one process is stopped and the rest keep running. `"memory": "256 MB"` is short for `{"each": "256 MB"}`.
- A process that calls `share_memory` starts a new group: the processes it starts afterwards join it, and so do the ones they start. A process belongs to one group; calling `share_memory` again moves it to a new one.
- How exact it is: a running process sees the group's remaining room, and its run ends as soon as that is used up, so the group goes over by little (a test with a 16 MB limit stops the leak at 16.0 MB on macOS and 16.1 MB on Linux, on 1 and on 8 threads).
- Cost: nothing when it isn't set. When it's set, every process adds its change to one shared total after each run: a million processes take about 2% longer (0.94 s instead of 0.92 s, same memory), and the web server benchmark is unchanged (about 150,000 requests per second).
- `process.memory()` is the memory the running process holds now, in bytes.
- **What counts:** the values the process holds. A message counts for the process that has it: once sent, it stops counting for the sender, and counts for the reader once received (a reader that keeps a million messages holds them; one that drops each one stays flat). Arguments given to `spawn` count for the new process. The process's stack and a channel's own buffer aren't counted.
- The playground can't measure a process's memory: `process.memory` and `process.limit_memory` need a compiled program (`binx run`).

## How many cores a job may use

A big job can take every core, and the rest of the program then waits its turn. Tell the job how many it may use:

```
import process

fn import_all(files: List[String]) {
  process.share_cores(4)               // this process and every one it starts from now on: 4 cores at most
  for f in files {
    spawn import_file(f)
  }
}
```

Start 10,000 processes there, and at most 4 run at the same moment; the others take turns. The web server beside it keeps the other cores.

- **A process that waits doesn't count.** While one waits for a message, the network or a timer, another one runs in its place. (Work inside C code, such as a big file being read, does count.)
- **`os.cores()` gives the limit** to the processes that have one, so code that splits a job into one part per core makes 4 parts.
- **Leaving some free:** `process.share_cores(os.cores() - 2)`. More than the computer has means all of them, so the same code runs on any computer. Less than 1 stops the process with a message.
- **It can be changed:** call it again in the same process, `process.share_cores(1_000)` to use them all again. But a process stays within the limit it was *started* with: inside a job limited to 4, a process can ask for 2, and asking for 8 leaves it at 4.
- **What already runs isn't touched**, only the process that calls it and the ones it starts afterwards.
- **How many, not which:** the operating system chooses the cores.
- **[Landmarks](stuck-work.md#landmarks) don't count:** the watcher of a landmark set inside the job runs outside the limit, so it can tell you when the job itself is stuck.

**For the whole program**, in `binx.json`:

```json
"processes": {"cores": 4}
```

The program then starts with 4 worker threads, `main` included. The environment variable [`BINX_WORKERS`](settings.md#environment-variables) decides for one run, whatever `binx.json` says.

## Crashes stay inside their process

When a process panics (overflow, a bad index, division by zero, a bad string slice, stack overflow), only that process stops:

```
panic: list index out of bounds: the index is 7, but the list has 5 items (indexes 0 to 4) (at server.bx:42)
  --> server.bx:42:21
   |
42 |   let user = users[id]
   |                    ^^
   = help: a list's indexes go from 0 to `len() - 1`: check `i < xs.len()` first, or loop with `for x in xs`
       this process stopped; the rest of the program goes on
```

The runtime cleans up after it, so nothing leaks, whether the process crashed or was stopped:

| What it held | What happens |
|---|---|
| Values (strings, lists, maps, ...) | released |
| Its stack | freed |
| Sockets, and database connections (they're sockets) | closed |
| [SQLite](sqlite.md) databases that it opened, and statements that it prepared | closed, unless another process used them last |
| TLS (HTTPS) connections | closed, and their encryption state freed, with the certificates that they or a server were given |
| Files | what it wrote is flushed to disk, then the file is closed |
| Its timers (`time.sleep`) | dropped |

**What goes with a process that crashes or is stopped**, wherever it was: the connections and files it used last; a query it was in the middle of, and its transaction, which is undone; a program it was starting or waiting for (`command.run`, `start`, `wait`); the unfinished file of a download (`http.sink`). A connection that `http.serve` gave it, or a WebSocket that it receives from, is its own whoever else writes on it: in a chat, the one process that sends to everybody doesn't keep a visitor's connection open once the visitor's process is gone.

**A process that ends normally** has closed what it opened and forgot: `let f = fs.open(path)`, an early `return`, and the file closes with the process, what was written to it included. Only what is certainly its own closes: what it opened itself, used last, and never handed on, by a channel or a `spawn`, alone or inside another value. A connection it was *given* (`spawn handle(conn)`) stays open, since the one who gave it may still use it: `handle` closes it. Closing at once is still better: the process may go on for a long time.

A file or a connection counts as the process's if that process was the last to use it. A new connection that nobody has read or written yet counts as the process's it was given to, with `spawn handle(conn)` or through a channel, so a handler that crashes before its first read doesn't leave its client waiting. To take back a connection another process used, as a pool does, call [`conn.keep()`](stdlib.md#net-tcp-and-udp). When the whole program ends, however it ends, files still open are flushed too, so a forgotten `close` never loses data. Each row has a test that crashes or stops a process holding it and checks the memory and the data afterwards.

In a web server, one request that triggers a bug produces one dropped connection, and every other connection keeps going.

A panic in `main` ends the whole program with exit status 101.

## Knowing when a process ends, and why

`spawn` used as a value gives a `Process`. The [`process`](stdlib.md#process-know-when-processes-end-and-restart-them) module waits for it, or watches it (a monitor):

```
import process

fn main() {
  let worker = spawn import_orders("orders.csv")
  match worker.wait() {
    Finished -> print("imported")
    Crashed(message) -> print("the import crashed: {message}")
    Stopped(reason) -> print("the import was stopped: {reason}")
  }
}
```

- `p.wait()` waits until the process has ended and gives `Finished`, `Crashed(message)` (the message, up to 16 KB of it, with its file and line at the end) or `Stopped(reason)`. Any number of processes can wait for the same one, and waiting for one that ended long ago answers at once.
- `p.watch(exits)` sends the same answer to a `Channel[process.Exit]` once the process ends, so one channel can hear about many processes. To know which one it was, `p.watch_as(who, ended)`:

```binx
import process

fn pack(order: Int) {
  print("order {order} is packed")
}

fn main() {
  let ended: Channel[process.Exited[Int]] = channel()
  for order in 101..104 {
    let p = spawn pack(order)
    p.watch_as(order, ended)
  }
  for _ in 0..3 {
    match ended.receive() {
      some(e) -> match e.how {
        Finished -> print("{e.who} is done")
        Crashed(_), Stopped(_) -> print("{e.who} needs a look")
      }
      none -> break
    }
  }
}
```

- A `Process` is a value like a channel: keep it in a list, pass it to another process, send it on a channel. Copies refer to the same process.
- `spawn f(args)` on its own line, as before, keeps no handle and costs nothing extra.

## Stopping a process

`p.stop()` asks a process to stop; `p.stop_with("no longer needed")` gives the reason `wait` will report as `Stopped(reason)`.

- **A running process** stops at its next loop turn, even inside a long computation.
- **A process waiting on a channel** (including one waiting for another process) stops at once.
- **A sleeping process** (`time.sleep`) stops at once.
- **A process waiting on a socket** (to read, to write, for a visitor) stops at once, and its connections close with it.
- **A process in a call to C** (a DNS lookup, a file, a password being hashed) stops when the call is over.
- **It's released like a crashed one**, so nothing leaks: its values, its stack, its sockets. But it ends quietly: a stop is a decision, not a bug, so no panic is printed.
- Stopping a process that has already ended does nothing, and a process can stop itself: `process.current().stop()`.
- With `--no-preempt`, loops have no turn checks, so a busy loop can't be stopped until it waits on something.

## Links: processes that live and die together

`process.link(p)` links the current process with `p`: if either crashes or is stopped, the other is stopped too, with the reason (`a linked process crashed: ...`). A process that finishes normally doesn't stop the other. Use it for processes that only make sense together, like a connection and the process writing to it.

If `main` is stopped through a link, the program ends with exit status 101 and the reason:

```
stopped: a linked process crashed: list index out of bounds: ... (at server.bx:42)
```

## Supervisors: restart what crashes

"Let it crash" works because someone notices and restarts. `process.supervise` does that (supervision is an idea that Erlang proved, over decades of telephone networks):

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
    Stopped(reason) -> print("stopped: {reason}")
  }
}
```

- When a child crashes, or is stopped by a [memory limit](#memory-limits-a-runaway-process-is-stopped) (its own or its group's), it's started again: the same function, with the arguments it was first given (a `Process` keeps its own copy of them; `p.restart()` does this by hand).
- `supervise` returns `Finished` once no child is left to run: each has finished normally or was stopped on purpose.
- **It gives up when restarting doesn't help:** after 5 restarts within 10 seconds it stops restarting and returns `Crashed`, with the last crash. Something is wrong that a restart won't fix (the database is gone, the config is broken), and looping forever would hide it. `process.supervise_with(children, max_restarts, seconds)` sets your own limit.
- **When it gives up, it stops the other children too**, with the reason `its supervisor gave up`, so nothing is left running half-alone. The same when the supervisor itself is stopped (`stop`, a link, a memory limit): its children stop with the reason `its supervisor was stopped`.
- A child stopped on purpose (`stop`, or a [link](#links-processes-that-live-and-die-together)) isn't restarted: that was a decision, not a fault. If it goes over its memory limit after it was asked to stop, it stays stopped.
- **Trees:** run a supervisor in a process of its own, and `panic` when it gives up, to have a supervisor above restart the whole group.

## Priorities: urgent work first

Every process starts at `Normal`. One that must answer in time, such as an alarm, a health check or a control loop, can ask to go first:

```
import process

fn watchdog(alarms: Channel[String]) {
  process.High.set_priority()
  for alarm in alarms {
    stop_the_line(alarm)
  }
}
```

| Priority | Runs |
|---|---|
| `High` | Before every normal and low process. When it becomes ready (a message arrives, a timer ends) while a less urgent process runs on its thread, that process yields at its next function call or loop turn (every 4,096 turns in a loop compiled by LLVM), not at the end of its 10 ms slice. The same when what it waits for is a timer or a socket, [even with every core busy](#urgent-work-wakes-in-time). |
| `Normal` | The default. Processes take turns, each for up to 10 ms at a time. |
| `Low` | When nothing more urgent waits, and also after every 8 turns of normal processes, so it's slowed down but never stopped: logs, reports, clean-up. |

- **Keep high-priority work short.** A high-priority process that never waits keeps the others from running. Do the urgent part at high priority, and hand the rest to a normal process.
- **It's per process.** Processes it starts begin at `Normal`. Each one chooses for itself, usually as its first line.
- **What it's not:** a hard real-time guarantee. BinX runs on Linux and macOS, whose own schedulers decide when its threads run. Priorities decide the order among BinX's processes; for microsecond deadlines on dedicated hardware, see [real-time](critical-systems.md#real-time).

### Urgent work wakes in time

An urgent process usually waits: for the next beat of a timer, for a message, for a client. When it's time, somebody has to notice, and a core that computes only looks between two turns, up to 10 ms later. So the first process that asks for `High` starts the *lookout*, a thread that does nothing but watch what urgent processes wait for. When a core looks by itself, as in a server that isn't overloaded, the lookout stays out of the way. When all of them compute, it wakes the urgent process and interrupts the least urgent one.

A process that sleeps for 1 ms again and again, on an Apple M1 whose 8 cores all compute, wakes this late:

| | Half of the time, at most | 99 of 100 times, at most |
|---|---|---|
| Before the lookout | 11.4 ms | 21.1 ms |
| Now | 0.06 ms | 0.09 ms |

- **A program without `High` doesn't have the thread**, and pays nothing. In a server where every process is urgent, 64 clients at once get about 3% fewer answers a second.
- **A core in a long call to C can't be interrupted** (a password being hashed, a big file being read). The urgent process goes to another core; with `BINX_WORKERS=1` there's no other, and it waits.
- **On Linux, give the program the right to go first** if other programs keep the computer busy: `AmbientCapabilities=CAP_SYS_NICE` in its systemd service, or `--cap-add SYS_NICE` with Docker. BinX then asks the system to run the lookout, and the core with the urgent work, before everything else. Without it, all of the above still works, but the system decides when they get a core. macOS needs nothing.
- **It isn't a promise.** Once in a while the system gives the core to another program for some milliseconds, and nothing in the program can prevent that.

## Names: find a service after it restarts

A supervisor restarts a crashed service, but the new process is a new process: whoever held the old one's channel would be talking to nobody. Names fix that.

**Named channels.** `channel_named("mailer")` gives the channel with that name, written like `channel()`:

```
// The mailer reads its inbox by name...
fn mailer() {
  let inbox: Channel[Email] = channel_named("mailer")
  for email in inbox {
    send_email(email)
  }
}

// ...and anyone can write to it, from anywhere, even before it starts.
let mail: Channel[Email] = channel_named("mailer")
mail.send(Email("ana@example.com", "Bienvenue"))
```

- The first call makes the channel; every later call, from any process, gets the same one. It lasts as long as the program.
- A restarted mailer asks for its inbox again and gets the same channel, **with every message sent while it was down still in it**.
- Everyone using a name must agree on what it carries: the type comes from where you keep it (`let inbox: Channel[Email] = ...`), and asking for `"mailer"` as a `Channel[String]` somewhere else stops that process with `the channel named "mailer" carries another type of message`.

**Process names**, to find a process itself (to watch it, wait for it, or stop it):

| | |
|---|---|
| `process.register(p, "mailer") -> Bool` | Gives `p` the name. `false` if another running process has it. |
| `process.named("mailer") -> Process?` | The running process with that name. |
| `process.unregister("mailer")` | Takes the name away. |

A process's name goes when it ends, so a restarted process registers again, usually first thing: `let _ = process.register(process.current(), "mailer")`.

## A table that every process reads

A value that every process looks up all the time (prices, settings, who is logged in) can live in a shared table. Reading it takes no message, so nobody waits for the process that owns it:

```binx
import process
import shared

fn serve(prices: shared.Table[String, Int]) {
  print("{prices.get("latte") ?? 0} cents")
}

fn main() {
  let prices: shared.Table[String, Int] = shared.table()
  prices.put("latte", 525)

  let server = spawn serve(prices)     // the same table, not a copy of it
  let _ = server.wait()
}
```

Processes still share no memory: what goes in is a copy, and what comes out is another copy. A reader can change what it got and nobody sees it, and nobody ever sees a value half written.

What a table can't know is that you read a value and are about to write a new one. Two processes that both read 5 and write 6 lose one of the two. `update` doesn't:

```binx
import shared

fn visit(visits: shared.Table[String, Int], page: String) {
  // Not: visits.put(page, (visits.get(page) ?? 0) + 1)
  visits.update(page, fn(n) => (n ?? 0) + 1)
}

fn main() {
  let visits: shared.Table[String, Int] = shared.table()
  visit(visits, "/menu")
  print("{visits.get("/menu") ?? 0}")
}
```

When another process writes the same key in between, `update` asks your function again with the newer value. So the function should only calculate: it may run more than once.

| You have | Use |
|---|---|
| Values read often and written now and then | A shared table |
| One number that many processes change: a counter, a total | [`shared.number(0)`](stdlib.md#one-number-for-everybody) |
| Work to hand over, or an answer to wait for | A channel |
| Several values that must change together | A process that owns them, asked through a channel |
| Values with a maximum size, or computed once for everybody | The [`cache`](https://github.com/binx-packages/cache) package |

An entry can end by itself: `prices.put_for("special", 495, 60_000)` is gone after a minute. Every method is in [the library's reference](stdlib.md#shared-a-table-that-every-process-reads). Each write also has a version, so that a process can take out the value it knows and never a newer one: with that you can build [a cache or a pool of your own](stdlib.md#for-a-cache-or-a-pool-of-your-own).

A table is freed with the last value that leads to it. What it holds counts for no process, so [memory limits](#memory-limits-a-runaway-process-is-stopped) don't see it: `clear`, `forget`, or give the entries an end. A connection or an open file can't be in one, because it belongs to one process.

## Values that follow the work

Processes share nothing, so a request id, a trace or the user a request is for would have to be passed to every function and every `spawn`. Process values do it for you: `process.put("request_id", id)` gives the running process a value, and **every process it starts from then on gets a copy**.

```
import process

fn handle(order: Order) {
  process.put("request_id", "req-{order.id}")
  log("order received")
  spawn send_receipt(order)        // its log lines carry the same id
}

fn send_receipt(order: Order) {
  log("receipt sent")              // [req-1001] receipt sent
}

fn log(message: String) {
  print("[{process.get("request_id") ?? "-"}] {message}")
}
```

- **A copy, not a shared value.** A change (`put`, `remove`) is seen by the process that makes it and the processes it starts afterwards, never by the one that started it or by processes already running. Nothing is shared, so nothing needs a lock.
- **Restarts:** `p.restart()` starts the new process with the values of the one restarting it (usually a supervisor), like any `spawn`.
- **Cost:** none for a program that never calls `process.put`; otherwise each `spawn` copies the values, so keep them few and short (ids, not documents).
- No function needs a parameter for it. The [`observe` package](https://github.com/binx-packages/observe) uses it to carry an OpenTelemetry trace through every process a request starts.

`process.get(name) -> String?`, `process.remove(name)` and `process.values()` (each with `name` and `value`) read and change them; see [the reference](stdlib.md#process-know-when-processes-end-and-restart-them).

## How the whole program is doing

`process.stats()` reads the counters the scheduler keeps anyway: processes alive, started, crashed and stopped since the start, how many wait for a turn (`ready`) or on the network and the clock (`waiting`), worker threads, memory and uptime. Keeping them costs nothing that can be measured (the million-process benchmark takes the same time with and without them); reading them takes a few nanoseconds per worker thread.

```
let s = process.stats()
if s.ready > s.workers * 100 {
  log("more work than CPU: {s.ready} processes waiting for a turn")
}
```

Use it for health checks and logs; the [`observe` package](https://github.com/binx-packages/observe) publishes it as Prometheus metrics. Every field is listed in [the reference](stdlib.md#process-know-when-processes-end-and-restart-them).

## Deadlock detection

If every process is waiting on a channel, and no socket or timer can ever wake one, the program stops instead of hanging (a `receive_within` isn't stuck: its time limit will wake it):

```
panic: deadlock: every process is waiting on a channel, and nothing can wake them
```

The opposite can't be your program's fault: processes are ready to run, and none runs. If BinX ever loses track of them like that, it says so after 2 seconds instead of standing still in silence. [Who notices what](stuck-work.md#who-notices-what) compares the ways to hear about stuck work.

## How it works

- **M:N scheduling.** BinX starts one worker thread per CPU core (change this with `BINX_WORKERS`; see [cli.md](cli.md)) and spreads processes across them. Each worker has its own run queue. An idle worker steals up to 64 processes from a busy one. A process that wakes another one keeps it on its own worker, since most of the time it soon waits itself, and that costs no system call. If it computes on instead, a free core takes the waiting one, 0.04 ms later on an Apple M1: an idle worker looks for such work while others are busy, and a process that did this before gets help at once. A queue gets a second core once its last process would wait 0.2 ms: many tiny requests stay together, which is faster than passing them around, and longer work spreads out. A core that spends a third of its time or more in line for one channel stops taking more of that work, and rests for half a millisecond: a crowd on one channel is served faster by two cores than by eight.
- **Small, growable stacks.** A process is a record of 96 bytes. It gets a stack, of 256 bytes, when it first runs: one that's still waiting for its first turn doesn't need it, and by then a finished process has often left its own to use again. Every function checks for stack room on entry with two instructions. When the stack runs out, it's moved to a block twice as large. BinX has no pointers into the stack, so moving is always safe. A stack can grow up to 1 GB; past that the process stops with `stack overflow (is there a function that calls itself forever?)`.
- **Preemption without counters.** A monitor thread checks the workers every 10 ms. When one process has run for a whole time slice, the monitor lowers that worker's stack limit. The process's next function call or loop turn then fails the stack check it was already doing and yields. A busy loop can't freeze the other processes, and normal code pays nothing extra.
- **Compute functions on their own stack.** Functions that only compute (numbers, true/false and lists of them) are compiled by LLVM, the optimizer. LLVM code can't have its stack moved, so a process calling one switches to a large, fixed compute stack: 16 MB of address space, of which only the pages actually used take memory. Those functions check the time slice every 4,096 loop turns and on entry to recursive functions, so they stay preemptible too. This stack doesn't grow: a function that only computes can call itself about 100,000 deep (a few hundred bytes a call), and then the process stops with `stack overflow`. Anything deeper, such as walking a chain of a million nodes, is a loop with a list of what's left to visit.
- **`--no-preempt`.** Turns time slicing off for the whole program: processes switch only when they wait or finish. See [cli.md](cli.md).
- **I/O with kqueue (macOS) or epoll (Linux).** Each worker waits on its own network events and timers, so there's no single shared I/O queue to fight over.
- **Memory without atomics.** A process's values are only ever touched by one thread at a time, so reference counting uses plain, cheap instructions. Channels and Process handles are the only shared objects.
- **Memory per process for free.** Each worker thread counts the bytes it allocates and frees, with one addition next to work the allocator does anyway. When a process's turn ends, the difference goes to that process. The limit is checked only when the allocator takes new memory, never on memory it reuses, and when a message arrives. Measured side by side with and without it: the same time and memory for a million processes, about 150,000 requests per second for the JSON web server, the same both ways.
- **Freed memory goes back to whoever needs it.** Each worker keeps its own lists of free memory blocks, so allocating takes no lock. When one worker frees much more than it allocates (a process starts short-lived ones that finish elsewhere), it hands the surplus to a shared pool, 256 blocks at a time, where the other workers take it back. 960,000 short processes run in under 48 MB (a test checks it).

## Performance

The same programs on the same M1 Mac (details in `bench/million-processes` and `bench/json-server`):

| 1,000,000 processes alive at once | Total time | Peak memory |
|---|---|---|
| **BinX** | **0.85 s** | **353 MB** |
| Rust + tokio | 1.04 s | 501 MB |
| Go | 2.27 s | 2.5 GB |
| Erlang/OTP 29 | 2.39 s | 2.8 GB |
| Elixir 1.20 | 2.99 s | 2.4 GB |

| 2,000,000 processes, in groups of 100 | Time | Peak memory |
|---|---|---|
| **BinX** | **0.20 s** | **94 MB** |
| Go | 0.45 s | 415 MB |
| Rust + tokio | 0.55 s | 226 MB |
| Elixir 1.20 | 0.80 s | 401 MB |
| Erlang/OTP 29 | 0.87 s | 491 MB |

| JSON web server, 2,000 connections | Requests/s | Memory |
|---|---|---|
| **BinX** | **128,600** | **5 MB** |
| Rust + tokio | 114,900 | 34 MB |
| Go (`net/http`) | 93,800 | 76 MB |
| Erlang/OTP 29 | 86,200 | 154 MB |
| Elixir 1.20 | 86,500 | 170 MB |
