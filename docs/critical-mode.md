# Critical mode: programs that can't fail

A pump that feeds a patient, a controller in a car, the switch of a power line: some programs must never hang, run out of memory or do something nobody checked. With one line in `binx.json`, BinX holds your code to stricter rules, and **code that breaks one isn't built**:

```json
"critical": true
```

Every error says what to write instead:

```text
error: this loop could run forever, and this is a critical program
  --> pump.bx:14:3
   |
14 |   while not ready() {
   |   ^^^^^
   = help: say how many times to try: `for turn in 0..100 { ... }`, with a `break` when it's done, and decide what happens if it never is

1 thing to change for a critical program: https://binx-lang.org/docs/critical-mode
```

To see where a project stands without turning it on: `binx check --critical main.bx`.

In C, teams follow a rulebook for this (MISRA C is the best known), and check it with separate tools. BinX already has no pointers, no `null`, no missed failures and no data shared between processes. This mode adds the rules that ordinary programs don't need, and the compiler checks them.

## A critical program

This one reads a sensor every 5 milliseconds and never gives up. Each wait has a limit, each loop has an end, and the one that must never end says so:

```json
{
  "name": "pump",
  "edition": "2027",
  "critical": true,
  "processes": {"memory": {"each": "16 MB", "together": "64 MB"}},
  "sandbox": true
}
```

```binx
import time

fn read_sensor(turn: Int) -> Int! {
  if turn % 3 == 0 {
    return Unavailable("the sensor didn't answer")
  }
  70 + turn % 5
}

// Up to five tries, then none.
fn pulse(turn: Int) -> Int? {
  for attempt in 0..5 {
    match read_sensor(turn + attempt) {
      ok(v) -> return v
      err(_) -> time.sleep(1)
    }
  }
  none
}

@endless
fn watch(readings: Channel[Int]) {
  var turn = 0
  while true {
    readings.send(pulse(turn) ?? 0)
    turn += 1
    time.sleep(5)
  }
}

fn main() {
  let readings: Channel[Int] = channel(16)
  spawn watch(readings)
  for i in 0..5 {
    match readings.receive_within(1_000) {
      Message(v) -> print("pulse {v}")
      TimedOut -> print("no pulse")
      Closed -> print("the sensor stopped")
    }
  }
}
```

## The rules

| Refused | Why | Write instead |
|---|---|---|
| `while`, and `for` over a channel | It may never end | `for turn in 0..100 { ... }`, with a `break`; or [`@endless`](#the-one-loop-that-never-ends-endless) |
| A function that calls itself, also through others | Nothing says how deep it goes | A loop with a maximum |
| A function that starts itself as a process again | Nothing says how many there may be | `process.supervise` |
| `channel()` without a size, `channel_named` | The queue can fill the memory | `channel(16)` |
| Waiting without a time limit: `c.receive()`, `process.wait(p)`, `conn.read()`, `conn.read_bytes()`, a `select` without `after` | It may wait forever | `c.receive_within(100)`, a line `after 100 -> ...`, `process.wait_within(p, 5_000)`, `conn.read_within(5_000)` |
| `panic`, `assert`, `dd` | They stop the process on purpose | A failure: `return error("...")` |
| `os.exit` outside `main`, or in a closure of it | It ends everything, from anywhere | A failure; `main` decides |
| A failure that leaves `main` | It stops the program | `catch` or `match` |
| `@unchecked`, `--unchecked`, `--like-c`, `--no-preempt`, the profiles `go`, `rust` and `c` | They turn checks off | Leave the checks on |
| `@trusted` | Text gets into SQL, HTML or code unchecked | [Values apart](databases.md#values-inside-the-sql), `http.escape(name)` |
| C code (`extern fn`), yours or a package's | BinX can't check it | BinX code, or another program |

And `binx.json` must have:

- **Two memory limits**, for each process and for all of them together: `"processes": {"memory": {"each": "16 MB", "together": "64 MB"}}`. In a critical program they hold for `main` too. A process over its limit is stopped, and [a supervisor](concurrency.md) can start it again.
- **A [sandbox](sandbox.md)**: `"sandbox": true` allows nothing outside the program; add what it uses, like `{"network": true}`.

There are no exceptions to write down, on purpose: a critical program that was built follows every rule.

[`binx top`](cli.md#binx-top) is left out of it: a program that can't fail holds only what it needs. `"build": {"top": true}` puts it in.

## The one loop that never ends: `@endless`

A pump keeps pumping until it's turned off. Write `@endless` above the function whose work that is. It allows one `while true` in that function, and nothing else: the loops inside it still need a maximum.

`binx build`, `run` and `check` print every `@endless` with its line, so whoever reviews the program sees them all:

```text
settings:
  @endless on `watch` (main.bx:21)
  critical: code that breaks a rule isn't built (binx.json "critical")
```

In a program that isn't critical, `@endless` changes nothing.

## Packages

The rules hold for the packages a program uses, for the functions that end up in it. A package gets one error, with a count, because its lines aren't yours to fix:

```text
error: the package postgres isn't ready for a critical program: 22 loops without a maximum, 2 functions that call themselves, 1 queue without a size, 4 waits without a time limit, 2 places that stop on purpose
 --> main.bx:1:8
  = help: use another package, or ask its authors: `binx check --critical postgres.bx` in its folder lists each line
```

Most of BinX's own packages, PostgreSQL's included, aren't ready yet.

## Tests

`binx test` works as usual: tests may loop, wait and `assert` as they like, because they aren't in the program. Test what the rules can't see, like [every order of its processes and a failing network](critical-systems.md#races-you-can-replay): `binx test --seeds 1000 --faults all`.

## What it doesn't promise

- **It isn't a certification**, and BinX isn't certified for ISO 26262, IEC 62304 or any other safety standard. Following these rules is a step toward one, not a replacement.
- **It isn't hard real-time**: Linux and macOS decide when the program runs. Not for brakes or pacemakers ([Real-time](critical-systems.md#real-time)).
- **Memory has a limit, but isn't fixed**: a program still asks for memory while it runs, and a process can reach its limit.
- **Some mistakes show only while it runs**: an overflow, a division by zero or a bad index stops that process, with its line. A supervisor starts it again.
- **A `for` with a maximum ends, but nothing says how soon**: `0..1_000_000_000` is allowed.
- **A few waits have no limit in the code**: sending to a full channel with `send`, until there's room (`send_within(x, 100)` has a limit); a server's `accept()`, until somebody connects; a [WebSocket](stdlib.md)'s `receive()`, which notices a lost connection by its own pings; `io.read_line()` and the others that read what a person or another program types; `process.supervise(...)`, which ends with the work it looks after; and [another program](stdlib.md) started without `.within(30_000)`. A [landmark](stuck-work.md) warns when work stops moving.
- **The standard library isn't judged by these rules.** It's part of BinX, with BinX's own tests. A function you give it to keep, like a route's handler, isn't followed inside it when looking for functions that call themselves.
