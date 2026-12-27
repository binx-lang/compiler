# How BinX manages memory

BinX has no garbage collector and no manual `free`. This page explains exactly how memory is managed, what it costs, and what it guarantees, for people who need to know before they trust it with a system that can't stop.

## In one paragraph

Every value counts how many places use it (**reference counting**), and is freed the moment that count reaches zero, at a point you can see in the code: when the last variable holding it goes out of scope or is overwritten. **Values are never shared between processes**: a message or a spawn argument is copied into the receiving process. And **values are never shared by reference inside a process either**: a copy shares memory with the original only until one side changes it (copy-on-write). Those two rules are what make the rest safe.

## The guarantees

| Guarantee | Why it holds |
|---|---|
| **No pauses.** Nothing stops the program to look for garbage. | There is no collector: each value is freed by the code that drops its last use. |
| **No leaks from cycles.** | A cycle needs two values that point at each other. BinX has no references to changeable values, only copies, so no value can point back at another. A channel is the one thing that is shared, and it can hold a message that holds the same channel: BinX finds those loops and frees them (see [Channels that hold each other](#channels-that-hold-each-other)). |
| **No leaks, checked on every change.** | Every example program (over a hundred, including ones where processes crash, are stopped, or go over their memory limit) runs under macOS's `leaks` checker and must end with zero leaks: [tests/leaks.rs](../tests/leaks.rs). |
| **No use after free, no double free.** | Nothing is freed by hand. A value lives as long as something uses it. |
| **No data races.** | A value belongs to one process. Counts are changed by one thread at a time, so they need no atomic instructions. Channels, which are shared on purpose, are locked. |
| **A crashed process frees everything it held.** | Its values, its stack, its sockets and its unread messages are released when it stops ([what a crash releases](concurrency.md#crashes-stay-inside-their-process)). |
| **A runaway process can be stopped before it takes the machine.** | [Memory limits](concurrency.md#memory-limits-a-runaway-process-is-stopped), per process or shared by a group, set in code or in `binx.json`. |

## Channels that hold each other

In short: a loop of channels is freed too, and most programs never pay for the search.

A channel can be sent through a channel: a request carries the channel its answer goes to. So a channel can end up in one of its own messages, or two channels in each other's:

```binx
type Msg {
  text: String
  from: Channel[Msg]
}

fn worker(boss: Channel[Msg]) {
  let me: Channel[Msg] = channel()
  me.send(Msg("remind myself later", me))    // `me` holds a message that holds `me`
  boss.send(Msg("ready", me))
}
```

When the last process that could read such a channel lets go of it, its unread messages can never be read by anyone. Counting alone would keep them for ever, because the channel is still "used" by its own message. BinX looks for that at the moment the last process lets go, and frees the whole loop, however many channels it goes through. A message somebody can still read is never touched.

You pay for this only where it can happen. The compiler knows from its type whether a channel could ever lead back to itself: a `Channel[Int]`, a `Channel[Request]` whose requests carry a `Channel[Response]`, and most others can't, and work exactly as before. The ones that can (a type with a channel of that same type inside, or with a function or a `Process`) count which of their references are in messages, a few nanoseconds per message, and search only when no process holds the channel any more. A loop of more than a few dozen messages is freed a little later, together with others like it, or as soon as the program has a quiet moment. There is no pause for the rest of the program.

## What it costs, and when

Reference counting moves the cost of freeing to a predictable place instead of removing it.

- **Freeing a value costs work proportional to what it holds.** Dropping a list of a million strings frees a million strings, right there. That's a burst you can see in the code, not a pause that arrives at a random moment. To keep the burst out of a latency-sensitive path, drop the big value somewhere else: in another process, or after the reply is sent.
- **Copying a message costs work proportional to its size.** A message is deep-copied into the receiver, so sending a 10 MB list copies 10 MB. Send what the receiver needs, or keep big data in the process that owns it and send requests to it.
- **Copy-on-write is cheap until you keep two versions.** Passing a big list to a function copies nothing: one that only looks at it borrows it, without even counting it, and so does `for x in xs` with each item. Changing a list while an old copy of it is still alive copies it once. Changing one that nobody else holds, through a `var fn` or `xs = add(xs, n)`, copies nothing.

## Where memory comes from

- **Small blocks** (up to 1,024 bytes: strings, numbers with decimals, records, lists of up to about 120 numbers, new process stacks) come from 64 KB spans of one size each (every 16 bytes up to 256, then 320, 384, 448, 512, 640, 768, 896 and 1,024). Each worker thread keeps its own free list per size, so allocating and freeing take a few instructions and no lock. Fixed sizes keep fragmentation low: a freed block is reused by the next value of its size.
- **Bigger blocks** use the system's `malloc`.
- **Freed small blocks are kept for reuse**, not returned to the operating system. A program's memory use settles at its peak working set, and doesn't creep upward with time.
- **Process stacks** start at 256 bytes and grow by being copied, so a million processes fit in about 353 MB. A process whose stack would pass its limit stops with "stack overflow", and only that process stops.

## Compared with other languages

| | Frees memory by | Pauses | Cycles | Data races |
|---|---|---|---|---|
| **BinX** | reference counting, values only | none | can't form between values; [loops of channels](#channels-that-hold-each-other) are found and freed | can't happen |
| Rust | ownership, checked by the compiler | none | possible with `Rc` (leak) | prevented by the compiler |
| Swift | reference counting of objects | none | leak unless marked `weak` | possible |
| Go, Java, C# | a tracing garbage collector | short, at the collector's moment | collected | possible |
| Erlang | a collector per process | short, per process | collected | can't happen |
| C, C++ | by hand | none | your problem | your problem |

BinX gets Rust's "no pauses" and Erlang's "no shared memory" without Rust's lifetimes in your code. The price is the copy on each message, and the visible burst when a big value is dropped.

## Checking it yourself

- `binx profile app.bx` shows where the time and memory go.
- `binx top` shows each live process's memory.
- `BINX_SYSTEM_MALLOC=1` sends every block to the system allocator, so tools like macOS's `leaks` or Valgrind see each one: `BINX_SYSTEM_MALLOC=1 leaks --atExit -- ./app`.
