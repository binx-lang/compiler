# Network failures you can replay

Networks fail in ways a test on your laptop never shows. A message arrives in two pieces. A reply comes five seconds late. A connection drops in the middle of a payment. A server refuses for a moment, then accepts. Bugs that hide behind these show up in production, at night, once a month, and almost never happen again while you're looking.

BinX tests them like this:

```sh
binx test --seeds 1000 --faults all
```

Each test runs a thousand times. In every run, the program's connections to itself go through a **simulated network**. It lives in memory, and a seed decides everything it does: when each message arrives, in how many pieces, and which connection breaks. When a test fails, BinX names the seed, and that seed fails the same way every time, as in the example below.

The idea comes from FoundationDB and TigerBeetle, two databases known for being very hard to break. Their teams test this way to find the bugs nobody thought to write a test for. In BinX it comes with the language, and your code doesn't change: `net`, `tls` and `http` use the simulated network by themselves under a seed.

## A first example

This client asks a server for a message and reads the answer once:

```binx
import net

fn serve(l: net.Listener) {
  let c = l.accept() ?? panic("no client")
  c.write("PING 1234567890")
  c.close()
}

fn test_reads_the_whole_message() {
  let l = net.listen(9000) ?? panic("no port")
  spawn serve(l)
  let c = net.connect("localhost", 9000) ?? panic("no connection")
  let got = c.read() ?? ""
  assert_eq(got, "PING 1234567890")
}
```

`binx test` passes every time: on a computer talking to itself, 15 bytes always come in one read. On a real network they can come in two, and this client then works with half a message. With faults:

```
$ binx test --seeds 200 --faults split
read_test.bx
  ✗ reads the whole message
      panic: assert_eq failed: got PING 12345678, expected PING 1234567890 (at read_test.bx:14)
      failed with --seed 3 --faults split: replay it exactly with `binx test --seed 3 --faults split`
```

The fix is to keep reading until the whole message has arrived (until a known length, or a line's end). After fixing it, `--seed 3 --faults split` passes, and so do the next thousand seeds.

Under a seed, `net.listen(9000)` doesn't open a real port, so the test also runs on a machine where another program already uses port 9000.

## The faults

| Fault | What happens | Default | The bug it finds |
|---|---|---|---|
| `delay` | A write arrives 1 to 100 ms later. Bytes still arrive in the order they were sent, as with TCP | 50% of writes | Code that expects an answer "right away", or messages from two connections in a fixed order |
| `split` | A read gets only part of what has arrived | 50% of reads | Code that assumes one read is one message |
| `reset` | The connection breaks: both ends see it closed, and writes fail | 2% of writes | Code that doesn't handle a connection dropping halfway, or retries without checking what already happened |
| `refuse` | A connection is refused, as if nothing were listening | 5% of connects | Code with no plan for a server that's briefly down |
| `stall` | The network pauses: a write arrives 1 to 30 seconds later, long enough for time limits to run out | 2% of writes | Missing time limits, and code that doesn't handle `read_within` or `connect_within` giving up |
| `crash` | One of two [nodes](#several-machines-in-one-test) exchanging a message crashes, and starts again 1 to 5 seconds later | 1% of messages between nodes | A retry that repeats work already done, state kept only in memory, a client that doesn't reconnect |
| `partition` | The link between two nodes is cut, one way or both, for 100 ms to 10 seconds | 2% of messages between nodes | Two servers that each think the other is gone, answers that never come back, missing time limits |
| `skew` | A node's wall clock starts up to a second fast or slow | 50% of nodes | Leases, expiries and "who wrote last" decided by comparing two machines' clocks |
| `lose` | A message sent [without a connection](stdlib.md#messages-without-a-connection-udp) never arrives | 5% of messages | A client that waits for ever, or never asks again |
| `twice` | Such a message arrives two times | 2% of messages | Work done twice: an order placed again, a counter that runs ahead |
| `disk` | A file's `sync()` takes 1 to 30 seconds: the disk stands still, as cloud disks do now and then | 2% of syncs | A process that waits for the disk while others wait for it: a lock kept for too long, a server that looks dead to the others |

- **Pick some:** `--faults split,reset`. **All of them:** `--faults all`. **None:** `--faults none`, the same as leaving the flag out.
- **Change how often:** add a percentage, `--faults reset:20,delay` (20% of writes reset, delays at their default), or `--faults all:10` (each fault 10% of the time). `0` turns a fault off.
- **`disk` is about your own files**, written with `fs`. A database isn't touched by it: SQLite writes its file itself, so a test of a program with a database passes with `--faults disk` without having met one. To see what your program does when the database refuses, make it refuse: a second connection that holds the write lock, or a row that breaks a rule of the table.
- **No real waiting:** a 30-second stall and a 5-second time limit both run on the virtual clock, so a test with a thousand stalls still takes a fraction of a second.

Some things happen under a seed even without `--faults`, because real TCP does them too:

- The first write after the other end has closed is sometimes accepted, and its bytes are lost. The error only shows up on the next write. A successful `conn.write` means the system took the bytes. It doesn't mean they arrived.
- A connection nobody accepted is closed when its listener closes.
- Writing to a closed connection fails. Reading one gives what was already sent, then `none`.

Messages without a connection (`net.udp`) have the faults that real ones have. `delay` gives each its own time, so they also change order. A cut link loses them: they don't wait for it to heal, as TCP's bytes do. An open socket (`net.udp`) of a seeded test reaches only the program itself and its nodes; `net.udp_connect` still reaches a real server.

## Several machines in one test

The bugs that cost money in a payment system are rarely one connection dropping. They come from several programs disagreeing: two copies of an API handling the same webhook while the database is slow and a worker restarts. The `sim` module puts those programs in one test, as **nodes**. Each node stands for a program on its own machine, and the seed runs all of them on the same virtual clock and network:

```binx
import net
import sim

fn test_an_order_is_charged_once() {
  let bank = sim.node("bank", fn() { serve_bank(5432) })
  let api = sim.node("api", fn() { serve_api(8080, "bank") })
  api.wait_for(8080)

  pay("api", 8080, "1043")
  assert_eq(charges(bank), 1)
}
```

```
$ binx test --seeds 300 --faults crash,partition
pay_test.bx
  ✗ an order is charged once
      panic: order 1043 was charged 3 times (at pay_test.bx:96)
      failed with --seed 14 --faults crash,partition: replay it exactly with `binx test --seed 14 --faults crash,partition`
```

Seed 14 crashed the API after the bank had charged but before its answer arrived, and the API tried again. The same seed does exactly that every time, so the bug can be watched, fixed, and checked. The fix is an idempotency key: the bank remembers which orders it charged. With it, the next 300 seeds pass.

**Reaching a node.** A node is reached by its name: `net.connect("bank", 5432)`, `http.get("http://api:8080/orders")`, or any package built on them (PostgreSQL, Redis, the queue's stores...), with no change to their code. On a node, `localhost` is the node itself, and a node reaches the test by the name `test`. A process a node spawns runs on that node.

**What a test can do:**

| | |
|---|---|
| `sim.node(name, start)` | Starts a node: `start` runs in a process on it. Names are like host names (`api-a`, `bank.eu`) |
| `node.wait_for(port)` | Waits until the node listens on `port`. A node boots like a machine, so a connect made at once can be refused |
| `node.crash()` | The node's program dies: every process on it stops at once, its listeners close (connects are refused), and its connections break (the other end reads a reset). What it wrote to files stays |
| `node.restart()` | The node starts again from nothing: `start` runs in a new process. A node that's up crashes first |
| `node.alive()` | Whether it's up |
| `sim.partition(a, b)` | Cuts the network between two nodes, both ways. What each sends waits, and arrives in order when the link heals. A connect hangs: a time limit gives up, and without one it fails after 75 seconds, as TCP does. A close or a crash isn't seen across the cut |
| `sim.partition_one_way(from, to)` | Cuts one way only: `to` sees requests arrive, but its answers vanish. Real networks do this (a firewall rule, a broken route) |
| `sim.heal(a, b)`, `sim.heal_all()` | Heals the link (or every link). What waited is delivered |
| `node.skew(ms)` | The node's wall clock is off by `ms` (negative: behind). `time.now()` on it says so; `time.now_ms()`, a stopwatch, is unchanged |
| `node.slow_disk(ms)` | Each `sync()` on the node takes `ms` longer, until `slow_disk(0)`. Two servers with one job each think they're alone when a disk stands still for longer than a lock lasts, and that's hard to try any other way |
| `sim.test()`, `sim.named(name)`, `sim.here()` | The test itself as a node (to cut it off or skew it), a node by its name, and the name of the node the running process is on. Setting or cutting a node needs a seeded run, as `sim.node` does, and says so |

**Or let the seed do it.** `--faults crash,partition,skew` makes those decisions on messages between nodes, at moments nobody would think to test. Each fault is listed in [The faults](#the-faults). They change nothing in a test without nodes.

**Isolation comes from the language.** Simulators for other languages have to keep each simulated machine's global state apart inside one test process. In BinX there's little to keep apart: there are no global variables, and processes share no memory. The names of channels (`channel_named`) and of processes (`process.register`) are each node's own, and a crash takes them with what waited there. A node is simply the processes started on it, so a crash can't leave another node's state half-changed. Two things do cross between nodes without the network, and a test should avoid them for what it's testing:

- **A channel** captured by a node's start function is shared memory: messages on it don't go through the network, so partitions don't cut it. That's fine for a test to observe what nodes do (as in the examples), but not for nodes to talk to each other.
- **Files** are the machine's real disk, shared by every node. Give each node its own folder.

## What's simulated, and what stays real

| | Under a seed |
|---|---|
| `net.listen(port)` | A simulated listener: no real port is opened, so a test can't clash with another program on the machine |
| `net.connect("localhost", port)` (also `127.0.0.1`, `::1`) to a port **the program itself** listens on | A simulated connection, with the faults asked for |
| `net.connect(node, port)` to a [node](#several-machines-in-one-test)'s name (or `"test"`) | A simulated connection to what that node listens on; refused if nothing does. Never the real network |
| `net.connect("localhost", port)` to a port the program listened on and then closed | Refused, inside the simulation, as a real machine would: the port stays the program's, so the replay can't depend on the real network |
| `net.connect` to another host, or to a local port the program never listened on (a database in Docker, say) | **Real**, through the system. Real time passes while it waits, and no faults are added: BinX can't replay what another machine does |
| `file.sync()`, `fs.sync(path)` | A simulated millisecond, or longer with `slow_disk` and the `disk` fault. The real disk isn't asked: a crashed node keeps what it wrote, and nothing here cuts the power |
| `tls` and `http` on simulated connections | Simulated too: TLS handshakes, certificates and HTTP go through the same in-memory network |
| The [limits of a server](server-limits.md) (silence, connections, connections of one visitor) | Not there: simulated visitors all come from one machine. Test your limits without a seed |
| The order processes run in, the clock, `time.sleep`, time limits | Decided by the seed, as described in [Races](testing.md#races---seeds-and---seed) |

**Turning it off:** `--net real` runs a seeded test on the real network, with no faults. That's useful when a test listens on a port for another program to connect to (`curl`, a browser). `--net sim` is the default, so you never need to write it.

## When to use it

- **Anything that talks over the network:** clients, servers, retries, pools, protocols. `binx test --seeds 200 --faults all` on every push, and a larger number nightly in CI.
- **Payments and anything else that must happen exactly once:** combine `reset` with the check that matters. Example: "after any number of dropped connections, the order is charged once".
- **Time limits:** `--faults stall` proves your `read_within` and `connect_within` really give up, and that the code after them handles it.
- **A test that fails with faults:** don't make it more lenient. A network did that to your code, and one day a real one will too.

## Outside `binx test`

Any program can run on the simulated network. Set the variables yourself:

```sh
BINX_SEED=212 BINX_FAULTS=all ./app
```

| Variable | Values |
|---|---|
| `BINX_SEED` | The seed: turns on seeded runs (one thread, the virtual clock, the simulated network) |
| `BINX_FAULTS` | `all`, `none`, or a list like `split,reset:10`. Needs `BINX_SEED` |
| `BINX_NET` | `sim` (the default under a seed) or `real`. Needs `BINX_SEED` |

A mistake in them stops the program before it starts, with a message saying what's wrong: an unknown fault, a percentage above 100, faults without a seed, or faults with `BINX_NET=real`.

## How it works

The simulated network is about 900 lines of C in the runtime, in [`runtime/simnet.c`](https://github.com/binx-lang/compiler/blob/main/runtime/simnet.c):

- **Sockets:** each simulated socket gets a number no real socket can have. `net`, `tls` and `http` check that number before calling the system. As on the real network, several processes can wait on one socket (acceptors on a listener): something new wakes them all, and those that find nothing wait again.
- **Connections:** each one is two queues of messages in memory. Every message is stamped with the virtual time it arrives.
- **The scheduler:** a reader waiting for a message is woken when that time comes. When every process is waiting, the virtual clock jumps straight to the next arrival, the next timer or the next time limit.
- **The seed's random numbers** make every decision: a delay, a split, a reset. The same seed gives the same decisions in the same order.
- **One thread:** a seeded program runs on one thread, so there are no locks, and nothing else can change the order.
- **Nodes:** each process records the node it runs on (its spawner's), and each simulated socket the node it belongs to. A crash stops that node's processes the way `process.stop` does and breaks its sockets. A restart spawns its start function again. A cut is a rule "from A to B, until T": while it holds, segments are stamped "held" instead of with an arrival time, and healing gives them the current time, in order. A skew is added to `time.now()` for that node's processes.

If a seeded program reaches a point where every process waits on a simulated connection that nothing will ever write to, BinX stops it at once and says so (`deadlock: every process is waiting on a simulated connection`) instead of hanging until the test's time limit.
