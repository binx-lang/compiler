# Keeping a server open for everybody

A server in BinX has limits from the first line you write: how long a client may be silent, how many can be connected at once, and how many places one visitor may take. This page says why they're there, what each one does, and how to raise it.

- [Why there are limits](#why-there-are-limits)
- [A server of your own](#a-server-of-your-own)
- [The limits, and how to change them](#the-limits-and-how-to-change-them)
- [A client that may be quiet](#a-client-that-may-be-quiet)
- [Web servers](#web-servers)
- [Behind a proxy](#behind-a-proxy)
- [More connections than the system allows](#more-connections-than-the-system-allows)
- [How full is it right now?](#how-full-is-it-right-now)
- [What limits can't do](#what-limits-cant-do)

## Why there are limits

A connection costs its visitor almost nothing, and it takes a place in your server. The operating system gives each program a number of places: often 1,024 on Linux, and 256 on a Mac.

Think of a café with 20 tables. Somebody sends 20 friends who sit down, order nothing and never leave. Nobody broke in, nobody stole anything, and the café is closed for everybody else.

The same works on a server without limits. One person with one laptop opens a thousand connections and says nothing. No password is needed, and nothing looks broken: the program is running, and nobody can reach it. It also happens without bad intentions, when a phone loses its signal in the middle of a conversation and never says goodbye.

So the limits are on by themselves. You don't have to know about this attack to be protected from it.

## A server of your own

`net.serve` takes a port and a function, which runs once for each client, in a process of its own:

```
import net

fn echo(conn: net.Conn) {
  while true {
    match conn.read() {
      some(data) -> {
        conn.write(data)
      }
      none -> return
    }
  }
}

fn main() -> ! {
  net.serve(9000, echo)
}
```

`read` gives `none` when the client leaves, and also when it was silent for a minute. The connection closes when `echo` ends, also when it crashes.

Encrypted, it's `tls.serve(9443, "cert.pem", "key.pem", echo)`, where `echo` takes a `tls.Conn`. The limits count from the first moment there too: a client that never begins the handshake is let go like any other.

## The limits, and how to change them

Give `serve_with` a `net.Limits`, and write only what should be different:

```
import net

fn answer(conn: net.Conn) {
  conn.write("Bonjour!\n")
}

fn main() -> ! {
  net.serve_with(9000, answer, net.Limits(silence: 300, per_visitor: 20))
}
```

| Setting | By itself | What it limits | Raise it when |
|---|---|---|---|
| `silence` | 60 | Seconds that a client may keep the server waiting, for what it sends or for taking what it's sent | Clients have good reasons to be quiet: a chat, a game, a sensor that reports every 10 minutes |
| `slowest` | 500 | The fewest bytes a second that a client may take, while what it's sent waits for it | Clients have a connection slower than that |
| `connections` | 10,000 | Connections at once. The next client waits until somebody leaves, or [gives way](#web-servers) | You expect more people at the same time, and [the system allows it](#more-connections-than-the-system-allows) |
| `per_visitor` | 100 | Connections at once from one address. One more is closed at once | Many people share one address: an office, a school, a mobile network, [a proxy](#behind-a-proxy) |
| `private_addresses` | `false` | Whether `per_visitor` counts private addresses too (`127.0.0.1`, `10.x`, `192.168.x`...) | The visitors are in your own network, with no proxy between |

- **0 is no limit**: `net.Limits(silence: 0)` lets a client be silent for ever. Then somebody can hold a place for ever too, so do it only where you know who connects.
- **A number below 0 is refused** with an `Invalid` failure: a mistake in a calculation never becomes "no limit".
- **Only the client's silence counts.** The time your function works, sleeps or asks a database isn't silence. A big answer that a slow client keeps taking isn't either, as long as it takes `slowest` bytes a second: with the usual numbers, 30 KB in each minute. What counts is what the client's own system says it has, not what waits in yours: the last megabytes of an answer may be on their way while your function already waits for the next question, and that isn't silence. That's a hundred times slower than an old phone, and one that takes a byte now and then only wants to keep its place, and your answer in memory.
- **A TLS handshake has the time of one silence in all**, however its letters come.
- **An IPv6 customer counts as one visitor**, by the first half of the address (its `/64` network): one customer usually has all of the other half. Some have thousands of those networks. All those of one site (its `/48`) have the places of four visitors together, and never more than half of the server's.
- **A listener has `serve` too**, for one address only, a Unix socket, or clients with certificates: `net.listen_on("127.0.0.1", 9000)?.serve(answer, net.Limits())`. It goes on until the listener closes.

With `accept()`, in a loop of your own, nothing of this is there: you decide everything, and you look after it.

## A client that may be quiet

Give everybody a short time to say who they are, and more to those who did:

```
import net

fn chat(conn: net.Conn) {
  let name = conn.read() ?? ""
  if name != "Ana" {
    return
  }
  conn.allow_silence(3600)          // an hour, for this one only

  while true {
    match conn.read() {
      some(line) -> {
        conn.write("{name}: {line}")
      }
      none -> return
    }
  }
}

fn main() -> ! {
  net.serve_with(9000, chat, net.Limits(silence: 10))
}
```

`allow_silence(0)` is for ever. A wait with a time of its own, like `conn.read_within(300_000)`, may also be longer than `silence`.

## Web servers

`http.serve` has the same protection, with [limits of its own](stdlib.md#limits) for each part of a request. `slowest` counts in both directions there: for the body that a client sends, too. `http.set_limits`, before `serve`, changes them:

```
import http

fn main() -> ! {
  http.set_limits(http.Limits(head: 10, connections: 20_000, per_visitor: 200))
  http.serve(8080, fn(_) => http.text("Bonjour!"))
}
```

`connections` is as many as the system allows by itself, and `per_visitor` a quarter of those: a web server often stands behind a service that brings many visitors from few addresses. WebSockets and streamed answers take a place for as long as they're open.

**When every place is taken, and somebody waits at the door, one gives way.** Otherwise a stranger with a few addresses could take all the places, for days, and it would cost them almost nothing: a download at 600 bytes a second keeps to `slowest`, and holds hardly any memory. One leaves for each that waits, in this order:

| Who | Why |
|---|---|
| A connection that waits for its next request, the longest first | It loses nothing: a browser opens another. One that hasn't asked anything yet gets five seconds, counted from its first letter: one letter now and then doesn't begin them again. Also when that wait has no limit (`idle: 0`) |
| The slowest download or upload, when the server waits for it and it moved less than 8 KB a second (16 times `slowest`) in ten seconds | It would hold the place for longest. Only the last ten seconds count, so a fast beginning doesn't pay for standing still |
| A download or upload that has just begun, and moved less than that for five seconds. An upload that was announced has begun, also when nothing of it came | Otherwise somebody could hang up every nine seconds, come back, and never be slow |

With places free, or nobody at the door, nothing happens: a slow phone may take as long as it needs. A download that moves keeps its place, too. (The server sees it move when the client's system says that it has room again, which can be only every megabyte or two. So on a full server, a program that reads slowly on purpose, like a video player, can be taken for one that stands still: allow more `connections`.) One that is cut off ends there: `write` gives `false`, now and from then on, and the client sees a broken download, never one with a part missing in the middle. `slowest: 0` turns the second and the third off. A server of your own (`net.serve`) does the same for its slow clients.

**WebSockets and streamed answers have a share of the places:** three quarters. One that has nothing to say looks just like an honest visitor, so nobody can tell which should leave. With the share, there are always places for short requests. One more gets a `503` with `Retry-After`. If your server does little else, give them more with `streams` (0 is any number):

```
import http

fn main() -> ! {
  // A chat: nearly every connection is a WebSocket.
  http.set_limits(http.Limits(connections: 20_000, streams: 19_000))
  http.serve(8080, fn(_) => http.text("Bonjour!"))
}
```

**Uploads have a limit together, too.** The body of a request is kept in memory until your function has answered. One may have 16 MB (`max_body`), and all of them together `kept` bytes: a quarter of the memory of the machine, or of the container. (A body counts twice while it comes in. When you set `kept` yourself, give it at least twice `max_body`: below that, the largest bodies are refused with a `503`, even one alone.) Without that, thirty connections with half an upload each would take half a gigabyte, and a few hundred the whole machine. One visitor gets a quarter of `kept`, and always room for one body, so nobody can use it up alone. Private addresses count like in `per_visitor`: only when `private_addresses` is on.

Whoever finds no room gets a `503` with a `Retry-After` of 1 to 5 seconds, and can send it again. Bytes count when they arrive, not when they're announced, and twice until the body is put together, because that takes twice the memory for a moment. Raise it for a server that takes many large uploads and does little else:

```
import http

fn main() -> ! {
  // Up to 100 MB each, and 4 GB together.
  http.set_limits(http.Limits(max_body: 100_000_000, kept: 4_000_000_000))
  http.serve(8080, fn(req) => http.text("{req.body.len()} bytes"))
}
```

**A WebSocket's message counts as an upload until it's whole.** A stranger could begin one of a megabyte on each connection, never end it, and hold that memory for nothing. So as soon as more than 16 KB of a message have come, it takes its room in `kept`, and has to go on like a request's body: at least `slowest` bytes for each second, looked at every `body` seconds (500 and 60 by themselves). What happens to one that can't go on:

| Why | Close code |
|---|---|
| It came too slowly | `1008` |
| There was no room, or it had to give its room to somebody else | `1013`, "try again later" |
| It was larger than `max_message` | `1009` |

Your function gets an `Invalid` failure with that code in `e.fields["code"]`. A connection that says nothing has no such limit: it holds nothing, and [pings](stdlib.md#websocket-settings) find out whether it's still there. If your clients send many large messages, raise `kept`; if they're on very slow lines, lower `slowest`.

**Answers have one of their own.** A big answer stays in memory until its client has taken it, and a stranger can ask for many and read none. All answers of more than 16 KB may take `unread` bytes together, a quarter of the memory by itself, and one visitor a quarter of that (always one answer, however big). Whoever finds no room gets a `503` too, never half an answer. It's a limit apart from the uploads', so that one can't use up the other's room.

Three things don't count, because they take no memory for each client: small answers, answers that you [stream](stdlib.md#streamed-answers-and-server-sent-events), and a page that your program keeps anyway, such as one that it made once at the start and gives to everybody. For large files, streaming is the better way:

```
import http

fn main() -> ! {
  // Reports of 50 MB, made in memory: up to 8 GB of them at once.
  http.set_limits(http.Limits(unread: 8_000_000_000))
  http.serve(8080, fn(_) => http.text("a long report"))
}
```

**While there's no room, whoever holds much and moves little gives way.** Somebody who wants to shut the others out has to fill the room and keep it full. They can do that slowly, so that it costs them nothing. So when a client finds no room, the server looks for the one that would need longest to move again what it holds. If that's more than 10 seconds, that client gives its room to the new one: an upload gets the `503` with `Retry-After`, and a download ends there. Some examples, on a server that's full:

| A client that | Would need | What happens |
|---|---|---|
| has sent 100 KB of a photo from a phone, at 15 KB a second | 7 seconds | It goes on |
| has sent 16 MB, at 5 MB a second | 3 seconds | It goes on |
| has sent 1.5 MB, and now a few KB a second | minutes | It gives way first |

- **Nothing happens while there's room.** Then a slow client only has to keep up with `slowest`.
- **One at a time.** Only as many give way as the new client needs, the slowest for its size first.
- **Nobody gives way to somebody who needs more.** So a big upload can't push out a phone on a slow line. Only a client that hardly moves, less than 8 KB a second (16 times `slowest`), gives way to anybody.
- **Big uploads don't end each other.** Who moves 32 KB a second or more (64 times `slowest`) gives way only to somebody who needs at most a quarter of that room. Otherwise the last to come would always end the ones before, and none would arrive.
- **New clients aren't safe either.** For the first second or so, the server doesn't know how fast somebody is. When none of the others can give way, the new one that holds the most does, and only to somebody who needs at most a quarter of that. Otherwise an attacker would hang up and come back all the time, always be new, and keep the room for good. One that took nothing of its answer for a quarter of a second also gives way to somebody who needs as much as it holds. (What the client's own system takes at the start, often some hundred kilobytes, doesn't help it: the time counts from there.) And somebody who doesn't say how big an upload will be ends no other new one: each looks small while it begins.
- **Many small ones are still one visitor.** When nobody gives way by the rules above, the address (or the IPv6 site) that holds the most in all gives some back: only when that's more than four times what the new client and its own address would have, and its largest first. What only just began, so that its speed isn't known, goes when its address holds more at all. So somebody can't keep the room with a hundred connections that each hold a little, and a visitor with one upload never loses it this way. It needs the visitors' own addresses: behind a proxy they all have the proxy's, so let the proxy hold slow uploads and downloads (nginx does by itself), or limit each visitor there. From one address, the newest all look the same: somebody may be refused in the middle of a burst, and gets through by asking again.

It protects small requests best. On a slow line, a large upload can still lose its place while the server is full: let the client send it again after `Retry-After`, in smaller parts if you can, or raise `kept`. The program also writes one line a minute to its error output, with the setting's name: that's the reason for the `503`s.

To limit how many *requests* somebody may send, use the package [`throttle`](https://github.com/binx-packages/throttle): it answers a `429` that says when to come back.

## Behind a proxy

Behind nginx, a load balancer or Docker's own network, every connection comes from the proxy's address. That address is nearly always a private one, and those aren't counted by themselves: otherwise the proxy would be one visitor with too many connections.

It also means that your server can't tell the visitors apart, and **one of them could take every place through the proxy**. Only the proxy sees who they are, so the limit for each belongs there. In nginx:

```nginx
# in http { }
limit_conn_zone $binary_remote_addr zone=visitors:10m;

# in server { }
limit_conn visitors 100;
```

nginx also waits for a whole request before it passes it on, and takes your answers at once, so slow clients keep its places and not yours.

A service on the internet in front of your server, such as Cloudflare, connects from public addresses of its own, and each brings many visitors. Then `per_visitor` counts the service, not your visitors: raise it, or make it 0, and let your firewall accept only that service's addresses.

`silence` and `connections` work the same with or without a proxy.

## More connections than the system allows

The system counts connections as open files, and BinX never uses more than three quarters of what it allows: the rest stays free for your files, your database and the servers you call. So with 1,024 there's room for 768 clients, whatever `connections` says. To have more, tell the system:

| Where the server runs | What to write |
|---|---|
| A terminal | `ulimit -n 65536`, and then start the program there |
| systemd | `LimitNOFILE=65536`, under `[Service]` |
| Docker | `docker run --ulimit nofile=65536:65536 ...` |
| Docker Compose | `ulimits:` with `nofile: 65536`, under the service |

Then raise `connections` too, if you want more than 10,000 in `net` or `tls`. A client that waits costs little: in BinX, a process of its own for each one takes a few hundred bytes to begin with, and the system keeps some kilobytes for each connection.

## How full is it right now?

[`binx top`](cli.md#binx-top) shows each server of a running program: the connections inside, the most it lets in, the most there ever were, and how many it turned away. Look at it before you change a limit: a server whose highest number stays far below doesn't need more places.

## What limits can't do

- **Thousands of computers at once.** When an attack comes from many addresses, each one stays below `per_visitor`, and together they fill the server. It goes on running, and answers again when they leave, but meanwhile it's full. That is stopped before it reaches your program: by the firewall, or by a service such as Cloudflare.
- **A client that sends one letter every 50 seconds** to a server of your own (`net.serve`) isn't silent: only you know what a complete message is there. A web server does know, and lets it go. If a conversation must be over by some time, measure it yourself: note `time.now_ms()` at the start, and give each `conn.read_within(ms)` only what's left.
- **Many new TLS connections, one after the other.** Each handshake costs the server some work before your code runs, and a client that leaves at once never has many connections open. A firewall or a proxy can limit how many *new* ones an address makes in a second.
- **Many visitors who each make your server call another one.** Those calls need places too, from the quarter that's kept free: 256 with a limit of 1,024. When they run out, a call fails with `Unavailable`. [Raise the system's limit](#more-connections-than-the-system-allows) on a server that calls others a lot.
- **Somebody who is let in and asks for hard work.** Limit what one request may cost: the size of what you accept, how many results you look for, how often one person may ask.
