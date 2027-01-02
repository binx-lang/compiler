# Calling other servers: the HTTP client

`http.get(url)` and its siblings call APIs, webhooks and other services over HTTP and HTTPS. You chain the settings you need, and the request is sent only when you name its verb (`get`, `post`, `put`, `patch`, `delete`, `head` or `send`).

```
import http
import json

type City {
  name: String
  population: Int
}

fn main() -> ! {
  let r = http.get("https://api.example.com/cities/montreal")?
  let city: City? = json.decode(r.body)
  print("{r.code}: {(city ?? City("?", 0)).name}")
}
```

It's part of the standard library (`import http`, the same module as the [server](stdlib.md#http-an-http11-server)): no package to add.

## The basics

**Settings first, the verb last.** A request is the verb alone, `http.get(url)`, or settings chained in front of it. Nothing goes over the network before the verb:

```
let r = http.with_token(token)
  .accept_json()
  .timeout(5_000)
  .get("https://api.example.com/orders")?
```

Every setting and every verb exists both ways: `http.timeout(5_000)` starts a request, and `.timeout(5_000)` adds to one. To build a request in steps, start from an empty one:

```
var r = http.request()
if signed {
  r = r.with_token(token)
}
let answer = r.get(url)?
```

A chain is a plain value. Keep one with the settings you always use, and add to it for each request. Adding never changes the original:

```
let api = http.base_url("https://api.example.com").with_token(token).timeout(5_000)

let orders = api.get("/orders")?
let one = api.with_query({"expand": "lines"}).get("/orders/7")?
```

**Sending data.** `post`, `put` and `patch` take any value and send it as JSON, like `http.json` does for a server's answers:

```
let r = api.post("/orders", Order("Laval", 3))?
```

For other bodies, set it, then use `send` with the verb:

```
api.with_form({"city": "Québec", "qty": "2"}).send("POST", "/orders")?    // a form
api.with_body("<order/>", "application/xml").send("POST", "/orders")?      // any text
api.with_bytes(png, "image/png").send("PUT", "/photos/7")?                  // binary data
```

**The answer** is an `http.Response`, the same type a server answers with:

| | |
|---|---|
| `r.code` | The status: `200`, `404`... |
| `r.body` | The body, as text. Binary bodies keep every byte: `r.body.to_bytes()` |
| `r.content_type` | Its `Content-Type` |
| `r.header_of(name)` | A header, in any case: `r.header_of("etag") ?? ""` |
| `r.successful()` | 2xx |
| `r.failed()` | 4xx or 5xx |
| `r.client_error()`, `r.server_error()`, `r.redirect()` | 4xx, 5xx, 3xx |
| `r.or_fail()` | The answer, or a failure when it's 4xx or 5xx (below) |

## When things go wrong

An answer with an error status (404, 500...) is still an answer: the request worked, the server said no. It comes back as a Response, so you can look at its code and body. A request that didn't get an answer at all (no connection, time out, a broken answer) is a failure.

```
let r = api.get("/orders/7")?           // fails only when there's no answer
if r.code == 404 {
  return NotFound("no order 7")
}
```

When any error status should be a failure, add `.or_fail()`. The status becomes the [failure kind](language.md#errors-t-catch-and-failure-kinds) you already know:

| Status | Kind |
|---|---|
| 400, 422 | `Invalid` |
| 401 | `Unauthorized` |
| 403 | `Forbidden` |
| 404 | `NotFound` |
| 409 | `Conflict` |
| 5xx | `Unavailable` |
| other 4xx | a plain failure |

```
let order = api.get("/orders/7")?.or_fail()?     // a 404 here fails with NotFound
```

Failures without an answer are `Unavailable` (can't connect, the time ran out, the server closed the connection mid-answer) or `Invalid` (the answer was malformed, or larger than allowed). Other cases: a plain failure when another try would end the same way (a certificate that isn't right, a file of certificates that isn't there), `Forbidden` when [`strict_network`](settings.md) doesn't allow the address or [`public_only`](#an-address-from-a-stranger) finds a private one, `NotFound` when `http.fake` has no answer for it, and with `sink`, the file's own failure.

**You never get a part of an answer as if it were all of it.** A body shorter than its announced length is a failure, and so is a connection that breaks before the end. When an answer has no length, the end of the connection ends it: then a reset is a failure too, and over HTTPS, so is a connection that closes without TLS's goodbye, which only the server can send.

## Settings

| Setting | What it does |
|---|---|
| `base_url(url)` | Paths like `"/orders"` go after it. Full URLs in a verb ignore it |
| `with_headers({"X-Name": "value"})` | Adds headers. Line breaks in values are removed, so a value can never add a header of its own. BinX writes `Host`, `Content-Length`, `Connection` and `Transfer-Encoding` itself: yours are ignored |
| `with_token(token)` | `Authorization: Bearer token` |
| `with_basic_auth(user, password)` | `Authorization: Basic ...` |
| `accept(type)`, `accept_json()` | The `Accept` header |
| `with_query({"q": "Trois-Rivières"})` | Adds to the URL's query, encoded for you |
| `with_body(text, type)`, `with_bytes(bytes, type)`, `with_json(value)`, `with_form(map)` | The body, for `send` |
| `timeout(ms)` | The whole request, sending it and its answer included, must finish in this time. Each retry and each redirect gets it again. Default 30 seconds |
| `over_unix(path)` | Through a Unix socket, to [a program on this computer](#a-program-on-this-computer) |
| `connect_timeout(ms)` | Connecting (and the TLS handshake) must finish in this time. Default 10 seconds |
| `retry(times, wait_ms)` | Tries again, `times` more times, waiting between tries, when the server is unreachable or answers 429 or 5xx. A refused certificate is final: the next try would end the same way. For any method: use it with a `POST` only when doing it twice is safe ([below](#connections-are-kept-and-reused)) |
| `without_redirecting()`, `max_redirects(n)` | Redirects are followed, up to 5 by default |
| `max_size(bytes)` | Larger answers fail with `Invalid`, so a huge answer can't fill the memory. A gzipped one counts unpacked, and unpacking stops at the limit: a small answer that holds gigabytes is refused too. Default 64 MB, and no limit with `sink` and `each_part` |
| `sink(path)`, `each_part(give)` | The answer goes to a file, or to a function piece by piece, instead of into memory ([below](#large-downloads)) |
| `with_cert(cert_file, key_file)` | A client certificate, for servers that ask for one (mutual TLS, below) |
| `with_ca(file)` | Trust this certificate authority for the server's certificate, instead of the system's |
| `public_only()` | Refuses private addresses, for a URL that came from a stranger ([below](#an-address-from-a-stranger)) |

Every request also sends `User-Agent: binx/<version>` (replace it with `with_headers`) and `Accept-Encoding: gzip`. Gzipped answers are unpacked for you, and then no longer have a `Content-Encoding` or `Content-Length`: both were about the packed one.

## Large downloads

An answer is kept in memory, up to 64 MB. `sink` writes it to a file as it comes instead, so a file of any size takes little memory:

```
let r = http.sink("orders.csv").get("https://example.com/orders.csv")?
if r.failed() {
  print("no file: {r.code} {r.body}")
}
```

- **The file is whole, or it isn't there.** Until the download is complete, it's in a file beside it whose name ends in `.part`, removed if the download fails, or if the process that downloads is stopped. A file that was already there is replaced only then, and the new one has its permissions: a file that only you could read stays so.
- Only a successful answer (2xx) is written. Any other is a normal answer, with its text in `r.body`, and touches no file.
- `timeout` is how long the server may stay silent, not how long the whole download may take.
- There's no size limit, unless you set `max_size`.
- The file holds what the server sent: nothing is unpacked. BinX asks for the answer not to be gzipped.

`each_part` calls your function with each piece, in order, to do something else with them:

```
fn count(piece: Bytes) -> ! {
  print("{piece.len()} bytes more")
}

fn main() -> ! {
  http.each_part(count).get("https://example.com/orders.csv")?
}
```

When your function fails, the download stops and fails with that. If the connection breaks once pieces may have been given, the failure has `e.fields["partial"]`, and `retry` doesn't start over: the first pieces would come twice.

## Redirects

301, 302, 303, 307 and 308 are followed. After anything but a `GET` or `HEAD`, a 301, 302 or 303 continues as a `GET` without the body. Other answers with a `Location` (300, 305) come back as they are. A redirect to **another host, port or scheme** drops the `Authorization` and `Cookie` headers, so a token for your API never reaches a site it redirects to. After `max_redirects`, the last redirect comes back as the answer.

## Addresses with spaces and accents

`http.get("https://example.com/photos/été à Laval.jpg")` works: what an address can't hold goes out encoded (`/photos/%C3%A9t%C3%A9%20%C3%A0%20Laval.jpg`), also in a redirect. What is encoded already stays as it is. For a value that may hold `/`, `?` or `&`, use [`url.encode`](stdlib.md) or `query`: only you know that they're part of it.

## Big uploads

A server may answer before it has the whole body: "sign in first", or "too big". BinX hears it while it sends, stops, and gives you that answer. A server that answers as it reads (one that converts a file, say) gets all of it and is heard meanwhile.

## An address from a stranger

A webhook, a picture to fetch, a link to preview: when a visitor chooses the URL, they can choose one of *your* network. `http://localhost:9200/` may be your search server, and `http://169.254.169.254/` answers with a cloud server's own keys. `public_only` refuses all of these:

```
import http

fn preview(url: String) -> http.Response! {
  let page = http.request().public_only().timeout(5_000).max_size(1_000_000).get(url)
  http.text("{page.code}, {page.body.len()} bytes")
}
```

- An address inside a private network, this computer's, a cloud's own services and reserved ones fail with `Forbidden`, however they're written (`127.0.0.1`, `0x7f.1`, `[::ffff:10.0.0.5]`, or a name that leads there).
- It checks the very addresses it connects to. A check of your own before the request can be fooled: the name is looked up twice, and a hostile one answers a public address first and a private one after.
- Redirects are checked too, each one.
- Behind a proxy it fails, since the proxy looks the name up: let the proxy refuse private addresses, or list the host in `NO_PROXY`.

For your own protocols there's `net.connect_public(host, port, ms)`.

## A program on this computer

Some programs answer HTTP on a [Unix socket](stdlib.md#unix-sockets-programs-of-one-computer), a file instead of an address. Docker is one. `over_unix` sends a request there:

```
import http

fn main() -> ! {
  let docker = http.over_unix("/var/run/docker.sock").base_url("http://docker")
  print(docker.get("/version")?.or_fail()?.body)
}
```

The URL still needs a server's name, which goes in the `Host` header and nowhere else. All the settings work as usual, and [proxies](#proxies) aren't used. With [strict network mode](sandbox.md#strict-network-mode), list the socket: `"unix:/var/run/docker.sock"`.

## Connections are kept and reused

A connection to a server stays open after its answer and is reused by the next request to the same server, from any process of the program, which avoids a new TCP connection and TLS handshake every time. A connection unused for 50 seconds is closed. One the server has closed meanwhile isn't used, and neither is one on which something came that nobody asked for: those bytes would be read as the answer to your next request. A 204 or a 304 that announces a body ends its connection too.

One case can't be told apart by any client: a server that answers a `HEAD`, and sends a body that doesn't belong there at the very moment your next request leaves. If you ask servers that you don't trust with `HEAD`, keep no connections: `http.keep_connections(0, 0)`.

**Not too many stay open.** A system allows a program only so many open files, and each connection is one. A program that asks a thousand servers would soon have none left, so at most a quarter of them hold kept connections (256 with a limit of 1,024). When there's no room, the one that waited longest closes. To change it, for the whole program:

```binx
import http

fn main() -> ! {
  http.keep_connections(20, 5_000)  // at most 20, each for at most 5 seconds
  let rates = http.get("https://example.com/rates")
  print(rates.code)
}
```

Raise it when you ask many different servers again and again; lower the time when a server or a firewall on the way closes connections sooner. `http.keep_connections(0, 0)` keeps none: each request then makes a connection of its own, which is slower.

**A request is never sent twice behind your back when that could matter.** A server can close a kept connection at the very moment a request goes out. The client can't know whether the request arrived, so it sends it again by itself, once and on a new connection, only when repeating it changes nothing: `GET`, `HEAD`, `PUT`, `DELETE`, `OPTIONS` and `TRACE`. A `POST` or a `PATCH` (a payment, an order) fails with `Unavailable` instead, and you decide: look whether it was done, or send it again.

When the API takes an `Idempotency-Key` header, as payment services do, give one: the server then knows a second copy, so the client sends the request again by itself, and `retry` is safe too:

```
let r = api.with_headers({"Idempotency-Key": order.id})
  .retry(3, 500)
  .post("/payments", payment)?
```

## Several requests at once: `http.pool`

`http.pool` sends a list of requests at the same time, each in its own process, and gives the results in the same order. Build each one with `call` instead of a verb:

```
let results = http.pool([
  api.call("GET", "/orders"),
  api.call("GET", "/customers"),
  api.with_body("ping", "text/plain").call("POST", "/health"),
])

for r in results {
  match r {
    ok(answer) -> print(answer.code)
    err(e) -> print("failed: {e.message}")
  }
}
```

One request failing doesn't stop the others.

## HTTPS and mutual TLS

`https://` URLs use TLS, and the server's certificate is checked against the system's certificate authorities (on macOS, the same ones Safari trusts). For a private authority, add `with_ca("ca.pem")`.

**Mutual TLS** (mTLS), common with banks, payment networks and Open Finance APIs, is when the server also asks for the client's certificate. Give yours with `with_cert`:

```
let bank = http.base_url("https://api.bank.example")
  .with_cert("client.pem", "client.key")
  .with_ca("bank-ca.pem")

let balance = bank.get("/accounts/123/balance")?.or_fail()?
```

## Proxies

The `HTTP_PROXY` and `HTTPS_PROXY` environment variables (or lowercase) send requests through a proxy, `https://` ones through a tunnel (`CONNECT`), so the proxy never sees what's inside. `NO_PROXY` lists hosts to reach directly: `NO_PROXY=localhost,.internal.example`, and networks: `10.0.0.0/8`. A proxy that asks who you are has it in its address, `HTTP_PROXY=http://user:password@proxy.example:3128`: BinX signs in with it, and no message shows it. The proxy's own address starts with `http://`: one with `https://` is refused, since BinX can't encrypt the way to the proxy itself yet, and your password for it would be readable there.

## Tracing follows every request

When the process has a trace (from the [observe](https://github.com/binx-packages/observe) package, or set by hand with `process.put("trace.id", ...)`), every request sends a W3C `traceparent` header with a new span of its own, plus `baggage` and `tracestate` when the process has them. The service you call then joins the same trace, without anything to add to your code.

With `trace.report` set to `"1"` (observe does this), each request also reports a `ClientSpan` (method, URL without its query, status, start and end) on the channel `binx.http.client`, which observe turns into client spans and the `http.client.request.duration` metric.

## Tests: faking requests

In tests, `http.fake` answers requests without the network. Give it patterns and the answers; `*` matches any text:

```
fn test_shows_the_city() {
  http.fake({
    "api.example.com/cities/*": http.json(City("Montreal", 1_762_949)),
    "api.example.com/down": http.text("down").status(503),
  })

  assert_eq(city_name("montreal"), "Montreal")

  http.assert_sent(fn(s: http.Sent) => s.url.ends_with("/cities/montreal"))
  http.assert_not_sent(fn(s: http.Sent) => s.method == "DELETE")
  http.stop_faking()
}
```

- A request matching no pattern **fails** ("http.fake has no response for ..."), so a test never calls a real server by accident.
- Write patterns without `https://`. The part after `?` counts too: end the pattern with `*` to accept any. The first pattern that matches answers.
- Fakes cover the process that called `http.fake` and every process it starts.
- `http.sent()` lists every faked request, oldest first: `method`, `url`, `headers` (the `Content-Type` too), `body` as text, and `data`, the same as bytes.

**When the answer depends on the request**, give a function. A failure it returns is what your program gets, so this is also how to test a server that can't be reached:

```
http.fake_with(fn(s: http.Sent) => s.method == "GET" ? http.json(City("Montreal", 1_762_949)) : http.text("").status(405))

fn unreachable(_s: http.Sent) -> http.Response! {
  Unavailable("can't connect")
}

http.fake_with(unreachable)
```

What the function itself asks goes to real servers. For rules, counting, connections that drop halfway and recording real servers, there's the package [`httpmock`](https://github.com/binx-packages/httpmock).

The real client is tested in the compiler's `tests/http_client.rs`: against BinX's own server, a hand-written server (chunks, kept connections, closed connections), HTTPS with a client certificate, a proxy, and the [simulated failing network](network-faults.md).
