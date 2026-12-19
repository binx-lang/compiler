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
  let c = net.accept(l) ?? panic("no client")
  net.write(c, "PING 1234567890")
  net.close(c)
}

fn test_reads_the_whole_message() {
  let l = net.listen(9000) ?? panic("no port")
  spawn serve(l)
  let c = net.connect("localhost", 9000) ?? panic("no connection")
  let got = net.read(c) ?? ""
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

- **Pick some:** `--faults split,reset`. **All of them:** `--faults all`. **None:** `--faults none`, the same as leaving the flag out.
- **Change how often:** add a percentage, `--faults reset:20,delay` (20% of writes reset, delays at their default), or `--faults all:10` (each fault 10% of the time). `0` turns a fault off.
- **No real waiting:** a 30-second stall and a 5-second time limit both run on the virtual clock, so a test with a thousand stalls still takes a fraction of a second.

Some things happen under a seed even without `--faults`, because real TCP does them too:

- The first write after the other end has closed is sometimes accepted, and its bytes are lost. The error only shows up on the next write. A successful `net.write` means the system took the bytes. It doesn't mean they arrived.
- A connection nobody accepted is closed when its listener closes.
- Writing to a closed connection fails. Reading one gives what was already sent, then `none`.

## What's simulated, and what stays real

| | Under a seed |
|---|---|
| `net.listen(port)` | A simulated listener: no real port is opened, so a test can't clash with another program on the machine |
| `net.connect("localhost", port)` (also `127.0.0.1`, `::1`) to a port **the program itself** listens on | A simulated connection, with the faults asked for |
| `net.connect("localhost", port)` to a port the program listened on and then closed | Refused, inside the simulation, as a real machine would: the port stays the program's, so the replay can't depend on the real network |
| `net.connect` to another host, or to a local port the program never listened on (a database in Docker, say) | **Real**, through the system. Real time passes while it waits, and no faults are added: BinX can't replay what another machine does |
| `tls` and `http` on simulated connections | Simulated too: TLS handshakes, certificates and HTTP go through the same in-memory network |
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

The simulated network is about 400 lines of C in the runtime, in [`runtime/simnet.c`](https://github.com/binx-lang/compiler/blob/main/runtime/simnet.c):

- **Sockets:** each simulated socket gets a number no real socket can have. `net`, `tls` and `http` check that number before calling the system.
- **Connections:** each one is two queues of messages in memory. Every message is stamped with the virtual time it arrives.
- **The scheduler:** a reader waiting for a message is woken when that time comes. When every process is waiting, the virtual clock jumps straight to the next arrival, the next timer or the next time limit.
- **The seed's random numbers** make every decision: a delay, a split, a reset. The same seed gives the same decisions in the same order.
- **One thread:** a seeded program runs on one thread, so there are no locks, and nothing else can change the order.

If a seeded program reaches a point where every process waits on a simulated connection that nothing will ever write to, BinX stops it at once and says so (`deadlock: every process is waiting on a simulated connection`) instead of hanging until the test's time limit.
