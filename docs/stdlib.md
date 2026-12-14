# Standard library

The standard library is written in BinX (`std/*.bx`, compiled into the `binx` binary) on top of a small C runtime. Import a module to use it:

```
import http
import json
```

Only standard-library modules may declare `extern fn` (functions implemented in C), and those functions are private to their module. Your code reaches the operating system only through the safe functions listed here.

The modules keep their safety checks even when your program is built with `--unchecked`.

## `http`: an HTTP/1.1 server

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

fn main() {
  http.serve(8080, route)
}
```

### Serving

| Function | Meaning |
|---|---|
| `http.serve(port: Int, handler: fn(http.Request) -> http.Response)` | Listens on `port` (all interfaces) and calls `handler` for every request. Runs forever. If the port can't be opened, it prints `http: cannot listen on port N` and returns. |

Each connection runs in its own lightweight process, so a slow client never holds up the others. Connections are kept alive between requests (HTTP/1.1 keep-alive), and pipelined requests are answered in order.

### `http.Request`

| Field or method | Type | Meaning |
|---|---|---|
| `req.method` | `String` | `"GET"`, `"POST"` and so on |
| `req.path` | `String` | The path without the query: `"/users/1"` |
| `req.query` | `String` | Everything after `?`, or `""` |
| `req.version` | `String` | `"HTTP/1.1"` or `"HTTP/1.0"` |
| `req.body` | `String` | The request body (by `Content-Length`) |
| `req.header(name)` | `String?` | A header's value; the name is case-insensitive |
| `req.headers()` | `List[http.Header]` | Every header (`name` lowercased, `value`) |

### Making a response

| Function | Result |
|---|---|
| `http.json(value)` | 200, `application/json`. `value` is any encodable value (see `json`). |
| `http.text(body)` | 200, `text/plain; charset=utf-8` |
| `http.html(body)` | 200, `text/html; charset=utf-8` |
| `res.status(code)` | The same response with another status code |
| `res.with_header(name, value)` | The same response with an extra header |

These chain: `http.text("gone").status(410).with_header("Cache-Control", "no-store")`.

### Testing a handler without a network

`http.respond_to(raw, handler)` gives the full response text your handler produces for one raw request, exactly as the server would send it. Malformed requests get the same error response the server sends. It needs no sockets, so it also works in the browser playground.

```
let res = http.respond_to("GET /users?page=2 HTTP/1.1\r\nHost: example\r\n\r\n", route)
print(res)    # HTTP/1.1 200 OK, headers, then the body
```

### Built-in protection

The server answers bad input itself, before your handler runs:

| Situation | Response |
|---|---|
| Malformed request line or headers | `400 Bad Request`, then closes |
| Invalid `Content-Length` | `400 Bad Request`, then closes |
| Request head larger than 64 KB | `431 Request Header Fields Too Large`, then closes |
| Body larger than 16 MB | `413 Content Too Large`, then closes |

If your handler crashes (a panic), only that connection's process stops. Its memory and socket are released, and every other connection keeps being served.

## `json`

```
import json

type User {
  name: String
  age: Int
  email: String?
}

let text = json.encode(User("Ana", 31, none))
# {"name":"Ana","age":31,"email":null}

let user: User? = json.decode('{"name": "Ana", "age": 31}')
```

| Function | Meaning |
|---|---|
| `json.encode(value) -> String` | Converts any encodable value to JSON text |
| `json.decode(text)` | Reads JSON into the type its result is stored as, giving `T?` |

**Encodable values:**

| BinX | JSON |
|---|---|
| `Int` | number |
| `Bool` | `true`/`false` |
| `String` | string, properly escaped |
| `List[T]` | array |
| `T?` | the value, or `null` for `none` |
| Your own `type` | object with the fields in declaration order |

The compiler generates the encoder and decoder for each type while it compiles your program. Nothing is looked up at run time, which makes it fast and keeps it type-safe.

**`json.decode` needs to know the type.** Store its result in a variable with a declared type (`let u: User? = json.decode(body)`), or return it from a function whose return type says it (`fn read_user(body: String) -> User?`). It gives `none` when:

- the text isn't valid JSON;
- a required field is missing, or a value has the wrong type;
- a number has a fraction or doesn't fit in an `Int`;
- there is text after the JSON value;
- nesting goes deeper than 200 levels.

Keys the type doesn't have are ignored. Missing optional fields become `none`.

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

The results come from the system's math library, which is correct to within one unit in the last digit. A different machine (or the playground in your browser) can occasionally differ in that last digit. Print with `x.fixed(n)` when output must match exactly across machines. In compute-only functions (the LLVM back end), the calls go straight to the C library, so `math.sin` in a loop runs at C speed.

## `net`: TCP

```
import net

fn handle(conn: net.Conn) {
  match conn.read() {
    some(data) -> conn.write("you said: {data}")
    none -> print("client left")
  }
  conn.close()
}

fn main() {
  match net.listen(9000) {
    none -> print("port 9000 is not available")
    some(server) -> {
      while true {
        match server.accept() {
          some(conn) -> spawn handle(conn)
          none -> continue
        }
      }
    }
  }
}
```

| Function | Meaning |
|---|---|
| `net.listen(port) -> net.Listener?` | Listens on `port`, all interfaces. `none` if the port is taken or not allowed. |
| `listener.accept() -> net.Conn?` | Waits for the next client |
| `conn.read() -> String?` | Up to 64 KB of what the client sent. `none` once the client closed the connection, or on error. |
| `conn.write(data) -> Bool` | Sends all of `data`. `false` if the connection is broken. |
| `conn.close()` | Closes the connection |
| `listener.close_listener()` | Stops listening |

Every operation that can fail returns an optional or a `Bool`, so a failure can't go unnoticed. Calls that would block park only the calling process; its thread meanwhile runs other processes.

## `time`

| Function | Meaning |
|---|---|
| `time.now_ms() -> Int` | Milliseconds since a fixed point in the past, for measuring durations (not the wall-clock date) |
| `time.sleep(ms)` | Pauses the calling process; the others keep running |
