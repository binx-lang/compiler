# Standard library

The standard library is written in BinX (`std/*.bx`, compiled into the `binx` binary) on top of a small C runtime. Import a module to use it:

```
import http
import json
```

The standard library's `extern fn`s (functions implemented in C) are private to their module: your code reaches the operating system through the safe functions listed here. For C code of your own, see [Using C libraries](c-libraries.md).

The modules keep their safety checks even when your program is built with `--unchecked`.

## `env`: environment variables and `.env` files

```
import env

fn main() {
  match env.load() {                      // reads .env, if there is one
    ok -> print("settings loaded")
    err(e) -> print(e.message)            // e.g. ".env line 4: expected NAME=value"
  }
  let city = env.get("CITY") ?? "Montreal"
  print("orders for {city}")
}
```

| Function | Meaning |
|---|---|
| `env.get(name) -> String?` | The variable's value, or `none` if it isn't set |
| `env.set(name, value) -> !` | Sets a variable, for this program and the programs it starts |
| `env.load() -> !` | Reads `.env` in the current folder if it exists (no file is not an error) |
| `env.load_file(path) -> !` | Reads a `.env`-style file that must exist. A name that comes twice has its last value |
| `env.settings(Type) -> Type!` | Fills a type from environment variables, or fails listing every missing or unreadable one (below) |
| `env.settings(Type, prefix) -> Type!` | The same, with every variable's name starting with `prefix` (`"APP_"`) |

The `.env` format is the usual one:

```
# comments start with #
APP_NAME=Bixi Tracker
API_KEY=                          # empty, until you fill it in
export DB_HOST=localhost          # "export " is allowed; " #" starts a comment
GREETING="bonjour\nmonde"         # double quotes: \n is a line break, \t a tab, \" a quote, \\ a backslash
PASSWORD='p#ss word'              # single quotes: taken exactly as written
```

A quote that is never closed is a failure that names the line. A variable that is already set in the real environment keeps its value: the file only fills in what's missing. That way a server's settings always win over a `.env` committed by mistake.

### Settings checked at start: `env.settings(Config)`

Describe the settings once, as a type, and fill it at start:

```
import env

type Config {
  database_url: String     // from DATABASE_URL: required
  port: Int                // from PORT: must be a whole number
  tax_rate: Decimal        // TAX_RATE=14.975, exactly
  debug: Bool?             // may be missing: none
  city: String = "Laval"   // may be missing: Laval
}

fn main() -> ! {
  env.load()?                          // .env first, if there is one
  let config = env.settings(Config)?
  print("listening on {config.port}")
}
```

- Each field reads the variable with its name in capitals: `database_url` reads `DATABASE_URL`. `env.settings(Config, "APP_")` reads `APP_DATABASE_URL`, `APP_PORT`, ...
- Fields can be `String`, `Int`, `Float`, `Decimal`, `Bool` (`true`/`false`, also `1`/`0`, `yes`/`no`, `on`/`off`) or an enum whose cases have no fields ([its text](language.md#an-enum-as-text): `MODE must be one of test, live`), or optional (`Int?`) when they may be missing. A field with a default (`port: Int = 8080`) keeps it when its variable is missing. Anything else is a compile error that names the field.
- **Every problem at once.** A missing or unreadable variable fails the call (an `Invalid` error) with all of them listed: `settings: DATABASE_URL is missing; PORT must be a whole number`. With `?` in `main`, the program stops at start with that message, instead of failing hours later when the code first reads a setting.
- **Values are never repeated in messages**, since a setting can be a password: the message says `PORT must be a whole number`, not what it was.
- An empty variable (`PORT=`) counts as missing, except for a `String`, where it's the empty text.
- The type is an ordinary value afterwards: pass it around, read its fields. It works for a type from another file too: `env.settings(app.Config)`.


## `fs`: files and folders

```
import fs

fn total_minutes(path: String) -> Int! {
  let f = fs.open(path)?                  // gzip files are decompressed as they're read
  var total = 0
  while true {
    match f.read_line()? {                // one line at a time: any file size works
      some(line) -> total += line.to_int() ?? 0
      none -> break                       // the end of the file
    }
  }
  f.close()?
  total
}

fn main() {
  match total_minutes("trips.txt.gz") {
    ok(n) -> print("{n} minutes")
    err(e) -> print(e.message)            // could not open "trips.txt.gz": no such file or folder
  }
}
```

**Whole files**

| Function | Meaning |
|---|---|
| `fs.read(path) -> String!` | The whole file (decompressed if it is gzip). Fails if it isn't text (UTF-8): `fs.read_bytes` reads any file |
| `fs.lines(path) -> List[String]!` | Every line, without the line endings. Fails if one isn't text (UTF-8) |
| `fs.write(path, text) -> !` | Creates the file, or replaces what it holds |
| `fs.append(path, text) -> !` | Adds to the end, creating the file if needed |
| `fs.read_bytes(path) -> Bytes!` | The whole file as [Bytes](language.md#bytes) (decompressed if it is gzip): for data that isn't text |
| `fs.read_raw(path) -> Bytes!` | The whole file as it is on the disk: a gzip file stays packed. To copy it, hash it or send it |
| `fs.write_bytes(path, data) -> !` | Creates the file, or replaces what it holds, with these Bytes |

**Streaming** (for files of any size: only one line or chunk is in memory at a time)

| Function | Meaning |
|---|---|
| `fs.open(path) -> fs.File!` | Opens a file to read |
| `fs.open_raw(path) -> fs.File!` | `fs.open`, but a gzip file is read as it is on the disk, still packed |
| `fs.create(path) -> fs.File!` | Creates a file to write, or empties an existing one |
| `fs.open_append(path) -> fs.File!` | Opens a file to add to its end, creating it if needed |
| `file.read_line() -> String?!` | The next line without its `\n` or `\r\n` (and the last one without a `\r` at its end); `none` at the end. Fails if the line isn't text (UTF-8); the next call gives the line after it |
| `file.read_chunk(max) -> String?!` | Up to `max` bytes; `none` at the end. A letter is never cut in two: it comes whole, with the next chunk if needed. Fails if the bytes aren't text (UTF-8) |
| `file.read_block(count) -> Bytes?!` | The next `count` bytes: exactly `count`, fewer only at the end of the file; `none` at the end. For files of fixed-size records |
| `file.write_text(text) -> !` | Writes `text` (buffered) |
| `file.write_block(data) -> !` | Writes Bytes (buffered) |
| `file.seek(pos) -> !` | The next read starts `pos` bytes from the file's start. To split a big file across processes, each reading its own part (see `os.cores`). Not for gzip files, which can only be read from their start. |
| `file.position() -> Int!` | How many bytes from the file's start the next read, or write, is. Keep it with each line to come back to that line with `seek`. Not for gzip files |
| `file.write_line(line) -> !` | Writes `line` and `\n` |
| `file.flush() -> !` | Hands what's buffered to the system: other programs see it, and it stays if this one is killed. When it fails halfway (a full disk), the next try writes only what's left |
| `file.moved() -> Bool!` | Whether the name it was opened by now leads to another file, or to none: a log that `logrotate` renamed. Writing goes on in the file that's open |
| `file.sync() -> !` | Waits until everything written so far is [really on the disk](#safe-from-a-power-cut-sync) |
| `file.close() -> !` | Writes what's left and closes. A written file is only complete after `close`. |

**Folders and information**

| Function | Meaning |
|---|---|
| `fs.exists(path) -> Bool` | Whether a file or folder is there |
| `fs.is_dir(path) -> Bool` | Whether it is a folder |
| `fs.size(path) -> Int!` | The size in bytes |
| `fs.info(path) -> fs.Info!` | [What it is](#what-a-file-is-info), its size, when it changed, its permissions |
| `fs.link_info(path) -> fs.Info!` | The same, but of a link it says what the link itself is |
| `fs.list(path) -> List[String]!` | The names in a folder, sorted |
| `fs.entries(path) -> List[fs.Entry]!` | The names in a folder, sorted, with the `kind` of each: `Entry(name, kind)`. Quicker than `is_dir` for each one |
| `fs.copy(from, to) -> !` | Copies one file, as it is (a gzip file stays packed), replacing what `to` holds. A new file gets the same permissions, less what the system takes from every new file (`umask`; `fs.set_permissions` gives exactly what you say); one that was there keeps its own |
| `fs.set_permissions(path, "755") -> !` | Who may read, write and run it, as `chmod` writes it. In a [sandbox](sandbox.md) on Linux it's refused |
| `fs.set_changed(path, time.now()) -> !` | Changes when the file says it changed last. In a sandbox on Linux it's refused |
| `fs.link(target, path) -> !` | Creates a symbolic link at `path` that leads to `target`. A `target` that doesn't start with `/` is looked for from the link's own folder |
| `fs.read_link(path) -> String!` | Where a link leads, as it's written in it |
| `fs.real_path(path) -> String!` | The whole path from `/`, without links, `.` or `..`. It has to exist |
| `fs.make_dir(path) -> !` | Creates a folder and any missing folders above it |
| `fs.rename(from, to) -> !` | Gives a file or folder another name, on the same disk. A file already at `to` is replaced in one step: write to another name, then rename, and nobody reads half a file |
| `fs.sync(path) -> !` | The same as `file.sync()`, for a file by its name; for a folder, the names in it are [really on the disk](#safe-from-a-power-cut-sync) |
| `fs.remove(path) -> !` | Removes a file or an empty folder |
| `fs.remove_all(path) -> !` | Removes a file, or a folder and everything in it. Symbolic links are removed, never followed, so nothing outside the folder is touched, also when another program puts a link in the way meanwhile. `/` is refused, and so is a path that ends with `.` or `..`: `uploads/{name}` with the name `..` would be the folder above. What can't be removed stays, the rest goes, and the failure names it. |
| `fs.temp_dir() -> String!` | A folder for temporary files: private to this program, and removed with everything in it when the program ends, even if it crashes or is killed. The same one every time it's asked for, made again if the system cleaned it away meanwhile (Linux and macOS remove what nobody used for some days). It's made in `TMPDIR` (or `/tmp`); in a [sandbox](sandbox.md#a-folder-for-temporary-files) it needs `"temp": true` |

### What a file is: `info`

```binx
import fs

fn main() -> ! {
  fs.write("invoice.txt", "total: 14.37\n")
  let file = fs.info("invoice.txt")
  print("{file.kind}, {file.size} bytes, changed {file.changed.ago()}")
  print(file.permissions())

  for entry in fs.entries(".") {
    match entry.kind {
      Folder -> print("{entry.name}/")
      _ -> print(entry.name)
    }
  }
}
```

| Of an `fs.Info` | Meaning |
|---|---|
| `kind` | `fs.Regular` (an ordinary file, `"file"` as a text), `fs.Folder`, `fs.Link` (only from `link_info` and `entries`) or `fs.Other` (a socket, a device) |
| `size` | In bytes |
| `changed` | When it changed last, a [`time.Time`](#time-dates-durations-and-waiting) in UTC |
| `permissions()` | As `chmod` writes them: `"644"`, `"755"`. `mode` has them as a number |
| `owner`, `group` | The numbers of the user and the group it belongs to |
| `same_file(other)` | Whether both are one file under two names. `disk` and `number` are what it compares |

**Errors say what happened**, in the error's `message`: `could not open "data.csv": no such file or folder`, `could not remove "out": the folder is not empty`, `could not create "/etc/app.log": permission denied`. Each is a result (`T!`), so the compiler won't let you ignore one. Their kind is `Failed`, also when the file doesn't exist: to answer 404 in a web server, ask `fs.exists(path)` first.

<a id="safe-from-a-power-cut-sync"></a>**Safe from a power cut: `sync`.** What a program writes stays in the system's memory for some seconds before it goes to the disk. If the program crashes, nothing is lost. If the power goes, those seconds are. `sync` waits until the disk really has it:

```binx
import fs

// Keeps the settings: after a power cut, the old ones are there or the new
// ones, whole.
fn keep(folder: String, settings: String) -> ! {
  let f = fs.create("{folder}/settings.new")
  f.write_text(settings)
  f.sync()                                                       // the content
  f.close()
  fs.rename("{folder}/settings.new", "{folder}/settings.json")
  fs.sync(folder)                                                // the new name
}

fn main() -> ! {
  let folder = fs.temp_dir()
  keep(folder, "\{\"city\": \"Montreal\"\}")
  print(fs.read("{folder}/settings.json"))
}
```

The disk takes some milliseconds for each `sync` (about 5 on a Mac's), and other processes run meanwhile. So write many lines, then `sync` once. When it fails, treat the file as lost: the disk doesn't say which part it has, and every later `sync` of that open file fails too. A database does all this for you. Under a seed (`binx test --seeds`) a sync takes a simulated millisecond and doesn't wait for the real disk.

**gzip is built in.** `fs.open` and `fs.read` recognise gzip by its first bytes (not by the name), including files of several gzip parts such as the `bgzip` files used for sequencing data (`.fastq.gz`, `.vcf.gz`). The data's checksum is verified: a damaged file gives `its checksum doesn't match: the data is damaged`, and a cut-off one `the file ends too early (it is truncated)`, never silently wrong data. To write gzip, use [`gzip.compress`](#gzip) and `fs.write_bytes`. Zstandard, LZ4, Snappy and ZIP are [packages](packages.md).

**Speed.** Reading is buffered (64 KB at a time) and line splitting uses the C library's fastest search. Counting the lines of a 204 MB FASTQ file takes 0.20 s plain and 0.47 s gzipped (36 MB) on an M-series Mac. A file operation keeps its thread busy while the disk answers; other threads keep running the other processes.

## `http`: an HTTP/1.1 server

To call other servers, see [the HTTP client](http-client.md): `http.with_token(t).get(url)`.

```
import http

type Hello {
  message: String
}

fn route(req: http.Request) -> http.Response {
  match req.path {
    "/" -> http.json(Hello("Hello!"))
    "/health" -> http.text("ok")
    _ -> http.text("not found").status(404)
  }
}

fn main() -> ! {
  http.serve(8080, route)
}
```

### Serving

| Function | Meaning |
|---|---|
| `http.serve(port: Int, handler: fn(http.Request) -> http.Response) -> !` | Listens on `port` (all interfaces) and calls `handler` for every request, until the program is asked to stop (then it shuts down gracefully and returns). It fails when it can't listen: `Unavailable` when another program already uses the port ("port 8080 is already in use"), `Forbidden` when this one may not use it. With `?`, the program says so and stops; with `catch e`, it can try another port. |
| `http.serve_on(listener, 0, handler, shutdown, http.start_plain)` | Serves on a listener you opened yourself (`net.listen`), without TLS: `spawn` it in a test, and stop it with the process. |
| `http.serve_with(port, handler, shutdown) -> !` | The same, choosing what a stop request does (an `http.Shutdown`): `http.Graceful(seconds)` or `http.Immediate`. |
| `http.serve_at(address, port, handler, shutdown) -> !` | `serve_with`, on one of this computer's addresses only: `http.serve_at("127.0.0.1", 8080, route, http.Graceful(30))` answers programs on this computer, such as nginx in front of it, and nobody else. |
| `http.serve_unix(path, who, handler, shutdown) -> !` | `serve_with`, on a [Unix socket](#unix-sockets-programs-of-one-computer): `http.serve_unix("/run/shop.sock", net.MyGroup, route, http.Graceful(30))`. In nginx: `proxy_pass http://unix:/run/shop.sock;`. `req.ip()` is `""` there |
| `http.serve_tls(port, cert, key, handler) -> !` | HTTPS: the same server, encrypted with TLS 1.2 or 1.3. `cert` and `key` are PEM files: the certificate (with its chain) and its private key, from Let's Encrypt for example. If they can't be used, it fails and says why (`the private key "key.pem" doesn't belong to the certificate "cert.pem"`). |
| `http.serve_tls_with(port, cert, key, handler, shutdown) -> !` | `serve_tls`, choosing what a stop request does. |

```
fn main() -> ! {
  http.serve_tls(443, "/etc/letsencrypt/live/example.com/fullchain.pem", "/etc/letsencrypt/live/example.com/privkey.pem", route)?
}
```

HTTPS uses [`tls`](#tls-encrypted-connections), so it has the same guarantees. Programs that only use `http.serve` don't include any TLS code.

Each connection runs in its own lightweight process, so a slow client never holds up the others. Connections are kept alive between requests (HTTP/1.1 keep-alive), and pipelined requests are answered in order.

**One visitor can't take every place.** One address gets at most a quarter of the connections that the server has room for, and when it's full, new clients wait until somebody leaves: see [Keeping a server open for everybody](server-limits.md).

**Slow clients** can't hold a server's connections for ever. A request's head must arrive within 60 seconds, its body may not stop arriving for 60 seconds (either is answered `408 Request Timeout`), and a connection with no new request closes after 75 seconds: nginx's limits. A client that stops reading its answer is let go after 60 seconds too, or that answer would stay in memory for ever; one that reads slowly has all the time it needs. `http.set_limits`, called before `serve`, picks others, in seconds; 0 is no limit:

```
http.set_limits(http.Limits(head: 10, body: 30, idle: 120, send: 30))   // each has its default: 60, 60, 75 and 60
```

**A refused client can read why.** After a `400`, `408`, `413` or `431`, the server goes on listening for up to 2 seconds (`closing` in `http.Limits`; 0 closes at once) before it closes the connection: closed while the client is still sending, the system may throw the answer away, and an upload that's too big would look like a broken connection.

They cover only waits for the client: a handler, and an answer it streams, take the time they need. Behind a load balancer, keep `idle` above the balancer's own (60 seconds on AWS), so it never uses a connection the server is closing. Seeded tests (`binx test --seed`) have no limits.

### Stopping: graceful shutdown

When the server gets `SIGTERM` (from `kill`, Docker, Kubernetes or a system shutdown) or Ctrl+C, it finishes what it began before it ends:

1. It stops accepting connections at once, so a load balancer sends new clients elsewhere.
2. Requests already in progress run to the end, and their answers say `Connection: close`. Idle keep-alive connections are simply closed, at once.
3. When none are left, or after 30 seconds at most, `serve` returns, so code after it runs (close files, flush logs), and the program exits with status 0.

```
fn main() -> ! {
  http.serve(8080, route)?                              // graceful, 30 seconds at most
  print("bye")                                         // runs after the shutdown
}

http.serve_with(8080, route, http.Graceful(5))?         // wait 5 seconds at most
http.serve_with(8080, route, http.Immediate)?           // stop everything at once (exit status 143, or 130 for Ctrl+C)
```

A second `SIGTERM` or Ctrl+C always stops the program at once (`binx: second stop signal: stopping now`), so a shutdown that hangs never traps you. Two within a tenth of a second count as one, and so does a stop that `binx run` or `binx guard` passes on after the program got it too (Ctrl+C and systemd send it to both). `SIGHUP` keeps its usual effect on a server. Docker and Kubernetes send `SIGTERM` and wait (10 and 30 seconds by default) before forcing a stop: keep your limit below theirs.

### `http.Request`

| Field or method | Type | Meaning |
|---|---|---|
| `req.method` | `String` | `"GET"`, `"POST"` and so on |
| `req.path` | `String` | The path without the query: `"/users/1"` |
| `req.query_string` | `String` | Everything after `?`, or `""`. Like the path, as the browser sent it: `%20` for a space, `%C3%A9` for `é`. `req.query("page")` reads one value of it |
| `req.version` | `String` | `"HTTP/1.1"` or `"HTTP/1.0"` |
| `req.body` | `String` | The request body, whether it was sent with a `Content-Length` or in chunks |
| `req.head` | `String` | The request line and headers as they came, up to and including the blank line (not the body) |
| `req.body_bytes()` | `Bytes` | The same body as `Bytes`, for binary uploads (images, protobuf, gzipped data): the exact bytes, not copied |
| `req.header(name)` | `String?` | A header's value; the name is case-insensitive |
| `req.headers()` | `List[http.Header]` | Every header (`name` lowercased, `value`), in the order they came |
| `req.param(name)`, `req.query(name)`, `req.form(name)`, `req.cookie(name)` | [`url.Value`](#url-addresses-and-the-values-in-them) | [One value that was sent](web.md#reading-what-was-sent): `req.query("page").int() ?? 1` |
| `req.validated()`, `req.query_values()` | your type, or a failure | [A type filled](web.md#filling-a-type) from the form or JSON, or from the address: `let order: NewOrder = req.validated()` |
| `req.file(name)`, `req.files(name)` | `http.Upload?`, `List[http.Upload]` | [Uploaded files](web.md#uploaded-files) |
| `req.url()` | [`url.Url`](#url-addresses-and-the-values-in-them) | The whole address in parts: scheme, host, port, path, query |
| `req.ip()` | `String` | The address of who connected ([behind a proxy](web.md#who-is-asking), the proxy's) |
| `req.secure`, `req.tls()` | `Bool`, `http.Tls?` | Whether it came over HTTPS, and what is known from it: the TLS version, the JA4 `fingerprint` that [tells browsers and bots apart](web.md#who-is-asking), the visitor's `certificate` |
| `req.content_type()` | `String` | `"application/json"`, lowercase and without its settings; `""` when not said |
| `req.query_names()`, `req.form_names()` | `List[String]` | The names that were sent, each once |
| `req.route` | `String` | The [route](web.md#routes) that answers, as it was written: `/orders/{id}` |
| `req.with(name, value)`, `req.note(name)` | `http.Request`, `url.Value` | [A note](web.md#routes) for whoever handles the request next |

### Making a response

| Function | Result |
|---|---|
| `http.json(value)` | 200, `application/json`. `value` is any encodable value (see `json`). |
| `http.text(body)` | 200, `text/plain; charset=utf-8` |
| `http.html(body)` | 200, `text/html; charset=utf-8`. Only HTML the program wrote: a visitor's text goes through `http.escape` first ([why](attributes.md#text-that-is-code)) |
| `http.escape(text)` | The text made safe inside HTML: `<`, `>`, `&` and both quotes become `&lt;`, `&gt;`, `&amp;`, `&quot;` and `&#39;` |
| `http.bytes(data, content_type)` | 200 with binary data as the body (`Bytes`): an image, a download, gzipped or protobuf data. `http.bytes(gzip.compress(page.to_bytes()), "text/html").with_header("Content-Encoding", "gzip")` |
| `res.status(code)` | The same response with another status code |
| `res.with_header(name, value)` | The same response with an extra header. `Content-Type` replaces the one it had. `Content-Length`, `Transfer-Encoding` and `Keep-Alive` are the server's to write, so they're left out: a length that isn't the body's makes the next answer unreadable. Two have a use: `Connection: close` ends the connection after this answer, and `Content-Length` on an answer to `HEAD` says how long the page would be when you know it without making it |
| `res.with_cookie(name, value)`, `res.set_cookie(http.Cookie(...))`, `res.without_cookie(name)` | The same response, setting or removing [a cookie](web.md#cookies) |
| `http.redirect(path)`, `http.redirect_away(address)` | 303, to [another page of this site](web.md#redirects), or to another site |

These chain: `http.text("gone").status(410).with_header("Cache-Control", "no-store")`.

### Streamed answers and Server-Sent Events

Most answers are made whole, then sent. A streamed answer is written while the handler runs: live updates to a page (Server-Sent Events), progress of a long job, a big export sent row by row. The handler returns `http.events(run)` or `http.stream(content_type, run)`; the server sends the head, then calls `run` in the connection's process with an `http.Stream`, and everything `run` writes goes to the client at once.

```binx
import http
import time

// Each truck that leaves the depot, as it leaves: one event a second.
fn follow(s: http.Stream) {
  var n = 0
  while s.alive() and n < 5 {
    n += 1
    s.send(http.Event(data: "truck {n} left Laval", name: "left", id: "{n}"))
    time.sleep(1_000)
  }
}

// A CSV export written as it's made, row by row.
fn export(s: http.Stream) {
  s.write("city,tax\n")
  s.write("Montreal,14.975\n")
  s.write("Quebec,14.975\n")
}

fn route(req: http.Request) -> http.Response {
  match req.path {
    "/trucks" -> http.events(follow)
    "/export.csv" -> http.stream("text/csv", export).with_header("Content-Disposition", "attachment")
    _ -> http.text("not found").status(404)
  }
}

fn main() -> ! {
  http.serve(8080, route)
}
```

`curl -N localhost:8080/trucks` prints each event as it comes:

```
event: left
id: 1
data: truck 1 left Laval

```

A browser reads the events with `EventSource`, which also reconnects by itself when the connection drops (sending the last `id` back in the `Last-Event-ID` header):

```js
const trucks = new EventSource("/trucks");
trucks.addEventListener("left", (e) => console.log(e.data, "event", e.lastEventId));
trucks.onmessage = (e) => console.log(e.data);   // events without a name
```

| Function or method | What it does |
|---|---|
| `http.events(run: fn(http.Stream)) -> Response` | A Server-Sent Events stream (`text/event-stream`), with `Cache-Control: no-cache` and `X-Accel-Buffering: no` (so nginx doesn't hold it back). |
| `http.stream(content_type, run: fn(http.Stream)) -> Response` | A streamed answer of any type. Both can take `.status(code)` and `.with_header(name, value)` before they're returned. |
| `s.send(event: http.Event) -> Bool` | Sends one event. |
| `s.data(text) -> Bool` | Sends an event with only data: what the browser's `onmessage` gets. |
| `s.event(name, text) -> Bool` | Sends a named event: the browser's `addEventListener(name, ...)` gets it. |
| `s.comment(text) -> Bool` | Sends a comment line (`: text`), which browsers ignore. Send one every 15 to 30 seconds on a quiet stream: it keeps proxies from closing it, and finds out sooner that the client has gone. |
| `s.write(text) -> Bool` | Sends text as it is (for `http.stream`). |
| `s.write_bytes(data: Bytes) -> Bool` | Sends bytes as they are: any data, not only text. |
| `s.alive() -> Bool` | Whether the client is still there and the server isn't stopping. It looks without waiting and without writing: loop on it. |

Every write returns `false` when it couldn't get through (the client has gone). `http.Event(data, name: "", id: "", retry: 0)` holds one event: `data` may have several lines (each becomes a `data:` line, as the standard wants); `name` is its type (none: `message`); `id` comes back in `Last-Event-ID` when the browser reconnects; `retry` tells the browser how many milliseconds to wait before reconnecting. A line break in `name` or `id` becomes a space, so text from outside can't add fields of its own. `event.encode()` gives the event as the stream carries it.

How it travels: HTTP/1.1 chunks (`Transfer-Encoding: chunked`), each write one chunk. Other processes may have the `Stream` too: each write goes out whole, one after another. One that is stopped in the middle of a write ends the connection, as nothing can come after half a chunk. When `run` returns, the answer ends and the connection serves the client's next request (keep-alive). An HTTP/1.0 client can't read chunks: it gets the bytes as they are, and the end of the connection ends the answer. `alive()` turns false when the client closes the connection (a closed tab, a dropped network), over TLS too, and when the server begins a [graceful shutdown](#stopping-graceful-shutdown), so a stream that loops on `alive()` ends by itself and the server can stop. With status 204 or 304 only the head goes out, since no client reads a body after those, and `run` isn't called. Each stream holds its connection's process, which is cheap: thousands of open streams are fine.

### Failures: the right status by itself

A handler can return `http.Response!`: anything in it that can fail passes up by itself. `http.answer` turns the result into a response: the response itself when it worked, or the status for the [failure kind](language.md#kinds-of-failure-notfound-invalid-) and a JSON body when it failed.

```
fn show_order(req: http.Request) -> http.Response! {
  let id = req.path.replace("/orders/", "").to_int() ?? 0
  let order = find_order(id)           // NotFound("order 42 not found") passes up
  http.json(order)
}

fn route(req: http.Request) -> http.Response {
  http.answer(show_order(req))
}
```

| Failure | Status | Body |
|---|---|---|
| `NotFound(message)` | 404 Not Found | `{"error":"order 42 not found","fields":{}}` |
| `Invalid(message, fields)` | 422 Unprocessable Content | `{"error":"check the order","fields":{"id":"must be positive"}}` |
| `Unauthorized(message)` | 401 Unauthorized | `{"error":"sign in first","fields":{}}` |
| `Forbidden(message)` | 403 Forbidden | `{"error":"only the owner can do this","fields":{}}` |
| `Conflict(message)` | 409 Conflict | `{"error":"the seat is taken","fields":{}}` |
| `Unavailable(message)` | 503 Service Unavailable | `{"error":"the payment service is down","fields":{}}` |
| `Failed(message)`, `error(message)` | 500 Internal Server Error | `{"error":"Internal Server Error","fields":{}}` |

Every failure gets the same JSON shape, `{"error": ..., "fields": {...}}`, so a client reads one format; `fields` is empty except for `Invalid`.

A `Failed` is a problem on the server's side, and its message can hold internal details (a host name, a query), so the client only sees "Internal Server Error" and the real message goes to the log (standard error, as `error: ...`).

| Function | What it does |
|---|---|
| `http.answer(result)` | `Response!` to `Response`: the response, or `http.failure(e)` |
| `http.failure(e)` | The response for an `Error`: its status and JSON body |
| `http.status_of(kind)` | The status for a `Failure` kind: `http.status_of(e.kind)` |

### Routes

`http.routes()` says which function answers which address: `.get('/orders/{id}', orders.show)`, groups, and checks that run before. [Requests, forms and routes](web.md) shows all of it, with a small API.

### Limits

`http.set_limits(http.Limits(...))`, before `serve`, changes what a server puts up with:

| Setting | Default | What it limits |
|---|---|---|
| `head` | 60 | Seconds from the connection, or a request's first byte, to the end of its headers |
| `body` | 60 | Seconds without enough of a request's body (see `slowest`); then a `408` |
| `idle` | 75 | Seconds between an answer and the client's next request |
| `send` | 60 | Seconds in which the client doesn't take enough of its answer (see `slowest`); then the connection closes, and a stream's `write` gives `false` |
| `slowest` | 500 | Bytes a second that a client must send of a body, or take of an answer, while the server waits for it: with 500, each 60 seconds bring 30 KB, or the rest. 0 is any speed |
| `closing` | 2 | Seconds to go on listening after refusing a request, so the client can read why |
| `max_body` | 16,777,216 | Bytes in a request's body (16 MB); it's kept in memory. 0: no bodies at all |
| `kept` | `none` | Bytes that the bodies of all requests may take in memory together; without room, the client gets a `503` with `Retry-After`. One visitor gets a quarter of it. `none` is a quarter of the machine's memory, or the container's; 0 any number |
| `unread` | `none` | The same for answers of more than 16 KB that their clients haven't taken yet. What you stream doesn't count, nor a page that the program keeps anyway |
| `max_fields` | 1,000 | Fields and files read from one form: what comes after them isn't looked at, and `validated()` refuses the form. 0: none |
| `connections` | 0 | Connections at once, WebSockets included; the next client waits until somebody leaves or [gives way](server-limits.md#web-servers). 0 is as many as the system allows, with a quarter of its open files kept free |
| `streams` | none | How many of those places WebSockets and streamed answers may have; one more gets a 503. none is three quarters, 0 any number |
| `per_visitor` | `none` | Connections at once from one address; more are closed at once. `none` is a quarter of all the places, 0 any number |
| `private_addresses` | `false` | Whether `per_visitor` counts private addresses too. A proxy in front has one, and brings everybody's connections |

[Keeping a server open for everybody](server-limits.md) says why they're there and how to raise them, also the system's own. A number below 0 changes nothing: a mistake never takes a limit away.

### Testing a handler without a network

`http.respond_to(raw, handler)` gives the full response text your handler produces for one raw request, as the server would send it (without the `Date`, so a test can compare it). Malformed requests get the same error response the server sends. It needs no sockets, so it also works in the browser playground.

`http.incoming(method, address)` makes a request by itself, for a function that takes one or for [routes](web.md#testing): `app.answer(http.incoming("GET", "/orders/2"))`.

```
let res = http.respond_to("GET /users?page=2 HTTP/1.1\r\nHost: example\r\n\r\n", route)
print(res)    // HTTP/1.1 200 OK, headers, then the body
```

### Built-in protection

The server answers bad input itself, before your handler runs:

| Situation | Response |
|---|---|
| Malformed request line or headers | `400 Bad Request`, then closes |
| Invalid `Content-Length` | `400 Bad Request`, then closes |
| HTTP/1.1 without a `Host` header, two of them, or an address in full (`GET http://shop.test/menu`) for another host than `Host` says | `400 Bad Request`, then closes: a proxy in front could believe one and your program the other |
| Two answers to where the body ends: different `Content-Length`s, one together with `Transfer-Encoding`, an encoding other than `chunked` | `400 Bad Request`, then closes |
| Request head larger than 64 KB | `431 Request Header Fields Too Large`, then closes |
| Body larger than 16 MB ([`max_body`](#limits)) | `413 Content Too Large`, then closes |
| A client that asks before sending its body (`Expect: 100-continue`, as curl does with a big one) | `100 Continue`, then the body is read; one larger than 16 MB gets its `413` without being sent |

What other programs send is understood as they mean it: an address in full in the first line, as proxies write it, is the same as its path; one empty line before a request is passed over; and an HTTP/1.0 client that asks to keep the connection (`ab -k`) is told that it stays. Every answer has its `Date`, unless yours has one.

An answer that you got from another server can be returned as it is: `http.get(address)?` in a handler. Its own headers go along, without those about the other connection.

If your handler crashes (a panic), only that connection's process stops. Its memory and socket are released, and every other connection keeps being served.

## `websocket`: two-way connections

A WebSocket stays open, and both sides write whenever they want: chat, live maps, games, shared documents. It starts as an HTTP request, so it lives on the same port and in the same handler as your pages. When only the server has news, [Server-Sent Events](#streamed-answers-and-server-sent-events) are simpler.

```binx
import http
import websocket

// One visitor. Each connection has a process of its own, so this is plain
// top-to-bottom code.
fn talk(ws: websocket.Socket) -> ! {
  ws.send("Bonjour!")
  while true {
    match ws.receive_text()? {
      some(text) -> ws.send("You said: {text}")
      none -> return                          // they left
    }
  }
}

fn route(req: http.Request) -> http.Response {
  match req.path {
    "/live" -> websocket.accept(req, talk)
    _ -> http.text("not found").status(404)
  }
}

fn main() -> ! {
  http.serve(8080, route)
}
```

In the browser:

```js
const ws = new WebSocket("ws://localhost:8080/live");   // wss:// with serve_tls
ws.onmessage = (e) => console.log(e.data);
ws.onopen = () => ws.send("salut");
```

And from another BinX program:

```
let ws = websocket.connect("wss://live.example.com/trucks")
ws.send("follow 42")
let first = ws.receive_text()                 // String?: none when it closed
ws.close()
```

| Function | What it does |
|---|---|
| `websocket.accept(req, run) -> Response` | Return it from the handler: `run` gets the connection as a `websocket.Socket`, and the connection closes when `run` returns. If `run` fails, the message goes to the log, and the visitor only hears code 1011 |
| `websocket.accept_with(req, options, run)` | The same, with [settings](#websocket-settings) |
| `websocket.connect(url) -> Socket!` | Connects to a server, in 10 seconds at most. What it answers instead of a WebSocket becomes the failure: `Unauthorized` for a 401, `NotFound` for a 404 |
| `websocket.connect_with(url, options, request)` | With settings, and an [HTTP request](http-client.md#settings) carrying what the server asks for: `http.request().with_token(token).timeout(5_000)`. Certificates and proxies work as in any request |
| `websocket.send_to_all(sockets, text) -> List[Socket]` | Sends one text to many connections, and gives those still open. The message is prepared once for everyone |

Pings, and the other side's goodbye, are handled while a process is in `receive()`: a program that only sends should still have one process receiving.

| On a `Socket` | What it does |
|---|---|
| `receive() -> Message?!` | Waits for the next message, `Text(text)` or `Binary(data)`; `none` when the other side closed. Fails with `Unavailable` when the connection was lost, `Invalid` when the other side broke the protocol |
| `receive_text() -> String?!` | The same, for text only: a binary message ends the connection |
| `send(text) -> Bool!`, `send_bytes(data)`, `send_message(m)` | Sends a message; `false` when the connection has closed. Fails with `Unavailable`, and closes, when the other side doesn't take it in time |
| `send_json(value)` | Sends any value as JSON |
| `is_open() -> Bool` | Whether it can still send, as far as this side has heard |
| `close()`, `close_with(code, why)` | Says goodbye, waits for the other side's, and closes. Codes: 1000 normal, 1001 going away, 1008 not allowed, 3000 to 4999 your own |
| `ws.protocol` | The protocol agreed on, `""` for none |

**Many people in one room.** A process holds the list of connections, and the visitors' processes send it what happens: [`examples/servers/chat.bx`](../examples/servers/chat.bx) is a whole chat room, page included. Any process may send on a connection or close it, and messages never mix. One at a time may receive: a second one that asks meanwhile gets a `Conflict`.

**What it takes care of:** pings and pongs, the closing handshake, messages that come in pieces, and checking that text is valid UTF-8. A connection that goes quiet gets a ping, so a phone that lost its network is noticed. BinX fails none of the 517 cases of [Autobahn](https://github.com/crossbario/autobahn-testsuite), the test suite other implementations use, as a server and as a client; it declines the ones that ask for a smaller compression window, as the standard allows.

**Speed.** Messages of 32 bytes echoed per second on an Apple M1, the client on the same computer, without TLS:

| Connections | BinX | Go (gorilla) | Rust (tungstenite) | Rust (fastwebsockets) |
|---|---|---|---|---|
| 1 | 36,400 | 38,200 | 33,700 | 35,200 |
| 4 | 107,000 | 70,200 | 76,200 | 79,300 |
| 64 | 135,800 | 112,100 | 117,600 | 133,800 |
| 1,000 | 127,300 | 105,500 | 105,500 | 122,300 |
| 64, with messages of 4 KB | 125,900 | 84,500 | 112,500 | 119,600 |
| 64, sending 16 messages before reading | 1,898,000 | 336,700 | 366,300 | 375,900 |

(The first two rows are the middle of 12 runs taken in turns; the others the best of three.)

**Why the last row is so different.** Nearly all of this work is the system's own network calls. When several messages arrive at once, BinX keeps their answers for a moment and sends them in one call. An answer never waits for something slow: it leaves as soon as the messages that arrived are used up, or when the program waits, crashes or has computed for about 10 ms. With `together: false`, each leaves by itself.

**Other sites' pages are refused.** A browser sends your visitor's cookies with a WebSocket, whichever site the page is from, so any page could speak in their name. BinX answers 403 unless the page is yours or listed in `origins`.

**Several processes may send on one connection.** They take turns, in the order they asked, and each one's messages arrive in its order. While somebody waits, one that sends without a pause lets them through.

**When the server stops**, it doesn't wait for open WebSockets, which could last for days: they're cut, and a page should connect again.

### WebSocket settings

`websocket.Options(max_message: 65_536, compress: true)`; each has a default:

| Setting | Default | What it is |
|---|---|---|
| `max_message` | 1 MB | The largest message taken, in bytes, also once unpacked: a longer one ends the connection. One that is still coming in counts as an upload, and must keep moving: [why, and how to change it](server-limits.md#web-servers) |
| `ping_every` | 30,000 ms | A ping goes out after this long without hearing anything; as long again without an answer, and the connection counts as lost. A slow listener that still takes what was sent before the ping isn't lost, and neither is one whose ping had to wait for messages to go out first. `0`: never |
| `write_within` | 10,000 ms | How long the other side may take to accept a message, and to answer when the connection closes |
| `behind` | 256 KB | In a room, how many bytes a slow listener may be behind before it's closed. `send_to_all` never waits for it: what it didn't take yet waits in order, and the others go on. Without a limit, a listener that reads nothing would fill your memory with messages it never takes. Raise it when one burst of your messages is larger than that and your listeners are on slow lines |
| `compress` | `false` | Packs messages of 32 bytes and more, when the other side can too: less traffic, more work |
| `together` | `true` | The answers to messages that arrived at once leave in one network call (see above). With TLS, each always leaves by itself |
| `protocols` | `[]` | The protocols spoken on top, best first: `["graphql-transport-ws"]` |
| `origins` | `[]` | Server: the other sites whose pages may connect, like `"https://app.example.com"`; `"*"` is any |

### Another protocol: `http.upgrade`

`http.upgrade("name", run)` answers `101 Switching Protocols` and gives `run` the bare connection, for a protocol of your own that starts as an HTTP request; `http.request().upgrade(url, "name")` asks a server for one. Both give an `http.Upgraded`: `read(ms) -> Bytes?!`, `write(data, ms) -> Bool!`, `close()`, and `rest`, what had already arrived.

## `tls`: encrypted connections

TLS 1.2 and 1.3, for HTTPS and anything else that runs over TLS (databases, mail, your own protocols). It's [mbedTLS](https://www.trustedfirmware.org/projects/mbed-tls/) 3.6 LTS, a widely audited TLS library, built into BinX: programs stay single files that need no OpenSSL where they run, and programs that don't use TLS don't include it.

```
import tls

fn main() {
  match tls.connect("example.com", 443) {
    ok(conn) -> {
      conn.write("GET / HTTP/1.1\r\nHost: example.com\r\nConnection: close\r\n\r\n")
      print(conn.read() ?? "")
      conn.close()
    }
    err(e) -> print(e.message)
  }
}
```

| Function | Meaning |
|---|---|
| `tls.connect(host, port) -> tls.Conn!` | Connects and checks the server's certificate against the certificate authorities this computer trusts. One that may sign for some names only (a company's own, say) isn't believed for others. |
| `tls.connect_with(host, port, ca_file) -> tls.Conn!` | The same, trusting the authorities in `ca_file` (PEM) instead: for a private or self-made authority. |
| `tls.connect_alpn(host, port, protocols, ca_file) -> tls.Conn!` | `connect` that also offers `protocols` with ALPN, most wanted first: `["h2"]` for HTTP/2 and gRPC. `ca_file` is a PEM file of authorities, or `""` for the system's. |
| `tls.serve(port, cert, key, answer: fn(tls.Conn)) -> !` | A TLS server for as long as the program runs: `answer` runs for each client, in a process of its own. With the limits of `net.Limits()`, which count from before the handshake: see [Keeping a server open for everybody](server-limits.md). |
| `tls.serve_with(port, cert, key, answer, limits: net.Limits) -> !` | `serve` with limits of your own. |
| `listener.serve(answer, limits: net.Limits) -> !` | The same on a listener you opened, with ALPN or certificates of clients. It goes on until the listener closes. |
| `conn.allow_silence(seconds: Int) -> Bool` | Inside a `serve`: how long this client may be silent from now on, as in [`net`](#net-tcp-and-udp). |
| `tls.listen(port, cert, key) -> tls.Listener!` | A TLS server: the certificate (PEM, with its chain) and its private key. |
| `tls.listen_on(address, port, cert, key) -> tls.Listener!` | `listen`, on one of this computer's addresses only, like [`net.listen_on`](#net-tcp-and-udp). |
| `tls.listen_alpn(port, cert, key, protocols) -> tls.Listener!` | `listen` that agrees on one of `protocols` with clients offering ALPN: the first in this list that the client offers too (the server's order wins). A client offering only others is refused; one offering none gets in. |
| `c.key_exchange() -> String` | How the connection's keys were agreed on: `"X25519MLKEM768"` (which [holds against quantum computers](#quantum-computers) too), `"X25519"`, `"P-256"` or `"P-384"`. `""` before the handshake: on a server, ask after the first read or write. |
| `c.alpn() -> String` | The protocol ALPN agreed on (`"h2"`, `"http/1.1"`...), or `""` if none was (the other side doesn't do ALPN). |
| `listener.accept() -> tls.Conn?` | The next client; `none` once the listener is closed, and only then. Its handshake happens on the first read or write, in the process that handles it, so a slow client never holds up `accept`. |
| `tls.upgrade(tcp, host) -> tls.Conn!`, `tls.upgrade_with(tcp, host, ca_file)` | TLS on a connection opened with `net.connect`, for protocols that start in plain text and then switch (PostgreSQL, SMTP's STARTTLS). On an error, `tcp` is closed. |
| `conn.read() -> String?`, `conn.write(data) -> Bool`, `conn.close()` | As in [`net`](#net-tcp-and-udp), encrypted. `close` tells the other side, as TLS asks. Closing twice, or using a closed connection, is harmless: reads give `none`, writes `false`. |
| `conn.read_within(ms: Int) -> String?` | As `read`, but waits at most `ms` milliseconds: `none` if nothing arrived in time. The connection stays open. |
| `conn.read_bytes() -> Bytes?`, `conn.write_bytes(data) -> Bool` | The same for binary data. |
| `conn.read_bytes_within(ms: Int) -> Bytes?!` | As `read_bytes`, but waits at most `ms` milliseconds. It tells the three outcomes apart: the data, `none` when the other side closed the connection, or an `Unavailable` failure when nothing arrived in time (the connection stays open). |
| `conn.write_bytes_within(data, ms: Int) -> Bool!` | As `write_bytes`, but gives up after `ms` milliseconds with an `Unavailable` failure: `write_bytes` waits for as long as the other side doesn't read. Part of the data may have been sent, so close the connection then. |
| `listener.close_listener()` | Stops listening. |

**Client settings and mutual TLS (mTLS).** For more than the defaults, put the settings in a `tls.Client` and connect with `tls.connect_using`. Mutual TLS means the client shows a certificate too, so the server knows who is calling; payment networks, open banking and many partner APIs require it.

```
import tls

fn main() {
  // ca_file, cert, key, protocols: "" or [] for the defaults
  let settings = tls.Client("", "certs/client.pem", "certs/client.key", [])
  let conn = tls.connect_using("api.partner-bank.ca", 443, settings, 10_000) catch e {
    print("couldn't connect: {e.message}")
    return
  }
  conn.write("...")
  conn.close()
}
```

| Function | Meaning |
|---|---|
| `tls.Client(ca_file, cert, key, protocols)` | The settings: authorities to trust (`""`: the system's), a client certificate and its private key (both, or both `""`), ALPN protocols (`[]`: none). `tls.client()` is all defaults. |
| `tls.connect_using(host, port, settings, ms) -> tls.Conn!` | Connects with `settings`. `ms` covers connecting **and** the handshake: a server that accepts the connection but never finishes the handshake is an error after `ms`, not a wait forever. |
| `tls.upgrade_using(tcp, host, settings, deadline) -> tls.Conn!` | `upgrade` with settings; `deadline` is a `time.now_ms()` moment. |
| `tls.listen_clients(port, cert, key, client_ca) -> tls.Listener!` | A server that **requires** each client's certificate, signed by an authority in `client_ca`. A client without one, or with one from another authority, is refused during the handshake. |
| `tls.listen_using(port, cert, key, client_ca, protocols) -> tls.Listener!` | Every server option at once: client certificates required (as `listen_clients`) unless `client_ca` is `""`, and ALPN (as `listen_alpn`) unless `protocols` is `[]`. gRPC with mTLS needs both: `tls.listen_using(443, cert, key, "certs/clients-ca.pem", ["h2"])`. |
| `c.peer_certificate() -> tls.Certificate?` | The other side's certificate in full: `subject`, `issuer`, `serial`, `fingerprint` (its SHA-256), `valid_from` and `valid_until` (a certificate that never ends says the year 9999: here that is the last moment a `time.Time` holds, in 2262). `none` when it showed none. |
| `c.version()`, `c.cipher()` | `"TLS 1.3"` or `"TLS 1.2"`, and how it's encrypted. `""` before the handshake. |
| `c.server_name() -> String` | On a server: the name of the site the client asked for (SNI). |
| `c.fingerprint() -> String` | On a server: the client's [JA4 fingerprint](web.md#who-is-asking), which tells which program it is. |
| `c.peer_subject() -> String` | Who the other side's certificate names, like `"CN=montreal-payments, O=Shop"`: the server's, or with mutual TLS the client's, to decide what it may do. `""` when it showed none. Read it after the first read or write: the handshake happens then. |

The errors say what's wrong: only one of the certificate and key given, a file that can't be read, a key that doesn't belong to its certificate, or a handshake that took too long.

**Which authorities "the system's" means.** On Linux, the distribution's bundle (`/etc/ssl/certs/...`). On macOS, the Keychain's trusted roots, the ones Safari uses. `SSL_CERT_FILE` (a PEM file) or `SSL_CERT_DIR` (a folder of them) replace them on both. When what they name can't be read or has no certificate, connecting fails and says so: the system's authorities don't come back without your knowing.

**The certificate is always checked**, and there is no way to turn that off. It must be for the name you connected to (or the IP address), unexpired, and signed by a trusted authority. When it isn't, the error says which:

```
the certificate of "expired.badssl.com" was refused: it has expired
the certificate of "wrong.host.badssl.com" was refused: it is for a different name
the certificate of "localhost" was refused: it isn't signed by a trusted certificate authority
```

On Linux, the distribution's bundle is `/etc/ssl/cert.pem` on Alpine, `/etc/ssl/certs/ca-certificates.crt` on Debian and Ubuntu, `/etc/pki/tls/certs/ca-bundle.crt` on Fedora and RHEL. A `scratch` container has none: copy a CA bundle in and point `SSL_CERT_FILE` at it.

What's on: ECDHE key exchange only (X25519MLKEM768, X25519, P-256, P-384), so past traffic stays secret even if a key leaks later; AES-GCM and ChaCha20-Poly1305; RSA and ECDSA certificates. What's off: TLS 1.0 and 1.1, renegotiation, static RSA key exchange, and old ciphers.

## `crypto`: hashing, MACs and secure random bytes

```
import crypto

let digest = crypto.sha256("hello".to_bytes()).hex()
let token = crypto.random_bytes(32)
let signature = crypto.hmac_sha256(secret, body.to_bytes())
if not crypto.equal(signature, claimed) {
  print("bad signature")
}
```

| Function | Gives |
|---|---|
| `crypto.sha256(data) -> Bytes` | The SHA-256 hash: 32 bytes. |
| `crypto.sha512(data) -> Bytes` | The SHA-512 hash: 64 bytes. |
| `crypto.hmac_sha512(key, msg) -> Bytes` | HMAC-SHA-512: 64 bytes. |
| `crypto.sha384(data) -> Bytes` | The SHA-384 hash: 48 bytes. |
| `crypto.hasher(hash) -> crypto.Hasher` | A hash fed piece by piece, for a file too big for memory: `var h = crypto.hasher(crypto.Sha256)` (or `crypto.Sha384`, `crypto.Sha512`), `h.add(part)` as often as needed, and `h.done()` gives the hash of everything added so far. |
| `crypto.hmac_sha384(key, msg) -> Bytes` | HMAC-SHA-384: 48 bytes (JWT's HS384). |
| `crypto.ed25519_public_key(seed) -> Bytes` | The 32-byte public key of a 32-byte secret seed (make a seed with `crypto.random_bytes(32)`). Another length panics. |
| `crypto.ed25519_sign(seed, msg) -> Bytes` | The 64-byte Ed25519 signature (RFC 8032) of `msg`. The same seed and message always give the same signature. |
| `crypto.ed25519_verify(public_key, msg, signature) -> Bool` | Whether `signature` is `msg` signed by the owner of `public_key`. `false`, never a panic, for a key or signature of the wrong length: they usually come from outside. Also `false` for a key or signature written in a way RFC 8032 forbids, and for the few weak keys (points of small order) for which one signature holds for many messages. |
| `crypto.hmac_sha256(key, msg) -> Bytes` | HMAC-SHA-256: 32 bytes only someone with the key can make (webhook signatures, tokens). |
| `crypto.hmac_md5(key, msg) -> Bytes` | HMAC-MD5, 16 bytes: only for old protocols that ask for it (SMTP's CRAM-MD5 login). Use `hmac_sha256` for anything new. |
| `crypto.pbkdf2_sha256(password, salt, iterations, len) -> Bytes` | A key of `len` bytes (1 to 1024) from a password and salt. For storing passwords use 600,000 iterations or more. `iterations` outside 1 to 4,294,967,295 or `len` outside 1 to 1024 panics. |
| `crypto.random_bytes(n) -> Bytes` | `n` bytes (up to 1 MB) from the operating system's secure generator: keys, tokens, salts, nonces. In a seeded test they come from the seed, so it replays; nowhere else. |
| `crypto.equal(a, b) -> Bool` | Compares in a time that doesn't depend on where they differ: compare secrets with this, not `==`. |
| `crypto.aes256_gcm_seal(key, nonce, plain, aad) -> Bytes` | `plain` encrypted with AES-256-GCM, followed by its 16-byte tag. `key` is 32 bytes, `nonce` 12 (never reuse a nonce with the same key: make each with `crypto.random_bytes(12)`). `aad` is extra data that isn't encrypted but must match when opening (an id, a version; `"".to_bytes()` for none). Another key or nonce length panics. |
| `crypto.aes256_gcm_open(key, nonce, sealed, aad) -> Bytes?` | The plain bytes back, or `none` when anything was changed: the data, the tag, the `aad`, the nonce (also one of another length), or the key. Never a panic for what comes from outside; a key that isn't 32 bytes is the program's mistake, and panics. |
| `crypto.aes128_gcm_seal(key, nonce, plain, aad)`, `crypto.aes128_gcm_open(…)` | The same with a key of 16 bytes, for protocols that ask for AES-128-GCM. |
| `crypto.chacha20_poly1305_seal(key, nonce, plain, aad)`, `crypto.chacha20_poly1305_open(…)` | The same with ChaCha20-Poly1305 (RFC 8439), HTTPS's other way to encrypt: a key of 32 bytes, a nonce of 12. |
| `crypto.xchacha20_poly1305_seal(key, nonce, plain, aad)`, `crypto.xchacha20_poly1305_open(…)` | The same with a nonce of 24 bytes, so long that random ones never meet, however many messages a key seals. The easy choice when nobody else decides the format. |
| `crypto.aes_ctr(key, counter, data) -> Bytes` | AES in counter mode, one of the parts that sealing is made of: for a protocol that puts them together in its own way, such as SSH or QUIC. The key is 16, 24 or 32 bytes, `counter` the first counter block (16 bytes). The same call hides the data and shows it again. **It doesn't notice when somebody changes the data:** for anything of your own, use a `_seal`. |
| `crypto.chacha20(key, nonce, counter, data) -> Bytes` | ChaCha20 alone, in the same way: a key of 32 bytes, a nonce of 12, and the number of the first block of 64 bytes. |
| `crypto.poly1305(key, data) -> Bytes` | Poly1305 alone: a seal of 16 bytes. A key of 32 bytes seals one message only. |
| `crypto.x25519_public_key(private_key) -> Bytes` | X25519 (RFC 7748): the 32-byte public key of a private one (`crypto.random_bytes(32)`). |
| `crypto.x25519_shared(private_key, public_key) -> Bytes!` | The 32-byte secret shared with the owner of `public_key`, who gets the same from their private key and your public one. Make keys from it with `hkdf`. `Invalid` for a public key that isn't 32 bytes, or that gives the same secret to everyone. |
| `crypto.hkdf(hash, secret, salt, info, len) -> Bytes` | HKDF (RFC 5869): `len` bytes of key from a secret that is already hard to guess; `info` says what the key is for, so that one secret gives several. For passwords use `argon2id`. `hkdf_extract(hash, secret, salt)` and `hkdf_expand(hash, key, info, len)` are its two halves. |
| `crypto.md5(data) -> Bytes` | MD5: **broken**, only for old protocols and file formats that require it. |
| `crypto.sha1(data) -> Bytes` | SHA-1 (20 bytes): **broken for signatures**, only for old protocols that require it (MySQL's `mysql_native_password`, WebSocket handshakes, Git object names). |
| `crypto.rsa_encrypt(public_key, data) -> Bytes!` | `data` encrypted with an RSA public key in PEM (`BEGIN PUBLIC KEY` or `BEGIN RSA PUBLIC KEY`), OAEP padding with SHA-1 (OpenSSL's `RSA_PKCS1_OAEP_PADDING`, what MySQL expects). Different bytes each time. `Invalid` for a key that isn't an RSA public key, or data longer than the key's size in bytes minus 42 (214 for a 2048-bit key). |
| `crypto.rsa_sign(private_key, data) -> Bytes!` | The RSA signature of `data`: RSASSA-PKCS1-v1_5 with SHA-256 (JWT's RS256, DKIM's `rsa-sha256`), with an unencrypted RSA private key in PEM (`BEGIN PRIVATE KEY` or `BEGIN RSA PRIVATE KEY`). The same key and data always give the same signature, byte for byte what OpenSSL gives. Invalid when the key isn't one. On an Apple M1 a 2048-bit signature takes about 0.45 ms, the reading of the key included, and checking one 0.02 ms. |
| `crypto.rsa_verify(public_key, data, signature) -> Bool` | Whether `signature` is `rsa_sign`'s signature of `data` by the key matching `public_key` (PEM). `false` for a wrong key, data or signature, or a key that isn't RSA. |
| `crypto.rsa_sign_with(private_key, data, hash) -> Bytes!` | `rsa_sign` with the hash you choose: `crypto.Sha256`, `crypto.Sha384` or `crypto.Sha512` (JWT's RS384 and RS512). `Invalid` too when the key is too short for the hash. |
| `crypto.rsa_verify_with(public_key, data, signature, hash) -> Bool` | `rsa_verify` for a signature made with that hash. |
| `crypto.rsa_pss_sign(private_key, data, hash) -> Bytes!` | The RSA signature with the newer padding, RSASSA-PSS (JWT's PS256, PS384 and PS512, TLS 1.3). Its random salt is as long as the hash, so each call gives different bytes. |
| `crypto.rsa_pss_verify(public_key, data, signature, hash) -> Bool` | Whether `signature` is one `rsa_pss_sign` could have made: a salt of another length is refused, as JWT asks. |
| `crypto.rsa_public_key(private_key) -> Bytes!` | The public half of an RSA private key, as DER SubjectPublicKeyInfo: what a DKIM DNS record holds (`p=` in base64). `Invalid` too when the key's numbers don't belong together, so it's a quick proof (0.04 ms) that a key from outside is sound. |
| `crypto.rsa_public_pem(private_key) -> String!` | The same as PEM: what `rsa_verify`, `rsa_encrypt` and other programs read. |
| `crypto.rsa_generate(bits) -> String` | A new RSA private key (PEM, PKCS#8, not encrypted) of 2048 to 8192 bits, a multiple of 8 (another size panics). It takes about 0.1 s for 2048 bits and 0.5 s for 4096: make a key once and store it. Where you can choose, a P-256 or Ed25519 key is as strong and much quicker. |
| `crypto.hmac_sha1(key, msg) -> Bytes` | HMAC-SHA-1, 20 bytes: for protocols that ask for it, such as TOTP codes (RFC 6238, the six digits of authenticator apps) and older webhook signatures. SHA-1's weakness doesn't break HMAC, but use `hmac_sha256` for anything new. |
| `crypto.pbkdf2_sha512(password, salt, iterations, len) -> Bytes` | `pbkdf2_sha256` with HMAC-SHA-512, for protocols and password stores that ask for it (SCRAM-SHA-512). For storing passwords use 210,000 iterations or more, or better, `password_hash`. `iterations` outside 1 to 4,294,967,295 or `len` outside 1 to 1024 panics. |

### Passwords: Argon2id

To store passwords, use `crypto.password_hash`: Argon2id (RFC 9106), the winner of the Password Hashing Competition and what OWASP recommends first. It is deliberately slow and needs memory (19 MiB by default), so guessing passwords on graphics cards costs an attacker far more than with a plain hash, and a new random salt each time makes the same password give different texts. The result is the standard text form that PHP's `password_verify`, libsodium, Go and Rust read, so a table of hashes moves between them:

```binx
import crypto

fn main() -> ! {
  // When the account is made: store the text, never the password.
  let stored = crypto.password_hash("poutine-2026")
  print(stored.slice(0, 31))                     // $argon2id$v=19$m=19456,t=2,p=1$

  // At sign-in.
  let costs = crypto.Argon2()
  if crypto.password_verify("poutine-2026", stored, costs) {
    print("welcome back")
    if crypto.password_needs_rehash(stored, costs) {
      print("hash it again with the new costs, and store that")
    }
  }
}
```

| Function | Gives |
|---|---|
| `crypto.password_hash(password) -> String!` | Argon2id with OWASP's costs and a new 16-byte salt, as `$argon2id$v=19$m=19456,t=2,p=1$<salt>$<hash>`. |
| `crypto.password_hash_with(password, costs: crypto.Argon2) -> String!` | The same with other costs, or a secret. |
| `crypto.password_verify(password, hash, costs) -> Bool` | Whether `password` is the one `hash` was made from, compared in constant time. The memory, passes and lanes come from `hash` (so hashes made with older costs still work); only `costs.secret` (and `costs.data`) are used. bcrypt hashes (`$2y$`, `$2b$`, `$2a$`: PHP's and Laravel's default) are checked too, with bcrypt's rules (only a password's first 72 bytes count), so the passwords a PHP app stored keep working after the move; `password_needs_rehash` then says to store an Argon2id hash. `false`, never a panic, for anything else: an `argon2i` hash, a damaged text, costs out of range. |
| `crypto.password_needs_rehash(hash, costs) -> Bool` | Whether `hash` was made with other costs than `costs` (or isn't an Argon2id hash: a bcrypt one, say). After raising the costs, check it at each successful sign-in and store a new hash, |
| `crypto.argon2id(password: Bytes, salt: Bytes, costs) -> Bytes!` | Argon2id itself: `costs.len` bytes. For deriving a key from a password; `salt` must be at least 8 bytes (16 random ones from `random_bytes` is right). |
| `crypto.Argon2(memory_kib: 19456, passes: 2, lanes: 1, len: 32, secret, data)` | The costs, OWASP's by default. More memory is the better defence: raise it as far as the server allows (RFC 9106 suggests 64 MiB with 3 passes: `crypto.Argon2(memory_kib: 65536, passes: 3)`). `secret` is an optional key kept outside the database (a "pepper": a stolen table alone is then useless); `data` is optional associated data. |

Costs out of range panic with what is allowed: `lanes` 1 to 16777215, `memory_kib` from 8 per lane to 4194304 (4 GiB), `passes` 1 to 4294967295, `len` 4 to 1024. When the memory can't be had, `argon2id` and `password_hash` are `Unavailable` (`crypto.argon2id: couldn't get 4194304 KiB of memory`), and `password_verify` is `false`. Each hash takes the memory while it runs, so a server checking many sign-ins at once needs that much per sign-in: lower `memory_kib` and raise `passes` if memory is short.

### Signatures with P-256 (ECDSA): JWT's ES256, WebAuthn, Apple and Google

ECDSA on the P-256 curve (also called secp256r1 and prime256v1) with SHA-256 is the signature much of the web asks for: JWT's and JOSE's `ES256`, WebAuthn passkeys, Apple's push notifications and Sign in with Apple, Google Pay, AWS and Azure keys. Choose Ed25519 when both sides are yours; P-256 when the other side wants it. Signatures are deterministic (RFC 6979): the same key and data always give the same signature, so no weak random number can ever leak the key.

```binx
import base64
import crypto

fn main() -> ! {
  let key = crypto.p256_generate()               // keep it secret (PEM)
  let public_key = crypto.p256_public_key(key)   // share this one
  let msg = "order 42: $1 488.00".to_bytes()
  let signature = crypto.p256_sign(key, msg)     // 64 bytes: r and s
  print(crypto.p256_verify(public_key, msg, signature))   // true
  print(base64.url_encode(signature).len())      // 86: as a JWT carries it
  print(crypto.p256_to_jwk(public_key).starts_with("\{\"kty\":\"EC\",\"crv\":\"P-256\""))
}
```

Keys are PEM text: private keys as `-----BEGIN PRIVATE KEY-----` (PKCS#8, what OpenSSL, Go, Java and Node write; OpenSSL's older `-----BEGIN EC PRIVATE KEY-----` is read too), public keys as `-----BEGIN PUBLIC KEY-----`. JSON Web Keys and raw points convert both ways.

| Function | Gives |
|---|---|
| `crypto.p256_generate() -> String` | A new private key, as PEM. |
| `crypto.p256_public_key(private_key) -> String!` | Its public key, as PEM. `Invalid` when it isn't an unencrypted P-256 private key. |
| `crypto.p256_sign(private_key, data) -> Bytes!` | The signature of `data`: `r` and `s`, 32 bytes each (64 in all), the form JWS (`ES256`) and WebAuthn's COSE keys use. `Invalid` when the key isn't a P-256 private key. |
| `crypto.p256_sign_der(private_key, data) -> Bytes!` | The same signature in DER (ASN.1): what X.509, TLS, `openssl dgst -sign`, Java and most libraries use. |
| `crypto.p256_verify(public_key, data, signature) -> Bool` | Whether the 64-byte `signature` signs `data` for `public_key` (PEM). `false`, never a panic, for a wrong key, data or signature, and anything malformed. |
| `crypto.p256_verify_der(public_key, data, signature) -> Bool` | The same for a DER signature (WebAuthn assertions, X.509, OpenSSL). Only strict DER is accepted: the same signature written in BER's longer forms is `false`. |
| `crypto.p256_point(public_key) -> Bytes!` | The public point, uncompressed: `0x04`, then `x` and `y`, 32 bytes each (65 bytes). What WebCrypto's `raw` export and Web Push's keys are. |
| `crypto.p256_from_point(point) -> String!` | A public key (PEM) from its point: 65 bytes uncompressed, or 33 compressed (`0x02` or `0x03`, then `x`). `Invalid` when it isn't a point on the curve. |
| `crypto.p256_to_jwk(key) -> String!` | A key (private or public PEM) as a JSON Web Key (RFC 7517): `{"kty":"EC","crv":"P-256","x":"...","y":"..."}`, with `"d"` too for a private key. For a JWKS endpoint, publish only public ones. |
| `crypto.p256_from_jwk(jwk) -> String!` | A JSON Web Key as PEM: a private key when it has `"d"`, else a public one. `Invalid` when it isn't a P-256 key (`"kty"` `"EC"`, `"crv"` `"P-256"`), `x` and `y` aren't 32 bytes of base64url, the point isn't on the curve, or `"d"` doesn't match it. |

**Speed.** On an Apple M1, `p256_sign` takes about 26 microseconds and `p256_verify` 52, reading the key from PEM included. The first use in a program takes 0.2 ms more, to work out a table.

Checked against all 746 of Project Wycheproof's P-256 vectors, RFC 6979's signature, OpenSSL both ways, and arithmetic proven correct (`tests/p256.rs`, [`runtime/p256`](https://github.com/binx-lang/compiler/tree/main/runtime/p256)).

### Signatures with P-384 (ECDSA): JWT's ES384 and web certificates

P-384 is P-256's bigger sister, with SHA-384. Many web certificate authorities sign with it, and so does Apple for passkeys. For keys of your own, P-256 is strong enough and much faster.

```binx
import crypto

fn main() -> ! {
  let key = crypto.p384_generate()               // keep it secret (PEM)
  let public_key = crypto.p384_public_key(key)   // share this one
  let order = "Montreal, 42 orders".to_bytes()
  let signature = crypto.p384_sign(key, order)   // 96 bytes: r and s
  print(crypto.p384_verify(public_key, order, signature))   // true
}
```

The functions are P-256's, with `p384` in the name: `crypto.p384_generate()`, `crypto.p384_public_key(private_key)`, `crypto.p384_sign(private_key, data)`, `crypto.p384_sign_der(private_key, data)`, `crypto.p384_verify(public_key, data, signature)`, `crypto.p384_verify_der(public_key, data, signature)`, `crypto.p384_point(public_key)`, `crypto.p384_from_point(point)`, `crypto.p384_to_jwk(key)` and `crypto.p384_from_jwk(jwk)`. Only the sizes differ: a signature is 96 bytes, and a point 97 (49 compressed).

**P-521** is the largest of the family, with SHA-512 (JWT's ES512). It has the same functions again: `crypto.p521_generate()`, `crypto.p521_public_key(private_key)`, `crypto.p521_sign(private_key, data)` (132 bytes), `crypto.p521_sign_der(private_key, data)`, `crypto.p521_verify(public_key, data, signature)`, `crypto.p521_verify_der(public_key, data, signature)`, `crypto.p521_point(public_key)`, `crypto.p521_from_point(point)`, `crypto.p521_to_jwk(key)` and `crypto.p521_from_jwk(jwk)`. Use it when someone else's system asks for it.

Some certificates pair a curve with another hash. For those, `crypto.p256_verify_der_with(public_key, data, signature, hash)`, `crypto.p384_verify_der_with(...)` and `crypto.p521_verify_der_with(public_key, data, signature, hash)` take `crypto.Sha256`, `crypto.Sha384` or `crypto.Sha512`.

These and the RSA functions are checked against 4,347 of Project Wycheproof's vectors, RFC 6979's signatures, and OpenSSL both ways (`tests/signatures.rs`).

### Quantum computers

A large enough quantum computer would break RSA and the curves (X25519, P-256, Ed25519). Nobody has one today, but two things can't wait for it: traffic recorded today can be read the day it exists, and a signature that must hold for 20 years has to survive it.

**HTTPS is ready, and there's nothing to do.** `http`, `tls` and every package on them (databases, mail, gRPC...) offer the key exchange **X25519MLKEM768**, the one Chrome, Firefox, Go and Cloudflare use, first. The keys come from both X25519 and ML-KEM together: somebody has to break both. When the other side doesn't have it, the connection uses X25519 as before, without an extra round trip. `c.key_exchange()` says which one a connection used:

```binx
import tls

fn main() -> ! {
  let c = tls.connect("cloudflare.com", 443)
  print(c.key_exchange())     // X25519MLKEM768
  c.close()
}
```

To choose the key exchanges a program offers and accepts, in your order, run it with `BINX_TLS_GROUPS=X25519MLKEM768,X25519` (the names are `X25519MLKEM768`, `X25519`, `P-256` and `P-384`). `BINX_TLS_GROUPS=X25519MLKEM768` alone refuses everything a quantum computer could read, and every site that doesn't have it yet.

**Agreeing on a secret: ML-KEM** (FIPS 203), for a protocol of your own. The receiver gives out a public key; the sender gets a new secret, and a ciphertext that gives it to the receiver:

```binx
import crypto

fn main() -> ! {
  // The receiver: a seed to keep secret, a public key to give out.
  let seed = crypto.random_bytes(64)
  let public_key = crypto.mlkem768_public_key(seed)

  // The sender: a new secret, and what to send.
  let sent = crypto.mlkem768_encapsulate(public_key)

  // The receiver has the same 32 bytes now: a key for aes256_gcm_seal.
  let secret = crypto.mlkem768_decapsulate(seed, sent.ciphertext)
  print(secret == sent.secret)     // true
}
```

ML-KEM is young. Use it together with an exchange that has been attacked for decades, as TLS does, and hash both secrets into one key.

| Function | Gives |
|---|---|
| `crypto.mlkem768_public_key(seed) -> Bytes!` | The public key (1,184 bytes) of a 64-byte secret seed (`crypto.random_bytes(64)`). |
| `crypto.mlkem768_encapsulate(public_key) -> crypto.Encapsulated!` | `secret`, 32 new random bytes to keep, and `ciphertext` (1,088 bytes) to send. `Invalid` when those bytes aren't an ML-KEM-768 public key. |
| `crypto.mlkem768_decapsulate(key, ciphertext) -> Bytes!` | The secret in `ciphertext`; `key` is the seed or the whole private key. A ciphertext somebody changed gives *another secret*, not an error (that's how ML-KEM is defined): what you decrypt with it fails. `Invalid` for a wrong length, or bytes that aren't a private key. |
| `crypto.mlkem768_private_key(seed) -> Bytes!` | The whole private key (2,400 bytes), for a program that opens many secrets with one key: `decapsulate` then skips computing it each time. |

`crypto.mlkem1024_public_key(seed)`, `crypto.mlkem1024_encapsulate(public_key)`, `crypto.mlkem1024_decapsulate(key, ciphertext)` and `crypto.mlkem1024_private_key(seed)` are the same with the stronger ML-KEM-1024 (public key and ciphertext 1,568 bytes, private key 3,168).

**Signing: ML-DSA** (FIPS 204), used like Ed25519:

```binx
import crypto

fn main() -> ! {
  let seed = crypto.random_bytes(32)                   // keep it secret
  let public_key = crypto.mldsa65_public_key(seed)     // share this one
  let contract = "Montreal, 2026 to 2046".to_bytes()
  let signature = crypto.mldsa65_sign(seed, contract)
  print(crypto.mldsa65_verify(public_key, contract, signature))     // true
}
```

For something that must hold for many years, sign with Ed25519 too, and ask for both signatures.

| Function | Gives |
|---|---|
| `crypto.mldsa65_public_key(seed) -> Bytes!` | The public key (1,952 bytes) of a 32-byte secret seed. |
| `crypto.mldsa65_sign(key, msg) -> Bytes!` | The signature (3,309 bytes) of `msg`; `key` is the seed or the whole private key. Part of it is random, so each call gives another one. `Invalid` when the key isn't one. |
| `crypto.mldsa65_verify(public_key, msg, signature) -> Bool` | Whether `signature` is `msg` signed by the owner of `public_key`. `false`, never a panic, for a wrong length. |
| `crypto.mldsa65_sign_with(key, msg, context, random) -> Bytes!` | For one purpose only: a signature made with the context `"invoice"` doesn't pass as one for `"refund"` (at most 255 bytes). `random` is 32 random bytes; 32 zeros give the same signature every time. |
| `crypto.mldsa65_verify_with(public_key, msg, signature, context) -> Bool` | Checks a signature made with a context. |
| `crypto.mldsa65_private_key(seed) -> Bytes!` | The whole private key (4,032 bytes), for a program that signs a lot: `sign` then skips computing it each time. |

A whole private key whose secret numbers are outside what ML-DSA allows is refused. One that was changed in another way still signs, but nobody can verify that signature: keep the seed, and make the key from it.

The same functions with `mldsa44` (smaller: a public key of 1,312 bytes, a signature of 2,420, a private key of 2,560) and `mldsa87` (stronger: 2,592, 4,627 and 4,896): `crypto.mldsa44_public_key(seed)`, `crypto.mldsa44_sign(key, msg)`, `crypto.mldsa44_verify(public_key, msg, signature)`, `crypto.mldsa44_sign_with(key, msg, context, random)`, `crypto.mldsa44_verify_with(public_key, msg, signature, context)`, `crypto.mldsa44_private_key(seed)`, `crypto.mldsa87_public_key(seed)`, `crypto.mldsa87_sign(key, msg)`, `crypto.mldsa87_verify(public_key, msg, signature)`, `crypto.mldsa87_sign_with(key, msg, context, random)`, `crypto.mldsa87_verify_with(public_key, msg, signature, context)` and `crypto.mldsa87_private_key(seed)`.

**What needs no change:** SHA-256, HMAC, AES-256 and Argon2id. Quantum computers barely weaken those.

**Speed.** One core of an Apple M1, in microseconds:

| | BinX | Rust (aws-lc-rs) | Go 1.25 | OpenSSL 4.1 |
|---|---|---|---|---|
| ML-KEM-768: a public key from its seed | 7.8 | 10.4 | 31.6 | 35 |
| ML-KEM-768: encapsulate | 7.6 | 11.3 | 36.9 | 24 |
| ML-KEM-768: decapsulate, with the whole private key | 10.2 | 10.9 | 49.4 | 37 |
| ML-DSA-65: sign, with the whole private key | 72 | 79 | | 520 |
| ML-DSA-65: verify | 25 | 30 | | 100 |

A new HTTPS connection with X25519MLKEM768 takes about 0.1 ms more than with X25519, both sides together.

The code is [mlkem-native](https://github.com/pq-code-package/mlkem-native) and [mldsa-native](https://github.com/pq-code-package/mldsa-native), proven free of memory errors, and checked here against 2,203 of Project Wycheproof's vectors, OpenSSL and Go (`tests/quantum.rs`).

### Encrypting

Encrypting data to keep, and reading it back:

```binx
import crypto

fn main() {
  let key = crypto.random_bytes(32)        // from a secret store in real code
  let nonce = crypto.random_bytes(12)      // new for every message; store it with it
  let card = "4111 1111 1111 1111".to_bytes()
  let sealed = crypto.aes256_gcm_seal(key, nonce, card, "customer 42".to_bytes())
  match crypto.aes256_gcm_open(key, nonce, sealed, "customer 42".to_bytes()) {
    some(plain) -> print(plain.to_string() ?? "")
    none -> print("changed, or the wrong key")
  }
}
```

A secret that two sides agree on over a line anyone can read, and a message sealed with it:

```binx
import crypto

fn main() -> ! {
  let nothing = "".to_bytes()
  let mine = crypto.random_bytes(32)
  let theirs = crypto.random_bytes(32)     // on the other computer: only its public key travels

  let secret = crypto.x25519_shared(mine, crypto.x25519_public_key(theirs))
  let key = crypto.hkdf(crypto.Sha256, secret, nothing, "chat".to_bytes(), 32)

  let nonce = crypto.random_bytes(24)
  let sealed = crypto.xchacha20_poly1305_seal(key, nonce, "see you at 6 on Saint-Denis".to_bytes(), nothing)
  print(sealed.len())   // 43: the text's 27 and a tag of 16
}
```

It doesn't say who is on the other side: sign the public keys for that (`crypto.ed25519_sign`), as HTTPS does.

Nearly all of it is [mbedTLS](https://www.trustedfirmware.org/projects/mbed-tls/), as for TLS, except Ed25519 and Argon2id, which are [Monocypher](https://monocypher.org) (small, audited, used by many embedded systems), and [ML-KEM and ML-DSA](#quantum-computers). AES-GCM and ChaCha20-Poly1305 use the processor's instructions through [BoringSSL](https://boringssl.googlesource.com/boringssl)'s assembler ([which, and how it is checked](https://github.com/binx-lang/compiler/blob/main/runtime/aead/README.md)), and X25519 is [s2n-bignum](https://github.com/awslabs/s2n-bignum)'s, whose arithmetic is proven correct by a computer. BinX has a few parts of its own, for speed or for old data: the numbers of RSA ([how, and how it is checked](https://github.com/binx-lang/compiler/blob/main/runtime/rsa/README.md)), signing and checking with P-256 (it follows BoringSSL's method, with arithmetic from fiat-crypto and secp256k1, and is compared with fiat-crypto's proven code in the tests), the inner steps of SHA-1, and of SHA-256 on Intel and AMD (the processors' own SHA instructions; SHA-256 on ARM uses them through mbedTLS), and checking old bcrypt password hashes. Programs that don't use cryptography don't include it. Every function is checked against its published test vectors (`examples/crypto.bx`, NIST, RFC 2202, RFC 4231, RFC 8032, RFC 9106), Ed25519 and P-256 against OpenSSL both ways, and password hashes against PHP's both ways. Signing a message, and checking it elsewhere:

```binx
import crypto

fn main() {
  let seed = crypto.random_bytes(32)          // keep it secret
  let public_key = crypto.ed25519_public_key(seed)
  let msg = "order 42: $1 488.00".to_bytes()
  let signature = crypto.ed25519_sign(seed, msg)
  print(crypto.ed25519_verify(public_key, msg, signature))   // true
}
```

More is planned (BLAKE3): see the [roadmap](roadmap.md).

## `base64`

| Function | Gives |
|---|---|
| `base64.encode(data: Bytes) -> String` | Base64 text with `=` padding (RFC 4648): `"TW9udHLDqWFs"` for `"Montréal"`. |
| `base64.decode(text) -> Bytes?` | The bytes, or `none` if `text` isn't base64. Line ends inside are fine, as in emails and key files. |
| `base64.url_encode(data: Bytes) -> String` | base64url (RFC 4648 §5): `-` and `_` instead of `+` and `/`, and no padding. What JWT, JWK, WebAuthn and URLs use. |
| `base64.url_decode(text) -> Bytes?` | The bytes of base64url text, padded or not; `none` if it isn't base64url (`+` and `/` belong to standard base64: use `decode`). Strict, with no spaces, line ends or leftover bits: each value has one text, so nobody can write a token in a second way. |

## `gzip`

Compresses and decompresses data in memory, as standard gzip (RFC 1952): `gunzip`, browsers, Go, Rust and every HTTP server read it. For HTTP's `Content-Encoding: gzip`, smaller requests to a collector, or data kept on disk.

```
import gzip

let small = gzip.compress(page.to_bytes())
let back = gzip.decompress(small)?          // the same bytes again
```

| Function | Gives |
|---|---|
| `gzip.compress(data) -> Bytes` | The data compressed at the default level, 6 (zlib's and gzip's default; as small as theirs, or smaller) |
| `gzip.compress_level(data, level) -> Bytes` | At a level from 0 (stored as it is, fastest) to 9 (smallest, slowest); outside 0 to 9, the nearest |
| `gzip.decompress(data) -> Bytes!` | The original data, every member of it if there are several. Fails with `Invalid` if it isn't gzip, is cut short, or its checksum doesn't match. |
| `gzip.decompress_up_to(data, max) -> Bytes!` | The same, for data from someone else: 1 MB of gzip can hold 1 GB. It stops at `max` bytes and fails with `Invalid` and `e.fields["too_large"]`, so the rest never takes memory. The [HTTP client](http-client.md) uses it for gzipped answers |
| `gzip.writer(to) -> gzip.Writer` | Compresses what isn't there all at once: see below |
| `gzip.deflate(data, level) -> Bytes` | Raw deflate, without gzip's header and checksum: what's inside ZIP files, PDFs and many protocols |
| `gzip.deflate_part(data, from, to, level, last) -> Bytes` | One part of a longer deflate: the bytes from `from` to `to`, with copies from up to 32 KB before `from`. The parts one after the other are one deflate, the last made with `last`. Several processes can each make one |
| `gzip.inflate(data, max) -> Bytes!` | The original data from raw deflate, up to `max` bytes; fails like `decompress_up_to` |
| `gzip.crc32(data, before) -> Int` | The checksum of gzip, ZIP and PNG. `before` is 0, or the result so far for data in pieces: `gzip.crc32(second, gzip.crc32(first, 0))`. It finds accidents, not attacks: for those, `crypto.sha256` |
| `gzip.crc32c(data, before) -> Int` | CRC-32C, used the same way: the checksum of Kafka's messages, Amazon S3, Snappy's files, iSCSI and ext4. It uses the processor's own instructions |

**As it's made.** A big export doesn't have to be in memory: `gzip.writer` collects a little, compresses it, and gives it to the function you name.

```
let file = fs.create("orders.csv.gz")
var out = gzip.writer(file.write_block)
out.write_text("id\n")
for o in orders {
  out.write_text("{o.id}\n")
}
out.finish()
file.close()
```

| On a `gzip.Writer` (a `var`) | |
|---|---|
| `out.write(data) -> !`, `out.write_text(text) -> !` | More data. It fails when your function fails (a full disk), and after `finish` |
| `out.flush() -> !` | What was written so far goes to your function now, and can be unpacked already: for an answer read while it's made. (A file keeps what it gets for a while too: `file.flush()` after it) |
| `out.finish() -> !` | The end, with the checksum: without it the file is cut short. A second one does nothing |
| `out.level = 9` | 0 to 9, as above (6) |
| `out.part = 65_536` | How many bytes are collected before a piece goes out (262,144) |

It's one ordinary gzip, about 1% larger than with everything at once, and as quick.

The same data always gives the same bytes (the header holds no time or file name), so compressed files can be compared and cached. Files ending in `.gz` don't need this module: `fs.read` and `fs.open` decompress them as they read. It is all in BinX's runtime: nothing to install.

**Speed.** Compressing text, programs and pictures is as fast as Go's `compress/gzip` or faster, at levels 1, 6 and 9; data that hardly compresses (noise, or what is compressed already) takes up to half as long again. Photos gain most: a copy from earlier in the data is only made when it costs less than the bytes it replaces, so a 2000 x 1500 photo filtered for PNG comes out 12% smaller than Go's at level 6. For noise like a photo's, level 1 is as small as level 9; for text, 6 is a good middle.

## `json`

```
import json

type User {
  name: String
  age: Int
  email: String?
}

let text = json.encode(User("Ana", 31, none))
// {"name":"Ana","age":31,"email":null}

let user: User? = json.decode('{"name": "Ana", "age": 31}')
```

| Function | Meaning |
|---|---|
| `json.encode(value) -> String` | Converts any encodable value to JSON text; [`#[Sensitive]`](language.md#hiding-secrets-sensitive) fields are written `"[hidden]"` |
| `json.encode_with_secrets(value) -> String` | The same, with `#[Sensitive]` fields as they are: only where a secret must be sent |
| `json.decode(text)` | Reads JSON into the type its result is stored as: a `T` or `T!` (an error says what's wrong), or a `T?` (`none`) |
| `json.decode_strict(text)` | The same, and a name the type doesn't have [is a mistake too](#names-the-type-doesnt-have) |

**Encodable values:**

| BinX | JSON |
|---|---|
| `Int` | number |
| `Float` | number (NaN and the infinities become `null`) |
| `Decimal` | number, exact, with its decimals (`2.50`) |
| `Bool` | `true`/`false` |
| `String` | string, properly escaped |
| `List[T]` | array |
| `Map[String, T]`, `Map[Int, T]` | object |
| `time.Time` | ISO 8601 text (`"2026-12-17T00:00:00Z"`) |
| An `enum` whose cases have no fields | [its text](language.md#an-enum-as-text) (`"in_transit"`) |
| `T?` | the value, or `null` for `none` |
| Your own `type` | object with the fields in declaration order |

`Bytes`, and an enum with a case that has fields, can't be converted: the compiler says so.

The compiler generates the encoder and decoder for each type while it compiles your program. Nothing is looked up at run time, which makes it fast and keeps it type-safe.

**`json.decode` needs to know the type.** Store its result in a variable with a declared type, or return it from a function whose return type says it (`fn read_user(body: String) -> User!`). The type also says what happens when the text doesn't fit:

```
// In a function that can fail: the error goes up, and says what's wrong.
let user: User = json.decode(body)

// none, with no reason.
let maybe: User? = json.decode(body)
```

The error is an `Invalid` that names every wrong field at once, also inside lists and other types, and `e.fields` has them one by one:

```
type Server {
  port: Int
  hosts: List[String]
}

fn read(text: String) -> Server! {
  json.decode(text)
}

match read('{"port": "eighty", "hosts": ["a", 5]}') {
  ok(s) -> print("{s.port}")
  err(e) -> print(e.message)   // port must be a whole number, hosts.1 must be text
}
```

A text that isn't JSON says where it goes wrong: `the text isn't valid JSON: line 2, column 11`. With a default, `let s: Server = json.decode(text) ?? Server(80, [])` works in any function. Asking for the reasons costs nothing when the text is right: they are looked for only after it failed.

It doesn't fit when:

- the text isn't valid JSON;
- a required field is missing, or a value has the wrong type;
- a number for an `Int` field has a fraction or doesn't fit;
- there is text after the JSON value;
- nesting goes deeper than 200 levels.

Keys the type doesn't have are ignored. A missing field that has a [default value](language.md#default-values) gets it, and a missing optional one becomes `none`:

```
type Filters {
  city: String = "Montreal"
  page: Int = 1
}

let f: Filters? = json.decode('{"page": 3}')     // Filters("Montreal", 3)
```

### Names the type doesn't have

`json.decode` leaves them out: a service can add fields to its answers, and your program goes on. In a file that people write by hand, a misspelled name is a trap: `"prot": 8080` would change nothing, and say nothing. `json.decode_strict` refuses it, and knows what was meant:

```
type Config {
  port: Int = 80
}

fn read(text: String) -> Config! {
  json.decode_strict(text)
}

match read('{"prot": 8080}') {
  ok(c) -> print("{c.port}")
  err(e) -> print(e.message)   // prot isn't expected (did you mean port?)
}
```

It's as quick as `json.decode`.

A full JSON API is in `examples/servers/users_api.bx`.

## `math`

Mathematical functions on `Float`. Rounding, `abs`, `sqrt`, `min` and `max` are methods of `Float` itself (see [Numbers](language.md#numbers)).

```
import math

let rad = math.pi() / 180.0
let dist = 2.0 * 6371.0 * math.asin(math.sin(dlat * rad / 2).sqrt())
```

| Function | Result |
|---|---|
| `math.pi()`, `math.tau()`, `math.e()` | π, 2π and e |
| `math.sin(x)`, `math.cos(x)`, `math.tan(x)` | Trigonometry, `x` in radians |
| `math.asin(x)`, `math.acos(x)`, `math.atan(x)` | The inverse functions, in radians; `NaN` outside their domain |
| `math.atan2(y, x)` | The angle of the point (x, y), from -π to π |
| `math.exp(x)` | e raised to `x` |
| `math.ln(x)`, `math.log10(x)`, `math.log2(x)` | Logarithms; `NaN` for negative numbers, `-inf` for 0 |
| `math.pow(x, y)` | `x` raised to `y` |
| `math.has_multiply_add()` | `Bool`: does this processor do [`x.multiply_add(y, z)`](language.md#multiplying-and-adding-in-one-step) in one instruction? |
| `math.float_bits(x)` | The 64 bits of `x`, as IEEE 754 lays them out (sign, exponent, fraction), as an `Int`: what binary formats and protocols store. Exact for every Float, NaN and infinities included |
| `math.float_from_bits(bits)` | The Float with those 64 bits: `math.float_from_bits(math.float_bits(x))` is `x`. A "signalling" NaN becomes the ordinary one |
| `math.float32_bits(x)` | The 32 bits of `x` as a single-precision float, rounded to the nearest one (0 to 4294967295) |
| `math.float32_from_bits(bits)` | The single-precision float with the low 32 of `bits`, as a Float |

The results come from the system's math library, which is correct to within one unit in the last digit. A different machine (or the playground in your browser) can occasionally differ in that last digit. Print with `x.fixed(n)` when output must match exactly across machines. In compute-only functions (the LLVM back end), the calls go straight to the C library, so `math.sin` in a loop runs at C speed.

### The bits of an Int

For checksums, hashes, compression, and numbers longer than 64 bits. In compute-only functions each is one or two instructions of the processor.

| Function | Result |
|---|---|
| `math.multiply_high(a, b)` | The high half of a product: the 64 bits above those that `a *% b` keeps, so the two together are the whole product. Its sign is the product's |
| `math.multiply_high_unsigned(a, b)` | The same with `a` and `b` read as numbers from 0 to 2^64 - 1, where `-1` is the largest |
| `math.leading_zeros(n)` | How many 0 bits come before the highest 1: 63 for 1, 0 for a number below zero, 64 for 0 |
| `math.trailing_zeros(n)` | How many come after the lowest 1, which is how often `n` divides by 2; 64 for 0 |
| `math.count_ones(n)` | How many of the 64 bits are 1 |
| `math.rotate_left(n, by)` | The bits moved `by` places to the left, those that fall off coming back on the right. `by` counts modulo 64: `-1` is one place to the right |
| `math.rotate_left32(n, by)` | The same with the low 32 bits of `n`, giving a number from 0 to 4294967295 |

### Random numbers

| Function | Result |
|---|---|
| `math.random()` | A `Float` from 0.0 up to (not including) 1.0 |
| `math.random_int(lo, hi)` | An `Int` from `lo` to `hi`, **both included**, every value as likely: `math.random_int(1, 6)` rolls a die. Stops the program if `lo` is greater than `hi` |

```
import math

if math.random() < 0.1 {
  print("one time in ten")
}
let seat = math.random_int(1, 180)
```

- **Different in every run**, from the operating system's random bytes at start.
- **The same under a seed.** With `binx test --seed 3` (or `BINX_SEED=3 ./app`), the same seed gives the same numbers in the same order, so a test that uses them replays exactly, like the order of processes and the simulated network ([Testing](testing.md)).
- **Fast**: a few nanoseconds, no lock (each worker thread has its own generator, splitmix64).
- **Not for secrets.** Its numbers can be predicted from earlier ones. For keys, tokens, session ids and passwords use `crypto.random_bytes(n)`, which always comes from the operating system's secure generator, seed or no seed.

The numbers are quick and well spread, for games, samples and tests; for secrets, use `crypto`.

## `net`: TCP and UDP

```
import net

fn handle(conn: net.Conn) {
  match conn.read() {
    some(data) -> conn.write("you said: {data}")
    none -> print("client left")
  }
}

fn main() -> ! {
  net.serve(9000, handle)
}
```

`handle` runs in a process of its own for each client, and the connection closes when it ends. The server has limits by itself, so that no stranger can take every place and keep the others out: a client is let go after a minute of silence, or when it takes less than 500 bytes a second of what it's sent, there are at most 10,000 connections at once, and 100 from one address. [Keeping a server open for everybody](server-limits.md) says why, and how to raise each one.

| Function | Meaning |
|---|---|
| `net.serve(port, answer: fn(net.Conn)) -> !` | A server on every address of this computer, for as long as the program runs: `answer` runs for each client. With the limits of `net.Limits()`. Fails as `listen_at` does. |
| `net.serve_with(port, answer, limits: net.Limits) -> !` | `serve` with [limits of your own](server-limits.md#the-limits-and-how-to-change-them): `net.Limits(silence: 300, connections: 50_000, per_visitor: 20)`. Each number has its default, and 0 is no limit. |
| `listener.serve(answer, limits) -> !` | The same on a listener you opened: one address, a Unix socket, a free port. It goes on until the listener closes. |
| `conn.allow_silence(seconds: Int) -> Bool` | Inside a `serve`: how long this client may be silent from now on, 0 for ever. For one that has shown who it is. `false` for a connection that isn't inside one, and for a number below 0, which changes nothing. |
| `net.listen(port) -> net.Listener?` | Listens on `port`, all interfaces. `none` if the port is taken or not allowed. Port 0 takes any free one, and the listener's `port` says which: handy in tests. |
| `net.listen_at(port) -> net.Listener!` | `listen`, saying why when it can't: `Unavailable` when another program uses the port, `Forbidden` when this one may not, `Invalid` when it isn't a port. |
| `net.listen_on(address, port) -> net.Listener!` | `listen_at`, on one of this computer's addresses only: `"127.0.0.1"`, `"::1"` or `"localhost"` is for programs on this computer, `""` is every address. `Invalid` when it isn't an IP address, `Unavailable` when it isn't this computer's. |
| `net.connect(host, port) -> net.Conn!` | Connects to a server: a name (`example.com`) or an IP address. A name with several addresses (`localhost` is often `::1`, then `127.0.0.1`) has each tried in turn until one answers. The error says why it couldn't (`connection refused (nothing is listening on that port)`, `no such host`). In [strict network mode](sandbox.md#strict-network-mode), a server that isn't listed is `Forbidden`. |
| `net.connect_within(host, port, ms: Int) -> net.Conn!` | As `connect`, but gives up after `ms` milliseconds with an `Unavailable` failure: a server that never answers would otherwise keep the process waiting for minutes, as the operating system decides. Looking up the name isn't limited (it waits on the thread, as in `connect`). |
| `net.connect_public(host, port, ms: Int) -> net.Conn!` | `connect_within` for an address that came from a stranger: `Forbidden` when it leads to this computer, a private network or a cloud's own services (`169.254.169.254`), whatever its name says. The addresses that are checked are the ones it connects to. For HTTP: [`public_only`](http-client.md#an-address-from-a-stranger). |
| `net.is_public(address) -> Bool` | Whether an IP address is one of the internet: `false` for `10.0.0.5`, `127.0.0.1`, `fc00::1`, reserved ones, and text that isn't an IP address. The package [ip](https://github.com/binx-packages/ip) says more about an address. |
| `listener.accept() -> net.Conn?` | Waits for the next client. `none` once the listener is closed, and only then: a program with no room for one more connection (too many open files) waits until somebody leaves, so a stranger who opens many can't end your server. A loop of your own around it has none of the limits of `serve`: give each wait a time with `read_within`. |
| `conn.read() -> String?` | Up to 64 KB of what the client sent. `none` once the client closed the connection, or on error. |
| `conn.read_within(ms: Int) -> String?` | As `read`, but waits at most `ms` milliseconds: `none` if nothing arrived in time (the connection stays open; read again, or close it). |
| `conn.write(data) -> Bool` | Sends all of `data`. `false` if the connection is broken. |
| `conn.read_bytes() -> Bytes?`, `conn.write_bytes(data) -> Bool` | The same for binary protocols (database drivers, file formats): any byte values. |
| `conn.read_bytes_within(ms: Int) -> Bytes?!` | As `read_bytes`, but waits at most `ms` milliseconds. It tells the three outcomes apart: the data, `none` when the other side closed the connection, or an `Unavailable` failure when nothing arrived in time (the connection stays open: read again, or close it). Database drivers use it for their time limits. |
| `conn.write_bytes_within(data, ms: Int) -> Bool!` | As `write_bytes`, but gives up after `ms` milliseconds with an `Unavailable` failure: `write_bytes` waits for as long as the other side doesn't read. Part of the data may have been sent, so close the connection then. |
| `conn.read_bytes_up_to(max: Int) -> Bytes?` | As `read_bytes`, but never more than `max` bytes: for a server that must stop at an exact point, like where TLS starts after a plain request (MySQL's SSLRequest, SMTP's STARTTLS), then hands the connection to `tls.wrap`. Stops the program if `max` is under 1. |
| `conn.keep() -> Bool` | This process keeps the connection from now on. A connection belongs to the process that read or wrote it last (before that, to the one that got it last, with `spawn` or from a channel), and closes when that one crashes or is stopped; a pool that lends connections calls `keep` on each one that comes back, so stopping whoever used it doesn't close it. `false` if it's closed already: don't lend it again. The same on a `tls` connection |
| `conn.address() -> String` | The IP address at the other end, `""` when the connection is gone, and on a [Unix socket](#unix-sockets-programs-of-one-computer). The same on a `tls` connection |
| `conn.user() -> Int?` | On a [Unix socket](#unix-sockets-programs-of-one-computer), the number of the user whose program is at the other end. `none` on any other connection |
| `conn.close()` | Closes the connection |
| `listener.close_listener()` | Stops listening |

Every operation that can fail returns an optional, a result or a `Bool`, so a failure can't go unnoticed. Calls that would block park only the calling process; its thread meanwhile runs other processes.

Looking up a host name waits on the thread, not just the process (a few milliseconds usually; at most the timeouts in `/etc/resolv.conf`). On Linux, BinX has its own resolver, so a statically linked program finds hosts anywhere, Alpine and `scratch` containers included: it reads `/etc/hosts`, then asks the nameservers in `/etc/resolv.conf`, with its `search` domains and `ndots` (Kubernetes service names work). An answer too long for one packet (a name with dozens of addresses) is asked for again over TCP. On macOS it uses the system's.

### Unix sockets: programs of one computer

Two programs on the same computer don't need the network to talk. A Unix socket connects them through a file: it has a path, like `/run/shop.sock`, instead of an address and a port. Nobody outside the computer can connect, no port is taken, and the file's permissions say who inside it may. Docker, PostgreSQL and nginx all speak over them.

```
import net

fn answer(conn: net.Conn) {
  match conn.read() {
    some(question) -> conn.write("the kitchen heard: {question}")
    none -> print("nothing was asked")
  }
  conn.close()
}

fn kitchen(server: net.Listener) {
  while true {
    match server.accept() {
      some(conn) -> spawn answer(conn)
      none -> return
    }
  }
}

fn main() -> ! {
  let server = net.listen_unix("kitchen.sock", net.OnlyMe)?
  spawn kitchen(server)

  let conn = net.connect_unix("kitchen.sock", 1_000)?
  conn.write("two lattes")
  print(conn.read() ?? "no answer")
  server.close_listener()
}
```

What they give is the same `Listener` and `Conn` as above, so everything a connection does works here too.

| Function | Meaning |
|---|---|
| `net.listen_unix(path, who: net.Allowed) -> net.Listener!` | Listens at `path`. `Unavailable` when another program listens there, `Forbidden` when this one may not make the file, `Invalid` when a socket can't have that path (macOS takes at most 103 bytes, Linux 107) |
| `net.connect_unix(path, ms: Int) -> net.Conn!` | Connects to the program that listens at `path`. `Unavailable` when none does, or when it's too busy to take the connection within `ms` milliseconds; `Forbidden` when this program may not |

`net.Allowed` says who may connect:

| `who` | Programs that may connect |
|---|---|
| `net.OnlyMe` | Those of the user who runs this one |
| `net.MyGroup` | Those, and the ones of the file's group: for nginx in front of your program |
| `net.Everybody` | Every program of the computer |

- **The file takes care of itself.** It goes when the listener closes, or the process that listens crashes. One left by a program that was stopped at once is taken over by the next. A file that isn't a socket is never touched.
- **To know who's there,** `conn.user()` gives the number of the other program's user, as the system says it: the program can't lie about it.
- **For the web:** [`http.serve_unix`](#serving) answers requests on one, and [`http.over_unix`](http-client.md#a-program-on-this-computer) sends them.
- **The program behind a socket can often do what yours may not.** Whoever talks to Docker's can start anything on the computer. So [strict network mode](sandbox.md#strict-network-mode) wants each one listed by its path, and the [sandbox](sandbox.md) allows none.
- **In a [simulated network](network-faults.md)** they aren't there: `Unavailable`.

### Messages without a connection (UDP)

TCP is a phone call: both sides are there, and everything arrives in order. UDP is a postcard. Each message arrives whole or not at all, now and then twice, or after one sent later, and nobody tells you which. In exchange there's no connection to open and keep, so one server can talk with a million visitors. Name servers, metrics (StatsD), games and QUIC use it.

A server takes messages from anybody, and answers whoever sent one:

```binx
import net

fn main() -> ! {
  let socket = net.udp(5300)?

  while true {
    match socket.receive() {
      some(packet) -> socket.send(packet.from, packet.data)?
      none -> return
    }
  }
}
```

A client talks with one server. A question or its answer can get lost, so it asks again:

```binx
import net

fn ask(server: net.UdpConn, question: Bytes) -> Bytes! {
  for _ in 0..3 {
    server.send(question)?
    match server.receive_within(1_000) {
      ok(answer) -> return answer
      err(_) -> continue
    }
  }
  Unavailable("no answer after three questions")
}

fn main() -> ! {
  let server = net.udp_connect("127.0.0.1", 5300)?
  print(ask(server, "hello".to_bytes())?.to_string_lossy())
}
```

| Function | Meaning |
|---|---|
| `net.udp(port) -> net.Udp!` | A socket for messages from anybody, on every address of this computer. Port 0 takes any free one, and the socket's `port` says which. Fails as `listen_at` does |
| `net.udp_on(address, port) -> net.Udp!` | `udp`, on one of this computer's addresses only: `"127.0.0.1"` is for programs on this computer |
| `net.udp_group(group, port) -> net.Udp!` | Gets what is sent to a group of computers (multicast): `"224.0.0.251"` on port 5353 is where printers and televisions say their names. Other programs of this computer may be in the same group |
| `socket.receive() -> net.Packet?` | Waits for the next message: `packet.data`, and `packet.from`, who sent it. `none` once the socket is closed |
| `socket.receive_within(ms: Int) -> net.Packet?!` | `receive`, waiting at most `ms` milliseconds: `Unavailable` when nothing came in time |
| `socket.send(to: net.Peer, data: Bytes) -> !` | Sends one message, at most 65,507 bytes (`Invalid` when it's larger). That it worked says it left, not that it arrived |
| `net.peer(host, port) -> net.Peer!` | Where to send, by name or IP address. Look a name up once and keep the answer |
| `peer.address()`, `peer.port()`, `peer.text()` | `"203.0.113.7"`, `53` and `"203.0.113.7:53"`. The text is good as a map's key |
| `socket.room(bytes) -> Int` | Asks the system for room for messages that wait to be received (it drops what doesn't fit), and says how much it gave. 1 to 8 MB for a busy server |
| `socket.allow_broadcast() -> !` | Lets it send to every computer of the network at once (`255.255.255.255`) |
| `net.udp_connect(host, port) -> net.UdpConn!` | A socket for one server: the system drops what anybody else sends. Nothing is sent yet, so it works also when nobody is there |
| `server.send(data) -> !`, `server.receive() -> Bytes!`, `server.receive_within(ms: Int) -> Bytes!` | `Unavailable` when nothing came in time, or when the other computer said that nothing listens there |
| `server.address()`, `server.port()` | The server's address, and the port on this side |
| `socket.close()`, `server.close()` | Whoever waits in `receive` gets `none`, or a failure |

- **Addresses that begin with `fe80::`** belong to one network card, and say which: `fe80::1%en0`. `net` takes them everywhere, for TCP too, and gives them back whole.
- **Keep messages under about 1,200 bytes.** Larger ones are cut into pieces on the way, and losing one piece loses the message.
- **One process receives.** When an answer takes long to make, `spawn` it: `spawn answer(socket, packet)`. Several processes may receive from one socket, each message going to one of them, but then they wait in line for the system.
- **Anybody can write any sender on a message.** An answer much larger than its question helps somebody flood that address. Give strangers short answers, or ask them to repeat a number you sent first.
- **In seeded tests** the network is simulated, as for TCP, and `--faults` also [loses, repeats and reorders](network-faults.md#the-faults) messages.

## `io`: the keyboard, the screen and pipes

```
import io

fn main() -> ! {
  let name = io.ask("Your name? ")
  let secret = io.ask_secret("Password? ")      // what is typed isn't shown
  print("Hello {name}, {secret.len()} letters")
}
```

A program's input is the keyboard when somebody starts it in a terminal, and a file or another program's output with `app < orders.csv` or `cat orders.csv | app`. The same functions read them all:

```
import io

fn main() -> ! {
  var lines = 0
  while true {
    match io.read_line()? {
      some(_) -> lines++
      none -> break                     // the end of the input
    }
  }
  print("{lines} lines")
}
```

**Other processes run while one waits for the keyboard**, and several may read the same input: each line goes whole to one of them.

| Function | Meaning |
|---|---|
| `io.ask(question) -> String!` | Shows the question and gives the line typed, without the spaces around it. `Unavailable` when the input has ended and nobody can answer |
| `io.ask_secret(question) -> String!` | The same, and what is typed isn't shown |
| `io.read_line() -> String?!` | The next line, without its line ending; `none` at the end. `Invalid` if the line isn't text (UTF-8); the next call gives the line after it |
| `io.read_all() -> String!` | Everything until the end. `Invalid` if it isn't text (UTF-8) |
| `io.read_bytes(max) -> Bytes?!` | The next bytes, as many as there are, up to `max`; `none` at the end. For data that isn't text, or too big to keep whole |
| `io.write(text)` | Shows text without a new line, at once: `io.write("Saving...")`. `print` is for whole lines |
| `io.write_bytes(data)` | The same for Bytes, as they are: `app > photo.jpg` |
| `io.print_error(text)` | A line to the error output, which stays on the screen with `app > file` |
| `io.write_error(text)` | The same without a new line |
| `io.input_is_terminal()`, `io.output_is_terminal()`, `io.errors_are_terminal()` | `Bool`: is that end a terminal? Ask before showing colors, or before a question in a program that also runs in scripts |
| `io.terminal_size() -> io.Size?` | `columns` and `rows` of the window now, or `none` without a terminal |

### One key at a time

`io.read_key()` gives the next key without waiting for Enter, by its name:

```
import io

fn main() -> ! {
  var row = 0
  let _ = io.keys_on()
  while true {
    match io.read_key()? ?? "q" {
      "up" -> row -= 1
      "down" -> row += 1
      "q" -> break
      _ -> {}
    }
    io.write("\rrow {row} ")
  }
  io.keys_off()
}
```

A letter is itself (`"a"`, `"É"`, `" "`). The others are `"enter"`, `"escape"`, `"tab"`, `"backspace"`, `"delete"`, `"insert"`, `"up"`, `"down"`, `"left"`, `"right"`, `"home"`, `"end"`, `"page up"`, `"page down"` and `"f1"` to `"f12"`, with what was held in front: `"ctrl+a"`, `"alt+x"`, `"shift+tab"`, `"ctrl+shift+left"`. A key without a name comes as the terminal sent it.

| Function | Meaning |
|---|---|
| `io.read_key() -> String?!` | The next key; `none` at the end of the input. Alone, for "press any key", it needs nothing else |
| `io.keys_on() -> Bool` | From here on keys come at once and aren't shown, also between two calls. Ctrl+C still ends the program. `false` when the input isn't a terminal |
| `io.keys_on_with_ctrl_c() -> Bool` | The same, and Ctrl+C is a key too (`"ctrl+c"`): give people another way out |
| `io.keys_off()` | Lines again, shown as they are typed |

**The terminal is always put back as it was**: at the end, with `os.exit`, after a panic, and when Ctrl+C or `kill` ends the program. Only `kill -9` leaves it, and there `stty sane` helps.

### Testing a program that asks

`io.pretend(input)` gives the test's process, and those it starts, something to read instead of the real input. `read_key` takes one line for each key.

```
import io

fn greet() -> String! {
  "Hello {io.ask("Name? ")}"
}

fn test_greet() -> ! {
  io.pretend("Ana\n")
  assert_eq(greet()?, "Hello Ana")
}
```

The playground has no keyboard, so there these functions stop the program with a message; `io.pretend` works in tests only of compiled programs.

## `os`: the running program

```
import os

fn main() {
  let args = os.args()                    // `./report input.csv --verbose` gives ["input.csv", "--verbose"]
  if args.len() == 0 {
    print("usage: report <file>")
    os.exit(2)
  }
}
```

| Function | Meaning |
|---|---|
| `os.args() -> List[String]` | The arguments the program was started with, without its own name. Bytes that aren't UTF-8 become `�`, as in `env.get` and `fs.list` |
| `os.cores() -> Int` | How many processes can run at the same time: one per CPU core, or fewer with `process.share_cores`, `binx.json`'s `"processes": {"cores": 4}` or the `BINX_WORKERS` environment variable. Split a big job into this many parts. |
| `os.exit(code)` | Stops the whole program now with exit status `code`: 0 is success, 1 to 255 a failure. The system keeps only those, so of a larger number the last 8 bits remain (300 is 44), but a failure never becomes a 0. Output already printed is kept. |
| `os.listen_signals(which) -> Channel[String]` | The same for some of them, added together: 1 for `HUP`, 2 for `INT`, 4 for `TERM`. `os.listen_signals(6)` leaves `SIGHUP` alone. |
| `os.signals() -> Channel[String]` | From now on, `SIGTERM`, `SIGINT` (Ctrl+C) and `SIGHUP` no longer stop the program: each arrives as a message, `"TERM"`, `"INT"` or `"HUP"`. |
| `os.descriptor(fd) -> os.Descriptor!` | For a package with C: a process waits for a file descriptor that the C has, without asking again and again ([how](c-libraries.md#waiting-for-something-that-c-has)) |
| `os.hostname() -> String` | The machine's name (`"db-montreal-2"`; in a container, the container's) |
| `os.pid() -> Int` | The operating system's number for this program |
| `os.system() -> String` | `"linux"` or `"macos"` |
| `os.arch() -> String` | The processor: `"aarch64"` (64-bit ARM) or `"x86_64"` (Intel, AMD) |
| `os.executable() -> String` | The full path of the program's own file (`""` if the system won't say) |
| `os.binx_version() -> String` | The version of BinX that built the program (`"0.1.0"`) |
| `os.usage() -> os.Usage` | What the program uses now: `cpu_user_ns` and `cpu_system_ns` (CPU time in its own code, and in the system on its behalf), `resident` and `virtual` memory in bytes, `open_files` and `max_files`, `started_ms` (since 1970). A number the system hides, as a [sandbox](sandbox.md) can, is `-1`. |

**What the program runs on.** For logs, health pages and metrics. [`observe`](https://github.com/binx-packages/observe) uses them to name the service in traces and for Prometheus's `process_*` metrics:

```
import os

fn main() {
  let u = os.usage()
  print("{os.hostname()} ({os.system()}, {os.arch()}), pid {os.pid()}")
  print("CPU {(u.cpu_user_ns + u.cpu_system_ns) / 1_000_000} ms, {u.resident / 1_048_576} MB, {u.open_files} of {u.max_files} files")
}
```

They run where the program does, so the playground and `binx repl` can't use them.

**Signals.** By default a `SIGTERM` or Ctrl+C ends a BinX program at once. To finish your work first, listen for them:

```
import os

fn main() {
  let stop = os.signals()
  spawn worker()                       // does the real work
  match stop.receive() {
    some(sig) -> print("got {sig}: finishing the current job")
    none -> {}
  }
  finish_current_job()
}
```

A second `SIGTERM` or Ctrl+C always stops the program at once, whatever it is doing. Several processes can each call `os.signals()`; every one gets every signal. The channel closes when the process that asked for it is stopped or crashes. When nobody listens any more, since that process ended and gave the channel to nobody, a signal ends the program again. To ignore the first ones, as long as a process lives, let go of the channel: `let _ = os.signals()`.

A web server listens for them by itself (see [stopping](#stopping-graceful-shutdown)). To stop one server and go on with the program, stop the process that runs it:

```
import http
import process
import time

fn main() {
  let admin = spawn http.serve_with(18081, fn(_r) => http.text("numbers"), http.Immediate)
  time.sleep(60_000)
  admin.stop()        // the rest of the program goes on
}
```

From then on it answers nobody: a request that is being answered still gets its answer, connections that wait for their next one are closed, and a stream's `alive()` says `false`.

With `binx run`, everything after the file name goes to the program: `binx run report.bx input.csv --verbose`.

## `command`: run other programs

```binx
import command

fn main() -> ! {
  let out = command.new("git").args(["log", "--oneline", "-5"]).run()?
  print(out.output())
}
```

Build the command step by step, then `run()` it:

```binx
let sent = command.new("sendmail")
  .args(["-t", "-i"])
  .input(message)          // what it reads on its standard input
  .within(30_000)          // stop it after 30 s
  .env("LANG", "C")        // added to this program's environment
  .dir("/var/spool/mail")  // the folder it runs in
  .run()?

sent.check()?              // Failed unless it exited with 0
```

**No shell, ever.** Each argument reaches the program exactly as it is: a user's text can't turn into another command, because `;`, `|`, `&&`, `$(...)` and `*` are only characters. To run a shell line on purpose, name the shell: `command.new("sh").args(["-c", line])`.

The program gets its three standard files and nothing else that's open here: no listening port, no connection, no file.

| On the command | Does |
|---|---|
| `command.new(program)` | The program, looked up in PATH unless it has a `/` |
| `.args(list)`, `.arg(a)` | Its arguments, added in order |
| `.input(text)`, `.input_bytes(b)` | What it reads on its standard input; without one, it reads the end at once |
| `.within(ms)` | A time limit (0 or less: no time is left, and it isn't started): past it, the program is stopped (SIGTERM, then SIGKILL a second later) and the run fails with `Unavailable`. With `start()`, the limit is applied when you call `wait()` |
| `.output_limit(bytes)` | The most it may write, on its output and on its errors each: 64 MB (`command.OUTPUT_LIMIT`) when this isn't called. A program that writes more is stopped and the run fails with `Failed`, so it can't fill this one's memory |
| `.env(name, value)` | A variable added to this program's environment (or replacing one of the same name). Panics with an empty name or one with a `=` |
| `.clean_env()` | Only the variables given with `env`, none of this program's own |
| `.dir(path)` | The folder it runs in (`NotFound` if there's no such folder) |
| `.run() -> Output!` | Runs it to the end |
| `.start() -> Running!` | Starts it, and gives it back while it runs |

`run()` and `wait()` end when the program does, with all that it wrote. One that leaves another running behind it (`sh -c "server &"`) isn't waited for (after `command.LEFT_BEHIND`, 200 ms, for what may still be on its way): give the one left behind its own output, like a file, since nobody reads this one any more.

**Any exit code is an `Output`**, not a failure: many programs say something with their code (`grep` exits with 1 when it finds nothing). `run()` fails only when the program can't start (`NotFound` when there's no such program, `Forbidden` when it may not be run, `Unavailable` when the system can't start one now, `Invalid` when its name, an argument, a variable or its folder has a zero byte, where the system would cut it short), or runs past its time limit.

| `Output` | |
|---|---|
| `out.code` | The exit code, or -1 when a signal ended it |
| `out.signal` | The signal that ended it (9 for SIGKILL, 15 for SIGTERM), or 0 |
| `out.output()`, `out.errors()` | What it wrote to its standard output and error, as text; bytes that aren't UTF-8 become U+FFFD |
| `out.stdout`, `out.stderr` | The same, as `Bytes`, exactly |
| `out.successful()`, `out.failed()` | It exited with 0, or not |
| `out.check() -> Output!` | Itself when it exited with 0; else `Failed`, with the code and the end of its error output |

**While it runs** (`start()`): write to it, see whether it still runs, wait for it, or stop it.

```binx
let sorter = command.new("sort").start()?
for city in ["Québec", "Laval", "Gatineau"] {
  sorter.write("{city}\n")?
}
print(sorter.wait()?.output())     // Gatineau, Laval, Québec
```

| `Running` | |
|---|---|
| `r.write(text)`, `r.write_bytes(b)` | Writes to its input: `Unavailable` once it doesn't read any more (just after it ends, the system may still take one write, which is then lost) |
| `r.close_input()` | It reads the end of its input (most programs then finish) |
| `r.running()` | Whether it still runs |
| `r.wait() -> Output!` | Closes its input, and waits for it to end. Only once: again is `Invalid`. If the process that waits is stopped or crashes, the program is stopped with it; `run` is the same, from the moment the program starts |
| `r.stop()` | SIGTERM, then SIGKILL a second later; waits until it ended |
| `r.id()` | Its process id, as the system knows it |

Both outputs are read at the same time, by processes of their own, so a program that writes a lot to one while this waits on the other never gets stuck. While it runs, the BinX process waiting for it is parked and every other process keeps running: a server can run thousands at once.

A program that starts others needs the `"programs"` [permission](packages.md#permissions-what-a-package-can-reach) for its packages, and can't have a [sandbox](sandbox.md): the program it starts wouldn't be sandboxed, so the build refuses `import command` there.

## `process`: know when processes end, and restart them

```
import process

let worker = spawn import_orders(file)      // `spawn` used as a value: a Process
match worker.wait() {
  Finished -> print("done")
  Crashed(message) -> print("it crashed: {message}")
  Stopped(reason) -> print("it was stopped: {reason}")
}
```

| Function | What it does |
|---|---|
| `p.wait() -> Exit` | Waits until the process has ended: `Finished`, `Crashed(message)` with the panic's message, file and line, or `Stopped(reason)`. Answers at once if it already ended. |
| `p.watch(exits: Channel[Exit])` | Sends how the process ended to `exits`, once it ends (a monitor). |
| `p.watch_as[T](who: T, ended: Channel[Exited[T]])` | The same for many processes on one channel: `Exited(who, how)` says which one ended. `who` is anything that tells them apart: a name, a number, a value of yours. |
| `p.restart() -> Process` | Starts the same function again, with the arguments the process was first given. |
| `p.stop()` / `p.stop_with(reason: String)` | Asks the process to stop: at its next loop turn if running, at once if sleeping or waiting on a channel or a socket. `wait` then gives `Stopped(reason)`. Does nothing if it has ended. |
| `p.wait_within(ms: Int) -> Exit?` | As `wait`, but gives up after `ms` milliseconds: `none` if the process is still running (it keeps running). |
| `p.ended() -> Bool` | Has it ended (finished, crashed or stopped)? Doesn't wait. |
| `process.register(p: Process, name: String) -> Bool` | Gives the process a name to be found by. `false` if another running process has it. The name goes when the process ends. |
| `process.named(name: String) -> Process?` | The running process registered as `name`. |
| `process.unregister(name: String)` | Takes the name away (the process keeps running). |
| `process.limit_memory(size: String)` | The running process may hold at most `size`: `"64 MB"`, `"512 KB"`, `"2 GB"` (B, KB, MB, GB, any case; `"64M"` works too). Going over stops it, as `stop` does, with the reason `it used more than 64 MB, its memory limit`; the rest of the program keeps running, and a supervisor restarts it. Processes it starts afterwards get the same limit. See [memory limits](concurrency.md#memory-limits-a-runaway-process-is-stopped). |
| `process.share_memory(size: String)` | The running process and the ones it starts from now on may hold at most `size` together. When the group goes over, the one holding the most is stopped (usually the one that leaks), with the reason `its group went over 2 GB, the memory limit its processes share, and it held the most (1.4 GB)`. Works with `limit_memory`: each can have its own limit too. |
| `process.share_cores(n: Int)` | The running process and the ones it starts from now on use at most `n` cores together ([how](concurrency.md#how-many-cores-a-job-may-use)) |
| `process.memory() -> Int` | Bytes of memory the running process holds now. |
| `process.High.set_priority()` | How urgent the running process is: `process.High`, `process.Normal` (every process starts there) or `process.Low`. High runs before the others; Low runs when nothing else waits, and after every 8 normal turns. See [priorities](concurrency.md#priorities-urgent-work-first). |
| `process.priority() -> process.Priority` | The running process's priority. |
| `process.current() -> Process` | The running process itself, to hand to others so they can watch or stop it. |
| `process.link(p: Process)` | Links the current process and `p`: if either crashes or is stopped, the other is stopped too. |
| `process.supervise(children: List[Process]) -> Exit` | Restarts any child that crashes or is stopped by a memory limit. `Finished` once all have finished normally (or were stopped on purpose, which isn't undone); `Crashed` if that takes more than 5 restarts within 10 seconds, after stopping the others. |
| `process.supervise_with(children, max_restarts: Int, seconds: Int) -> Exit` | The same, with your own limit. |

`enum Exit { Finished, Crashed(message: String), Stopped(reason: String) }`. More in the [concurrency guide](concurrency.md#supervisors-restart-what-crashes).

**Process values: what follows the work**

A process can hold a few named values (a request id, a trace, the user it works for). Every process it starts gets a copy, so the value follows the work without being passed to each function, and there's nothing to thread through your code.

```
fn handle(req: http.Request) -> http.Response {
  process.put("request_id", req.header("x-request-id") ?? "none")
  spawn send_receipt(req.body)    // send_receipt, and what it starts, see the same id
  ...
}

fn log(message: String) {
  print("[{process.get("request_id") ?? "-"}] {message}")
}
```

| Function | What it does |
|---|---|
| `process.put(name: String, value: String)` | Gives the running process `value` under `name` (replacing the old one). Processes it starts from then on get a copy. |
| `process.get(name: String) -> String?` | The running process's value under `name`, put here or inherited. |
| `process.remove(name: String)` | Takes the value away from the running process. |
| `process.values() -> List[process.Value]` | All of them, in the order they were put: each has `name` and `value`. |

A change is seen only by the process that makes it and the processes it starts afterwards: processes already started keep their copy, and the one that started it never sees it. A process restarted with `p.restart()` gets the values of the process that restarts it (usually its supervisor), like any new process. Values are text: keep them few and small, since each `spawn` copies them. A program that never calls `process.put` pays nothing for this.

**Landmarks: be told when work is stuck**

```
let mark = process.landmark("import orders", 60_000)
for o in orders {
  save(o)
  mark.reached()
}
mark.done()
```

When nothing is reached for 60 seconds, BinX prints `warning: "import orders" is stuck: no progress for 60 s`, and tells when it moves again. It never stops anything. [When work gets stuck](stuck-work.md) shows where to use them.

| Function | What it does |
|---|---|
| `process.landmark(name: String, ms: Int) -> process.Landmark` | Watches a piece of work of this process. `ms`: the longest time without progress that's normal (1 or more, or it panics). |
| `process.landmark_with(name: String, ms: Int, tell: fn(process.Alarm)) -> process.Landmark` | The same, calling `tell` instead of printing. |
| `mark.reached()` | The work moved on: the time starts again. |
| `mark.done()` | The work is finished. |
| `alarm.text() -> String` | The alarm as one line. |

`enum Alarm { Stuck(name: String, ms: Int), Moving(name: String, ms: Int) }`.

**The whole program: `process.stats()`**

```
let s = process.stats()
print("{s.processes} processes alive, {s.ready} waiting for a turn, {s.memory / 1048576} MB")
```

`process.stats() -> process.Stats` reads counters the scheduler keeps anyway (keeping them costs nothing that can be measured; reading them, a few nanoseconds per worker thread). For health checks, logs, and metrics such as Prometheus's:

| Field | What it counts |
|---|---|
| `processes` | Processes alive now, `main` included. |
| `started` | Processes started since the program began (`main` not counted). |
| `crashed` | Of those, how many ended on a panic or a failure nothing handled. |
| `stopped` | How many were stopped: `stop`, a link, a memory limit. |
| `ready` | Processes ready to run, waiting for a turn. A number that stays high means more work than CPU. |
| `waiting` | Waits on the network, files or the clock (`time.sleep`, time limits). |
| `workers` | Worker threads: how many processes can run at the same time. |
| `memory` | Memory the operating system gives the program, in bytes (its resident size). |
| `uptime_ms` | Milliseconds since the program started. |

Each number is exact when read; together they're a snapshot taken over a few nanoseconds, so `started - crashed - stopped` can differ from `processes - 1` by a process that is just ending. Under a seed (`binx test --seeds`, `BINX_SEED`) there is one worker and `uptime_ms` follows the virtual clock, so the numbers are the same in every run except `memory`. In the playground's interpreter, `workers` is 1 and `memory` is 0. The [`observe` package](https://github.com/binx-packages/observe) turns them into Prometheus metrics.

## `shared`: a table that every process reads

```binx
import shared

fn main() {
  let prices: shared.Table[String, Int] = shared.table()

  prices.put("latte", 525)
  prices.put_for("special", 495, 60_000)
  print("{prices.get("latte") ?? 0}")
}
```

A `Table[K, V]` has Int or String keys and any values. Give it to a `spawn` or send it on a channel: every copy leads to the same entries. When to use one, and when a channel: [A table that every process reads](concurrency.md#a-table-that-every-process-reads). Times are in milliseconds.

| | |
|---|---|
| `shared.table() -> Table[K, V]` | A new one, empty. Write its type where you keep it. |
| `t.get(key) -> V?` | A copy of the value. |
| `t.peek(key) -> V?` | The same, without counting as a read. |
| `t.has(key) -> Bool` | Is it there? |
| `t.put(key, value)` | Writes it, over the one that's there. |
| `t.put_for(key, value, ms)` | The same, gone after `ms`. With 0 it's gone already, and so is the one that was there. |
| `t.put_with(key, value, life)` | The same, with a `shared.Life(ms: 60_000, idle: 5_000)`: gone after a minute, or when nobody has read or written it for 5 seconds. |
| `t.add(key, value) -> Bool` | Writes it only if there's none. Of several processes that try at once, one gets `true`. |
| `t.update(key, change) -> V?` | Writes what `change(value)` gives, and gives it. `change` gets `none` when there's no value, and takes the entry out by giving `none`. No other process's change is lost: `change` may be asked again. The entry then has no end. |
| `t.pull(key) -> V?` | Takes it out, and gives it. Only one process gets it. |
| `t.forget(key) -> Bool` | Takes it out. Was it there? |
| `t.clear()` | Takes everything out. |
| `t.len() -> Int` | How many there are. It looks at all of them. |
| `t.keys() -> List[K]` | Every key, in no order. What others write meanwhile may be missing. |
| `t.clean() -> Int` | Frees the entries that have ended, and says how many. They are never given, and each write frees a few: this frees the rest now. |
| `t.reads_of(key) -> Int` | How often it was read since this was last asked. |
| `t.reads() -> Reads` | Reads since the table was made: `hits` and `misses`. |

### Never more than so many entries

`t.limit(10_000, 100)` keeps a table at 10,000 entries: when a new key needs room, the one that nobody wrote or read for the longest leaves.

```binx
import shared

fn main() {
  let names: shared.Table[Int, String] = shared.table()
  names.limit(2, 100)
  names.put(1, "Zoé")
  names.put(2, "Noah")
  let _ = names.get(1)
  names.put(3, "Léa")

  print("{names.has(1)} {names.has(2)} {names.has(3)}")    // true false true
}
```

| | |
|---|---|
| `t.limit(entries, chances)` | At most so many from now on (`0`: any number). A read is looked at only when it's the entry's turn to leave: one that was read goes to the end of the line instead, at most `chances` in a row. With `0` chances the entry that came first leaves, whatever was read or written since. |
| `t.leaving(most) -> List[K]` | The keys that would leave first, at most so many (`0`: all). It looks at all entries. |
| `t.gone() -> Gone` | How many entries left on their own since the table was made: `evicted` (it was full) and `ended`. |

- Up to 4,096 entries, the one that leaves is the first of the whole table. In a bigger table it's the first of one of its 64 parts, the one the new key goes to: nearly the same, and no process waits for another part.
- Entries that were there before the first `limit` stand in line in no order.

### For a cache or a pool of your own

A process that remembers something about an entry needs to know later whether it's still the same one. Each write has a **version**: a number that is higher than the one of any earlier write of that key, also when the key was taken out in between. No two writes of a table have the same one. With it, a process never takes out or writes over a value that is newer than the one it knows:

```binx
import shared

fn main() {
  let rooms: shared.Table[Int, String] = shared.table()
  let mine = rooms.write(12, "Zoé", shared.Life(), 0)    // only if nobody has it
  rooms.put(12, "Noah")                                  // somebody writes over it

  print(rooms.drop(12, mine))                            // false: it's not mine any more
  print(rooms.get(12) ?? "")                             // Noah
}
```

| | |
|---|---|
| `t.find(key) -> Found[V]?` | As `get`, with more: `value`, `version`, and `old` (older than its `Life.fresh`). |
| `t.look(key) -> Found[V]?` | As `find`, without counting as a read. |
| `t.version_of(key) -> Int` | The version, `0` when there's no entry. It copies nothing. |
| `t.write(key, value, life, was) -> Int` | Writes only over the version `was` (`0`: only if there's none; `-1`: over anything). Gives the new version, or `0` when it wrote nothing. |
| `t.swap(key, value, was) -> Int` | The same over an entry of version `was`, which then ends when it would have ended. An `idle` time begins again, as with every write. |
| `t.touch(key, life) -> Bool` | Gives an entry other ends, from now on. The value and the version stay. |
| `t.expires_in(key) -> Int?` | The milliseconds it has left: `-1` without an end, `none` when it isn't there. |
| `t.take(key, was) -> V?` | Takes out the version `was`, and gives it. Unlike the other functions, it also finds an entry that has ended and isn't freed yet. |
| `t.drop(key, was) -> Bool` | The same, without giving the value. |
| `t.follow()` | From now on, keeps the entries that leave on their own: those that are written over, that have ended (once a write or `clean` comes across them), and that a `limit` takes out. |
| `t.left() -> List[Left[K, V]]` | Those entries, the first one first: `key`, `value`, `version`, `ended` and `evicted`. Each is given once, however many processes ask. |
| `t.news() -> Bool` | Whether somebody should look: something is kept for `left` where there was nothing, or an entry has a time where none had. It says so once. Ask after a write, and tell the process that cleans. |
| `t.alarm()` | From now on `news` says yes to everybody, each time: before the process that looks after the table ends, for one. |
| `t.timed() -> Int` | How many entries have a time: while there are some, `clean` has work. |
| `t.claim(key, who, ms) -> Int` | Says that the process `who` computes the value. After `ms` another one may claim it. Of several that try, one gets the claim's version, the others `0`. For `get` and `has` there's still nothing. |
| `t.fill(key, value, life, claim) -> Filled` | Writes the value of a claim. `version` is `0` when the claim was over: somebody wrote the key, forgot it, or cleared the table meanwhile. `wanted`: somebody asked `claimed`. |
| `t.claimed(key) -> Claim?` | Who computes it (`who`, a `Process`) and the claim's `version`. |
| `t.writes() -> Int` | Writes since the table was made. |
| `t.bytes() -> Int` | What all entries take in memory. |

- `shared.Life(fresh: 60_000)` marks a value as old after a minute. It's still given, and `find` says `old: true`: time to compute a new one, without making anybody wait.
- **After `follow`, somebody has to call `left` from time to time.** The table keeps what left until then, or until the table itself is gone: `limit` doesn't count it. What `pull`, `forget`, `take`, `drop`, `update` (giving `none`) and `clear` take out isn't in it: who calls those knows.

### One number for everybody

A counter, a total or the next number to give out needs no table. `shared.number(0)` is one Int that every process reads and changes in one step, without waiting for anybody (about 8 ns):

```binx
import shared

fn sell(sold: shared.Number, done: Channel[Bool]) {
  for _ in 0..1_000 {
    sold.add(1)
  }
  done.send(true)
}

fn main() {
  let sold = shared.number(0)
  let done: Channel[Bool] = channel()
  spawn sell(sold, done)
  spawn sell(sold, done)
  let _ = done.receive()
  let _ = done.receive()
  print("{sold.get()}")    // 2000
}
```

| | |
|---|---|
| `shared.number(first) -> Number` | A new one. Every copy is the same number. |
| `n.get() -> Int` | What it is now. |
| `n.add(more) -> Int` | Adds (below 0: takes away), and gives the new value. No other process's change is lost. Past the last Int the program stops, as with `+`. |
| `n.set(to) -> Int` | Makes it `to`, and gives what it was. |
| `n.swap(was, now) -> Bool` | Makes it `now` only if it's still `was`: for a new value that depends on the old one in your own way. When it says no, read it and calculate again. |

## `sim`: several machines in one test

```binx
import net
import sim

fn test_the_bank_answers() {
  let bank = sim.node("bank", fn() { serve_bank(5432) })
  bank.wait_for(5432)
  sim.partition(sim.test(), bank)   // the network to the bank is cut
  sim.heal_all()
  bank.crash()                      // its program dies
  bank.restart()                    // and boots again
}
```

For seeded tests (`binx test --seed`, `--seeds`): each node stands for a program on its own machine, reached by its name (`net.connect("bank", 5432)`). A test can crash a node and start it again, cut the network between two nodes (both ways or one), set a node's clock wrong and make its disk stand still (`node.slow_disk(ms)`); `--faults crash,partition,skew,disk` lets the seed do the same at random, replayed exactly by the seed. Outside a seeded run, `sim.node` stops the test, saying so. Everything is in [Several machines in one test](network-faults.md#several-machines-in-one-test).

## `sqlite`: a database in a file

```binx
import sqlite

fn main() -> ! {
  let db = sqlite.open("shop.db")
  db.run("create table if not exists orders (id integer primary key, city text, cents integer)")
  let city = "Montréal"
  let id = db.insert("insert into orders (city, cents) values ({city}, {1295})")
  print("order {id}")
  let cities: List[String] = db.query("select city from orders where cents > {500}")
  print(cities.join(", "))
}
```

SQLite 3.55.0 is built into BinX (with JSON, full-text search FTS5, R-trees and math functions), so there's nothing to install. Rows fill [your own types](databases.md#rows-that-fill-a-type), and a `{value}` in the SQL is sent apart from it, never pasted in. Every failure comes back as its kind (`Conflict` for a duplicate, `Invalid` for a NOT NULL or CHECK, `NotFound` for a missing file...), with SQLite's code in `e.fields["code"]`. It has transactions, savepoints, prepared statements, backups, time limits, cancelling, and pools shared by many processes. Everything is in the [SQLite guide](sqlite.md).

## `traps`: notice who shouldn't be there

For the fake keys and files of `binx.json`'s `"traps"`. Reading one warns without any code: [how to set traps](security-guide.md#8-set-traps).

```binx
import traps

fn main() {
  if traps.caught("Bearer some-key") {
    print("somebody has a copy of .env")
  }
  traps.sprung("the fake customer 999 was opened")
  print(traps.count())
}
```

| Function | What it does |
|---|---|
| `traps.caught(text) -> Bool` | Whether `text`, from outside, holds the value of a trap variable (8 characters or more). Warns when it does |
| `traps.sprung(what)` | Warns about a trap of your own: `security: the fake customer 999 was opened` |
| `traps.count() -> Int` | How many times a trap was touched since the program started |

It works in built programs, `binx run` and `binx test`, not in the playground.

## `time`: dates, durations and waiting

```
import time

let now = time.now()                              // this moment, in UTC
print(now.iso())                                  // 2026-12-17T14:30:05Z
let montreal = time.zone("America/Montreal")?     // load a zone once, keep it
let here = now.in_zone(montreal)                  // the same moment, seen from Montreal
print(here.format("D MMMM YYYY [at] HH:mm z"))    // 17 December 2026 at 09:30 EST
let due = here.add_days(30)                       // 30 calendar days, same time of day
let flight = time.parse("2026-12-17T09:30:00-05:00")?
if started.since().in_seconds() > 5 { print("slow") }
```

A `time.Time` is a moment (the field `t.ns`: nanoseconds since 1970 UTC, from 1677-09-21T00:12:43.145224192Z to 2262-04-11T23:47:16.854775807Z) plus where it's seen from:
- **UTC**, the default: `time.now()`, `time.date(...)`;
- **a fixed offset**, kept from text like `2026-12-17T09:30:00-05:00` (`t.offset` is in seconds east of UTC);
- **a named zone**, like `America/Montreal`, whose offset follows daylight saving time by itself.

The date, the time of day, `iso()`, `format` and every calendar helper use that view, so `here.hour()` is 9 in Montreal while `now.hour()` is 14 in UTC: the same moment. Comparisons and durations use the moment. A `time.Duration` is a length of time in nanoseconds (`d.ns`), negative when it goes backwards. Every calendar and zone result is the same as Go's `time` package gives (the tests check it), and the Laravel-style helpers give what Carbon gives.

**Time zones**

| Function or method | Gives |
|---|---|
| `time.zone(name) -> Zone!` | A zone from the system's time zone files (the IANA database): `"America/Montreal"`, `"America/Sao_Paulo"`, `"Europe/Paris"`, `"UTC"`. `"Local"` is the computer's own (the `TZ` environment variable, or else `/etc/localtime`). Capitals don't matter (`"america/sao_paulo"` works, as in PHP), and `zone_name()` gives the official spelling, `America/Sao_Paulo`, on every system. Editors complete the names inside the quotes and warn about one your computer doesn't have. Fails with `NotFound` for an unknown zone and `Invalid` for a name that isn't one. Load it once and keep it: each call reads the file |
| `t.in_zone(z)`, `t.utc()`, `t.with_offset(seconds)` | The same moment, seen from a zone, from UTC, or with a fixed offset of less than a day (more is a panic) |
| `z.now_in()`, `z.today_in()` | Now, or midnight today, in a zone |
| `z.date_in(y, m, d)`, `z.date_time_in(y, m, d, h, min, s)` | The first moment of a day, or a local date and time, in a zone: `montreal.date_time_in(2026, 12, 17, 9, 30, 0)` |
| `t.zone_name()`, `t.zone_abbr()`, `t.is_dst()` | `"America/Montreal"`, `"EST"` or `"EDT"`, and whether daylight saving time is in effect |

Around a daylight saving change, the rule is the same in every zone: a local time that doesn't exist (2:30 on the night clocks jump to 3:00) moves forward by the jump, to 3:30, and one that happens twice (1:30 on the night they go back) is the first of the two. Python, Java and JavaScript's Temporal do the same; Go promises neither. `t.add_days(1)` keeps the time of day across the change (that day lasts 23 or 25 hours), while `t.add(time.hours(24))` adds exactly 24 hours.

**The edges of a day or an hour are real moments, and `t` is always between them.** `start_of_day()` is the first moment of the day: 1:00 on a day whose midnight the clocks skipped (São Paulo, 4 November 2018), and the first of two midnights when they went back over it (Havana). `start_of_hour()`, `end_of_hour()` and `truncate` with less than a day stay in the hour `t` is in: in Montreal on 1 November 2026, the second 1:45 (`-05:00`) starts its hour at the second 1:00.

The files come from the operating system: they're on macOS and almost every Linux server (the `tzdata` package). A minimal container (`FROM scratch`, distroless) may not have them: copy `/usr/share/zoneinfo` into it, or point `ZONEINFO` to a folder with them. The playground has no zone files, so only `"UTC"` works there.

**Time zones, step by step**

A flight from Montreal to São Paulo, written with the zones it touches:

```binx
import time

type Flight {
  code: String
  departs: time.Time
  minutes: Int
}

fn main() -> ! {
  let montreal = time.zone("America/Montreal")?
  let sao_paulo = time.zone("america/sao_paulo")?

  // A local time in a zone: 22:05 in Montreal, on 17 December.
  let departs = montreal.date_time_in(2026, 12, 17, 22, 5, 0)
  let f = Flight("YUL-GRU", departs, 590)
  let lands = f.departs.add_minutes(f.minutes).in_zone(sao_paulo)
  print("departs {f.departs.format("ddd D MMM HH:mm z")}")
  print("lands   {lands.format("ddd D MMM HH:mm z")} ({lands.zone_name()})")
  print("in UTC  {lands.utc().iso()}")

  // The night the clocks go back in Montreal (1 November 2026): a 25-hour day.
  let sat = montreal.date_time_in(2026, 10, 31, 12, 0, 0)
  print("next day, same time: {sat.add_days(1).format("ddd HH:mm z")}")
  print("24 hours later:      {sat.add(time.hours(24)).format("ddd HH:mm z")}")
  print("that day lasts {sat.add_days(1).start_of_day().between(sat.add_days(2).start_of_day()).text()}")

  // Text with an offset keeps it; JSON writes it back the same way.
  let t = time.parse("2026-12-17T09:30:00-05:00")?
  print("{t.iso()} is {t.utc().iso()}")
  print("weekday in Montreal: {t.in_zone(montreal).weekday_name()}, is_weekend: {t.in_zone(montreal).is_weekend()}")
}
```

It prints:

```
departs Thu 17 Dec 22:05 EST
lands   Fri 18 Dec 09:55 -03 (America/Sao_Paulo)
in UTC  2026-12-18T12:55:00Z
next day, same time: Sun 12:00 EST
24 hours later:      Sun 11:00 EST
that day lasts 25h0m0s
2026-12-17T09:30:00-05:00 is 2026-12-17T14:30:00Z
weekday in Montreal: Thursday, is_weekend: false
```

What to take from it:

1. **Load a zone once and keep it.** `time.zone(...)` reads a file; pass the `Zone` around (or keep it in a struct) instead of loading it again for every date.
2. **A `Time` is one moment.** `f.departs.add_minutes(590)` is the same instant wherever it's seen from; `.in_zone(sao_paulo)` only changes how it reads (09:55 in São Paulo is 12:55 UTC). Comparisons (`before`, `same`) and `between` use the moment, so a Montreal time and a São Paulo time compare correctly.
3. **Calendar days and hours aren't the same thing.** On the night the clocks go back, `add_days(1)` keeps the time of day (12:00 to 12:00, 25 hours later), and `add(time.hours(24))` adds exactly 24 hours (11:00). Use `add_days`, `add_months` and the `next_*` helpers for calendar steps, and `add`/`add_hours` for durations.
4. **The abbreviation is the zone's own.** `z` shows what the zone files call it: `EST`/`EDT` for Montreal, `-03` for São Paulo (Brazil has no official abbreviation, so the database writes the offset). Use `Z` (`-03:00`) when you want a number every time.
5. **Text keeps its offset.** `time.parse("...-05:00")` gives a Time at -05:00; JSON writes it back with that offset. Call `.utc()` or `.in_zone(z)` to see it from somewhere else.
6. **Store moments in UTC, show them in the user's zone.** Save `t.utc().iso()` (or `t.unix_ms()`) in the database, keep each user's zone name (`"America/Montreal"`) next to their profile, and convert when showing: `stored.in_zone(user_zone)`.

**Zone names**

- They're the IANA names every system uses: `Continent/City`, like `America/Montreal`, `America/Sao_Paulo`, `Europe/Paris`, `Asia/Kolkata`, plus `UTC`. `binx` reads the operating system's copy, so a server follows its own `tzdata` updates.
- Capitals don't matter: `"america/sao_paulo"` works and `zone_name()` gives `America/Sao_Paulo`, the same on macOS (whose file names ignore capitals) and Linux (whose don't).
- Some names are old aliases: `America/Montreal` points to `America/Toronto` (the same rules since 1970), and `US/Eastern`, `Brazil/East` or `Canada/Eastern` still work on most systems. Newer Linux distributions can move old aliases to a separate package (Debian's `tzdata-legacy`), so prefer the main name (`America/Toronto`) for a server you don't control.
- Editors complete the names inside the quotes from your computer's list, and warn about one it doesn't have, with the closest names ("did you mean \"America/Montreal\"?"). See [Editors and autocomplete](editors.md#time-zone-names).

**Where the zone files come from**

| Where | Zones |
|---|---|
| macOS, and Linux with `tzdata` (almost every server and image: Debian, Ubuntu, Fedora, Alpine with `tzdata` installed) | All of them, from `/usr/share/zoneinfo` |
| A minimal container (`FROM scratch`, distroless) | None until you copy them in: `COPY --from=debian:bookworm /usr/share/zoneinfo /usr/share/zoneinfo`, or put them anywhere and set `ZONEINFO=/that/folder` |
| The playground | Only `"UTC"`: `time.zone` with another name fails with `NotFound` |

`time.zone("Local")` is the computer's own zone: the `TZ` environment variable when it's set (`TZ=America/Montreal ./app`), otherwise `/etc/localtime` (with `TZ=Local` too). On a server, prefer a named zone: a server's own zone is usually UTC and can change when it's moved.

**When something fails**

| Message | Why, and what to do |
|---|---|
| `not a time zone name: "..." (like "America/Montreal")` (`Invalid`) | The name has characters a zone name can't (spaces, `..`, a leading `/`). Usually user input: check it before using it |
| `no time zone "..." in this system's time zone files` (`NotFound`) | A misspelling, or a zone the computer doesn't have: install `tzdata`, copy the files in, or set `ZONEINFO` |
| `no time zone files here (the playground and `binx repl` have none)` (`NotFound`) | In the playground or `binx repl`: `binx run` or `binx build` the program to use named zones |

Since these are ordinary failures, a name from a database or a form can fall back: `let z = time.zone(user.tz) ?? time.zone("UTC")?`.

**Making a Time**

| Function | Gives |
|---|---|
| `time.now() -> Time` | The computer's clock |
| `time.date(y, m, d)` | Midnight UTC of that day: `time.date(2026, 12, 17)` (`z.date_in(y, m, d)` for a zone) |
| `time.date_time(y, m, d, h, min, s)` | That moment in UTC. Values past their range carry over: month 13 is January of the next year, day 0 the last day of the month before |
| `time.parse_date(y, m, d)` / `time.parse_date_time(y, m, d, h, min, s)` | The same for numbers from outside (a form, a file): fails with `Invalid` for a date that isn't in the calendar (February 30, month 13) or that no time can hold, where the ones above carry over, and stop the program. In a zone: `z.parse_date_time_in(y, m, d, h, min, s)` |
| `time.from_unix(seconds)` / `time.from_unix_ms(ms)` | From a Unix timestamp (JavaScript's `Date.now()` is in ms) |
| `time.parse_unix(seconds)` / `time.parse_unix_ms(ms)` | The same for a number from outside (a request, a file, a table): fails with `Invalid` when no time can hold it, where `from_unix` stops the program |
| `time.parse(text) -> Time!` | ISO 8601 / RFC 3339: `2026-12-17`, `2026-12-17T14:30`, `2026-12-17 14:30:05`, `2026-12-17T14:30:05.123Z`, `2026-12-17T09:30:00-05:00`, `1850-01-01T00:00:00-05:17:32`. The offset is kept (`.utc()` converts); without one it's UTC. Anything else fails with `Invalid`, and so does a time outside the range above (`"1608-07-03"`) |
| `time.parse_format(text, layout) -> Time!` | With a layout of the tokens below: `time.parse_format("17/12/2026 14:30", "DD/MM/YYYY HH:mm")`. Read as UTC, or at the offset that `Z` or `ZZ` reads. Missing parts are the start of 1970. Outside the range above: `Invalid` |

**Reading a Time**

| Method | Gives |
|---|---|
| `t.year()`, `t.month()` (1–12), `t.day()` (1–31) | The date |
| `t.hour()`, `t.minute()`, `t.second()`, `t.nanosecond()` | The time of day |
| `t.weekday()` | 1 for Monday to 7 for Sunday (ISO 8601) |
| `t.year_day()` | 1 for January 1st, up to 366 |
| `t.month_name()`, `t.weekday_name()` | `"December"`, `"Thursday"` |
| `t.unix()`, `t.unix_ms()` | Seconds or milliseconds since 1970 |
| `t.iso()` | `2026-12-17T14:30:05Z` in UTC, `2026-12-17T09:30:05-05:00` elsewhere, with a fraction only when there is one: the text JSON writes. Before 1900, zones had offsets with seconds, and those are written too (`1850-01-01T00:00:00-05:17:32`), so the text always reads back as the same moment |
| `t.format(layout)` | See the tokens below |
| `t.before(u)`, `t.after(u)`, `t.same(u)` | Comparisons (`t.ns < u.ns` works too) |

**Changing a Time** (each gives a new Time)

| Method | Gives |
|---|---|
| `t.add(d)`, `t.subtract(d)` | Plus or minus a Duration |
| `t.add_seconds(n)`, `add_minutes`, `add_hours` | Plus `n` of them, exactly (negative goes back) |
| `t.add_days(n)` | `n` calendar days later, at the same time of day (in a zone, across a daylight saving change too) |
| `t.add_months(n)`, `t.add_years(n)`, `t.add_date(years, months, days)` | Calendar arithmetic. A day past the month's end carries over: January 31 plus a month is March 3 (March 2 in a leap year) |
| `t.start_of_day()`, `t.start_of_month()` | The first moment of that day, or of the month, where `t` is seen from: midnight, unless the clocks skipped it |
| `t.truncate(d)` | Rounded down to a multiple of `d`: `t.truncate(time.minutes(15))` |

**Helpers that read like speech** (the tests compare each one with Carbon 3, on the same dates). They work where `t` is seen from: for a Time in Montreal's zone, `is_today()` means today in Montreal.

| Kind | Functions and methods |
|---|---|
| Shortcuts | `time.today()`, `time.tomorrow()`, `time.yesterday()`: midnight UTC; `z.today_in()` for a zone |
| Questions | `t.is_today()`, `is_tomorrow()`, `is_yesterday()`, `is_past()`, `is_future()`, `is_weekend()`, `is_weekday()`, `is_same_day(u)`, `is_same_month(u)`, `is_same_year(u)`, `is_between(a, b)` (both included), `in_leap_year()` |
| Edges | `t.start_of_hour()`, `end_of_hour()`, `end_of_day()`, `start_of_week()` (Monday), `end_of_week()` (Sunday), `end_of_month()`, `start_of_year()`, `end_of_year()`; an end is the last nanosecond (23:59:59.999999999) |
| Moving | `t.add_weeks(n)`, `t.add_weekdays(n)` (Monday to Friday only), `next_day()`, `previous_day()`, `next_week()`, `previous_week()`, `next_month()`, `previous_month()`, `next_year()`, `previous_year()` |
| A weekday | `t.next(time.Monday)` and `t.previous(time.Friday)`: that day after or before `t`'s day, at midnight (a week away when `t` is already one). `time.Weekday` is an enum, `Monday` to `Sunday` |
| Differences | `t.diff_in_seconds(u)`, `diff_in_minutes`, `diff_in_hours`, `diff_in_days`, `diff_in_weeks`, `diff_in_months`, `diff_in_years`: whole units from `t` to `u`, negative when `u` is earlier. Days, weeks, months and years count the calendar where `t` is seen from: noon to noon is a day, also when the clocks changed in between, and from January 31 to February 28 is 0 months |
| For people | `t.ago()`: `"3 hours ago"`, `"2 days from now"`, `"0 seconds ago"`; `t.relative_to(u)` measures from `u` instead of now |
| Month lengths | `t.days_in_its_month()`, and `time.days_in_month(year, month)`, `time.is_leap_year(year)` |

`next_month()` and `next_year()` stay in the month they reach: January 31 gives February 28, and February 29 gives February 28 the year after. `add_months(1)` carries over instead: January 31 gives March 3. `add_months_no_overflow(n)` is the first kind for any `n`.

**Durations**

| Function or method | Gives |
|---|---|
| `time.nanoseconds(n)`, `microseconds`, `milliseconds`, `seconds`, `minutes`, `hours`, `days` | A Duration (`time.days(1)` is exactly 24 hours; `t.add_days(1)` is a calendar day) |
| `t.since()`, `t.until()` | From `t` to now, from now to `t` |
| `a.between(b)` | From `a` to `b`: positive when `b` is later. A Duration holds up to 292 years: for dates further apart it's that, and `diff_in_days` or `diff_in_years` say how far |
| `d.in_ms()`, `in_seconds()`, `in_minutes()`, `in_hours()`, `in_days()` | Whole units, toward zero |
| `d.exact_seconds()` | A Float with the fraction: `1.5` |
| `d.plus(e)`, `d.times(n)` | Sums and multiples |
| `d.text()` | A short text: `1h30m0s`, `2.5s`, `350ms` |

**Layout tokens** for `format` and `parse_format`:

| Token | Gives | Token | Gives |
|---|---|---|---|
| `YYYY` | 2026 | `HH` / `H` | 09 / 9 (24-hour) |
| `YY` | 26 (read: 00 to 69 are 2000 to 2069, 70 to 99 are 1970 to 1999) | `hh` / `h` | 09 / 9 (12-hour) |
| `MMMM` / `MMM` | December / Dec | `A` / `a` | PM / pm |
| `MM` / `M` | 12 / 12 (no zero) | `mm` | 05 |
| `DD` / `D` | 07 / 7 | `ss` | 03 |
| `dddd` / `ddd` | Thursday / Thu | `SSS` / `SSSSSS` / `SSSSSSSSS` | milliseconds / microseconds / nanoseconds |
| `Z` / `ZZ` | `-05:00` / `-0500` | `z` | `EST`, the zone's abbreviation |
| `[text]` | `text`, as written | | |

When reading, `Z` and `ZZ` also take the letter `Z` for UTC, `hh` and `h` go from 1 to 12, and `z` is refused: letters like `EST` name several zones.

Anything else is copied. Put words in brackets so their letters aren't read as tokens: `"D MMMM [at] HH:mm"` gives `17 December at 14:30`. (The tokens are those of Moment.js and Day.js.)

**In JSON,** a `time.Time` field is written as `t.iso()` writes it, with its offset (`"2026-12-17T09:30:00-05:00"`), and read from any text `time.parse` accepts, keeping its offset. Text that isn't a date, or a date outside the range above, makes `json.decode` give `none`.

**Outside the range,** reading text gives a failure, as above. Building a time from numbers (`time.date(1608, 7, 3)`, or `add_years` past 2262) stops the program with the message `1608-07-03 is outside the times BinX can hold (1677-09-21 to 2262-04-11)`, since a constructor has no failure to return. For older or later dates, keep the year, month and day as numbers or text.

**Measuring and waiting**

| Function | Meaning |
|---|---|
| `time.now_ms() -> Int` | Milliseconds from a fixed point in the past, never going backwards: for measuring how long something takes (the wall clock can be changed under you) |
| `time.now_ns() -> Int` | The same clock in nanoseconds, for what takes less than a millisecond (reading it takes about 14 ns on an Apple M1) |
| `time.sleep(ms)` | Pauses the calling process for `ms` milliseconds or a little more, never less; the others keep running |

## `url`: addresses, and the values in them

```
import url

let u = url.parse("https://example.com/orders?city=Laval&page=2#totals")?
print(u.host)                               // example.com
print(u.port)                               // 443
print(u.query("page").int() ?? 1)           // 2
print(u.fragment)                           // totals
print(u.with_query("page", "3").text())     // https://example.com/orders?city=Laval&page=3#totals
```

| | |
|---|---|
| `url.parse(text) -> url.Url!` | An address in parts: a whole one, or a path like `/orders?page=2`. `Invalid`, saying why, when it isn't one |
| `u.scheme`, `u.user`, `u.password`, `u.host`, `u.port` | `""` (0 for the port) when it has none. The port is the scheme's usual one when it isn't written. `password` is [hidden](language.md#hiding-secrets-sensitive) in logs |
| `u.path`, `u.query_string`, `u.fragment` | As they're written, with their `%` codes. The fragment is what follows the `#` |
| `u.query(name) -> url.Value` | One value of the query string |
| `u.with_query(name, value)`, `u.without_query(name)` | The same address with this value set, or taken out |
| `u.origin()`, `u.text()` | `"https://example.com"`, and the whole address |
| `url.encode(text)`, `url.decode(text)` | `%` codes, for a part of a path or a value, and back |
| `url.pairs_in(text) -> List[url.Pair]`, `url.names_in(text)` | Every `name` and `value` in `"page=2&city=Laval"`, and the names, each once |

A `url.Value` is one value somebody may have sent, from an address, a form or a cookie: `.text()`, `.int()`, `.decimal()`, `.float()`, `.bool()`, `.date()`, `.list()`, `.sent()` and `.required()` ([what each reads](web.md#reading-what-was-sent)). `url.value_in("page=2", "page")` and `url.value(name, text)` make one.

Nothing a stranger can write in an address stops the program: a `%` that isn't part of a code stays as it is, and bytes that aren't UTF-8 become `�`, as in browsers. `parse` refuses spaces, line breaks and `\`, which programs read in different ways: that difference is how some addresses get past a check.
