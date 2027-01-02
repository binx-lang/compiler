# When work gets stuck

A crash is easy to see: there's a message, and the program stops. Stuck work is worse, because nothing happens. The import still "runs", the page still loads, and hours later someone asks why there are no invoices.

BinX gives you two ways to hear about it in time:

| | Watches | Tells you |
|---|---|---|
| [**Landmarks**](#landmarks) | One piece of work, from inside the program | "import orders" is stuck: no progress for 60 s |
| [**`binx guard`**](#binx-guard-the-watcher-outside) | The whole program, from outside | shop is frozen: no sign of life for 30 s |

Both only warn. Nothing is stopped unless you ask for it.

**In a hurry?**

1. Put a landmark on each job, import and slow request.
2. Start the program in production with `binx guard --restart --tell ./alert.sh ./app`.

## Why BinX can't guess

BinX already notices some cases by itself:

- When **every** process waits on a channel that nothing can wake, the program stops with [`deadlock`](concurrency.md#deadlock-detection).
- When the whole program stands still although processes are ready to run, it [says so](#who-notices-what): that would be a bug in BinX itself, never in your program.
- `binx test` stops a test that runs for more than 10 seconds (`--timeout` changes it).
- BinX's own commands tell you what they wait for when something takes long: `binx: still waiting for https://example.com/shop (10 s)`.

But when **one** process is stuck and the others go on, BinX can't know. A worker waiting for its next job looks exactly like one waiting for an answer that never comes. The first may wait all weekend; the second is a problem after a minute. Only you know which is which, and how long is too long.

A tool that guesses would warn about idle workers every night, and people learn to ignore a tool like that. So you say what to watch and for how long.

### Who notices what

| What went wrong | Who tells you | After | What happens |
|---|---|---|---|
| Every process waits for a message nobody can send | BinX, by itself | at once | The program stops: `panic: deadlock: every process is waiting on a channel` |
| Processes are ready, and BinX runs none of them | BinX, by itself | 2 seconds | A warning: `this program stands still: 22 processes are ready to run, but BinX doesn't run them` |
| One process is stuck, and the others go on | [A landmark](#landmarks) you put there | the time you chose | A warning, or what you write in `tell` |
| The whole program is frozen, or gone | [`binx guard`](#binx-guard-the-watcher-outside) | the time you chose | A warning, and a restart if you ask for it |

The second row is from a real case. While [`process.share_cores`](concurrency.md#how-many-cores-a-job-may-use) was being written, a program with 22 processes ready to run froze without a word:

- **What happened.** Think of a shop with one counter and numbered tickets: whoever leaves the counter calls the next number. A process that was stopped while it waited was called, left without going to the counter, and called nobody. Everyone behind it waited for good.
- **What would have told us.** A landmark on the work did: `warning: "rounds" is stuck: no progress for 2 s`. But there was none in that program, and BinX's deadlock check said nothing, because the processes weren't waiting for a message: they were ready.
- **What changed.** The bug is gone, a test fails if it returns, and BinX now notices this kind of freeze without a landmark.

## Landmarks

Think of a long drive. "Call me when you reach Quebec City, and if I haven't heard from you by six, something's wrong." A landmark is that call.

```binx
import process
import time

type Order {
  id: Int
}

fn save(o: Order) {
  // The third order waits for a database that doesn't answer.
  time.sleep(if o.id == 3 { 2500 } else { 10 })
}

fn import_orders(orders: List[Order]) {
  let mark = process.landmark("import orders", 1_000)
  for o in orders {
    save(o)
    mark.reached()
  }
  mark.done()
}

fn main() {
  import_orders([Order(1), Order(2), Order(3), Order(4)])
  print("all orders are in")
}
```

One of the orders waits for a database that doesn't answer in time, so the console shows:

```
warning: "import orders" is stuck: no progress for 1 s
warning: "import orders" is moving again, after 2 s
all orders are in
```

| Call | What it does |
|---|---|
| `process.landmark(name, ms)` | Starts watching. `ms` is the longest time without progress that's still normal |
| `mark.reached()` | "I'm moving": the time starts again |
| `mark.done()` | The work is finished: nothing is watched any more |
| `process.landmark_with(name, ms, tell)` | The same, but calls your function instead of printing |

### How it works

- `reached()` writes down the time, and nothing else. It takes about 40 nanoseconds on an Apple M-series Mac, so it can go inside a busy loop.
- Next to each landmark, a small process sleeps until the time is up. If `reached` came in the meantime, it goes back to sleep. It has high [priority](concurrency.md), so it gets its turn even when every core is busy.
- You hear about each problem **once**, not every minute, and once more when the work moves again or finishes.
- The time is for one step, not for the whole job. An import of six hours is fine with a landmark of one minute, as long as something is reached every minute.
- A landmark ends with the process that made it, at once, and the small process next to it too. If that process crashes, you see the crash, not a second warning.
- A landmark never hides a real deadlock: BinX still finds it and stops the program.
- It isn't held back by [a limit on cores](concurrency.md#how-many-cores-a-job-may-use): the small process beside it runs outside the limit, so a job that takes every place it was given can't silence its own alarm.

### How long should the time be?

Take the slowest step you consider normal, and multiply it by three or more. If saving an order takes up to 2 seconds on a bad day, use 10. An alarm that is wrong once a week will be ignored on the day it's right.

## Where to use them

### A worker that takes jobs

Make the landmark **for each job**, inside the loop. Then a worker with nothing to do isn't watched, and one that's stuck on a job says which:

```binx
import process
import time

fn worker(jobs: Channel[String]) {
  for job in jobs {
    // Made for each job: a worker with nothing to do is never "stuck".
    let mark = process.landmark("job: {job}", 1_000)
    run(job)
    mark.done()
  }
}

fn run(job: String) {
  time.sleep(if job == "invoice 1042" { 1500 } else { 20 })
}

fn main() {
  let jobs: Channel[String] = channel(100)
  let w = spawn worker(jobs)
  for job in ["welcome email", "invoice 1042", "receipt"] {
    jobs.send(job)
  }
  jobs.close()
  let _ = process.wait(w)
}
```

```
warning: "job: invoice 1042" is stuck: no progress for 1 s
warning: "job: invoice 1042" is moving again, after 1 s
```

Outside the loop, the landmark would warn every time the queue is empty.

### Work with several steps

Give each step its own name and time. A small function keeps it tidy:

```binx
import process
import time

fn stage(name: String, seconds: Int, work: fn()) {
  let mark = process.landmark("nightly report: {name}", seconds * 1000)
  work()
  mark.done()
}

fn main() {
  stage("read the sales", 60, fn() { time.sleep(20) })
  stage("add the taxes", 5, fn() { time.sleep(20) })
  stage("make the PDF", 1, fn() { time.sleep(1300) })
  print("report ready")
}
```

```
warning: "nightly report: make the PDF" is stuck: no progress for 1 s
warning: "nightly report: make the PDF" is moving again, after 1 s
report ready
```

You know at once which step it is.

### Slow web requests

Put it around the function that answers, and every slow page tells its address while it's slow, not after:

```binx
import http
import process
import time

fn handle(req: http.Request) -> http.Response {
  let mark = process.landmark("{req.method} {req.path}", 1_000)
  let answer = route(req)
  mark.done()
  answer
}

fn route(req: http.Request) -> http.Response {
  if req.path == "/report" {
    time.sleep(1200)
  }
  http.text("ok")
}

fn main() -> ! {
  http.serve(18231, handle)
}
```

```
warning: "GET /report" is stuck: no progress for 1 s
warning: "GET /report" is moving again, after 1 s
```

Use the path, not the full address: a query can hold private data, and it would end up in the log.

### Other good places

- **Calls to another service**: a payment, a mail server, a printer.
- **Reading a big file or a long download**: `reached()` after each part.
- **Work that starts every night**, which nobody watches.
- **Starting the program**: a landmark in `main`, `done()` once the server listens. It finds the database that never answers.

### Where not to

- **Waiting that has no limit on purpose**: a doorbell, a queue, a chat connection. Silence is normal there.
- **When you only want to give up after a while**: use a time limit, like [`receive_within`](concurrency.md#time-limits-dont-wait-forever). A time limit ends the wait; a landmark tells a person.

## Tell the right person

A warning in a log helps only if someone reads the log. `landmark_with` calls your function, so you decide who hears about it:

```binx
import http
import process
import time

type Message {
  text: String
}

// Who to tell: a chat room's webhook, and the log.
fn tell(alarm: process.Alarm) {
  print(alarm.text())
  let message = Message("Montreal shop: {alarm.text()}")
  let _ = http.post("https://chat.example.com/hooks/on-call", message) catch e {
    print("couldn't tell the chat room: {e.message}")
    return
  }
}

fn main() {
  let mark = process.landmark_with("import orders", 1_000, tell)
  time.sleep(1500)
  mark.reached()
  mark.done()
}
```

`tell` gets a `process.Alarm`:

| Alarm | When |
|---|---|
| `Stuck(name, ms)` | Nothing was reached for `ms` milliseconds |
| `Moving(name, ms)` | It moves again, or finished, after `ms` milliseconds |

`alarm.text()` is the same line BinX would print. Your function runs in a process of its own: it can take its time, and if it crashes, the work goes on.

To print the warning too, do it yourself, as above: with `landmark_with`, BinX prints nothing.

### Stop it and try again

A landmark doesn't stop anything, but your function can. This import gets two chances:

```binx
import process
import time

fn import_orders(mark: process.Landmark) {
  time.sleep(60_000)
  mark.done()
}

// Stops the import when it's stuck, and tries again.
fn main() {
  for attempt in 1..3 {
    let stuck: Channel[Bool] = channel(2)
    let work = spawn run_import(stuck)
    spawn tell_the_end(work, stuck)
    if stuck.receive() ?? false {
      print("attempt {attempt} is stuck: stopping it")
      work.stop()
    } else {
      print("imported")
      return
    }
  }
}

fn run_import(stuck: Channel[Bool]) {
  import_orders(process.landmark_with("import orders", 1_000, fn(_a: process.Alarm) { stuck.send(true) }))
}

fn tell_the_end(work: Process, stuck: Channel[Bool]) {
  let _ = work.wait()
  stuck.send(false)
}
```

```
attempt 1 is stuck: stopping it
attempt 2 is stuck: stopping it
```

Only do this with work that can safely run twice. An import that charges cards must first check what it already charged.

## `binx guard`: the watcher outside

A landmark lives inside the program. If the whole program freezes, the landmark freezes with it. It's like asking someone who fainted to call for help.

`binx guard` is a second, separate program. It starts yours and watches it:

```
binx build shop.bx -o shop
binx guard ./shop
```

Every second, your program gives a sign of life. When none comes for 30 seconds:

```
binx guard: shop is frozen: no sign of life for 30 s
binx guard: shop responds again, after 95 s
```

| Option | What it does |
|---|---|
| `--within <seconds>` | How long without a sign of life is too long: 30 by default, at least 2 |
| `--tell <program>` | Runs this program for every message, with the message as its only argument |
| `--restart` | Stops a frozen program and starts it again; also starts it again after a crash |

The options go before your program's name. Everything after the name is for your program: `binx guard --restart ./shop --port 8080`.

### What it tells you

| What happened | What it does | With `--restart` |
|---|---|---|
| Your program is frozen | Tells you, and tells you when it's back | Stops it, starts it again |
| It crashed, or ended with a failure | Tells you, and ends with the same exit status | Starts it again |
| It ended normally | Ends too | Ends too |
| A landmark is late | Passes it on to `--tell` | The same: one stuck job isn't a reason to stop everything |

Warnings from `process.landmark`, from [traps](security-guide.md#8-set-traps) and about the program [doing something new](security-guide.md#9-hold-it-to-what-it-does) are passed on. With `landmark_with`, you already chose who is told.

### Send yourself a message

`--tell` takes any program. A small script that posts to a chat room:

```sh
#!/bin/sh
# alert.sh: "$1" is the message
curl -s --data-urlencode "text=$1" https://chat.example.com/hooks/on-call
```

```
binx guard --restart --tell ./alert.sh ./shop
```

The message is given as one argument and no shell reads it, so nothing in it can run as a command. A `--tell` program that takes more than a minute is stopped.

### Starting again without making it worse

The guard waits a second before starting it again. If the program keeps ending within a minute of starting, it waits 2 seconds, then 4, 8, up to a minute. A program that can't start, because its database is down for example, doesn't take the whole machine with it.

A frozen program is first asked to stop, and forced after 3 seconds.

### On a server

With systemd, let the guard start the program:

```ini
[Service]
ExecStart=/usr/local/bin/binx guard --restart --tell /srv/shop/alert.sh /srv/shop/shop
Restart=always
```

In a container:

```dockerfile
ENTRYPOINT ["binx", "guard", "--restart", "/app/shop"]
```

Stopping the guard (Ctrl+C, `systemctl stop`, `docker stop`) stops your program too, [politely](stdlib.md) first.

### How it works

The guard opens a private pipe to your program. Once a second, the BinX runtime checks that its scheduler moves: that some worker thread is free, or has changed process since the last look. Only then does it write one byte. So the sign of life means "work can run", not just "the program exists".

- A program that's busy computing isn't frozen: it still gives signs of life.
- One process in a long call to C code doesn't count as frozen while other threads are free.
- Without a guard, your program does none of this. There's nothing to turn on when you build it.
- A program that isn't written in BinX gives no signs of life. The guard says so, and watches only for its end.

## Test your alarms

With a [seed](testing.md), a test's clock is virtual, so a test about a minute and a half takes a few milliseconds:

```binx
import process
import time

fn test_an_import_that_waits_too_long_is_told() {
  let told: Channel[String] = channel(10)
  let mark = process.landmark_with("import orders", 60_000, fn(a: process.Alarm) { told.send(a.text()) })
  time.sleep(90_000)
  mark.reached()
  assert_eq(told.receive() ?? "", "\"import orders\" is stuck: no progress for 60 s")
  assert_eq(told.receive() ?? "", "\"import orders\" is moving again, after 90 s")
  mark.done()
}
```

```
$ binx test --seed 1 marks_test.bx
marks_test.bx
  ✓ an import that waits too long is told  3.3 ms
```

Try the guard once by hand too, before you need it: `kill -STOP <pid>` freezes a program, and `kill -CONT <pid>` wakes it.

## What this can't do

- **It can't tell that the work is wrong**, only that it stopped moving. An import that saves the wrong prices quickly is on time.
- **A loop that calls `reached()` without getting anywhere looks fine.** Call it after something is really finished.
- **If the machine itself is down, the guard is too.** For that, have another machine open a page of your site every minute.

## Checklist

- [ ] Every job, import and nightly task has a landmark.
- [ ] Landmarks for jobs are made inside the loop, one per job.
- [ ] Each time is at least three times the slowest normal step.
- [ ] Someone is told: `landmark_with`, or `binx guard --tell`.
- [ ] Production runs under `binx guard --restart`.
- [ ] You froze it once on purpose and saw the message arrive.
