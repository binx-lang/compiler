# Requests, forms and routes

How to answer web requests: which function answers which address, reading what a visitor sent, and sending cookies, files and redirects. It's all in [`http`](stdlib.md#http-an-http11-server), with nothing to install.

- [A small API](#a-small-api)
- [Routes](#routes)
- [Reading what was sent](#reading-what-was-sent)
- [Filling a type](#filling-a-type)
- [Uploaded files](#uploaded-files)
- [Cookies](#cookies)
- [Redirects](#redirects)
- [Who is asking](#who-is-asking)
- [Testing](#testing)
- [A page that describes your API](#a-page-that-describes-your-api)
- [Your own methods on a request](#your-own-methods-on-a-request)
- [Not here yet](#not-here-yet)

## A small API

```binx
import http

type Order {
  id: Int
  city: String
  pallets: Int
}

type NewOrder {
  city: String
  pallets: Int = 1
}

// A controller: a type that keeps what its functions need.
type Orders {
  list: List[Order]

  fn index(self, req: http.Request) -> http.Response {
    let city = req.query("city").text() ?? "Montreal"
    var found: List[Order] = []
    for o in self.list {
      if o.city == city {
        found.push(o)
      }
    }
    http.json(found)
  }

  fn show(self, req: http.Request) -> http.Response! {
    let id = req.param("id").int() ?? 0
    for o in self.list {
      if o.id == id {
        return http.json(o)
      }
    }
    NotFound("no order {id}")
  }

  fn store(self, req: http.Request) -> http.Response! {
    let order: NewOrder = req.validated()
    http.json(order).status(201)
  }
}

fn home(req: http.Request) -> http.Response {
  http.text("Welcome")
}

fn only_admins(req: http.Request) -> ! {
  if (req.header("X-Key") ?? "") != "s3cret" {
    return Forbidden("admins only")
  }
}

fn routes() -> http.Routes {
  let orders = Orders([Order(1, "Montreal", 4), Order(2, "Laval", 2)])
  let admin = http.routes()
    .post("/orders", orders.store)
    .before(only_admins)

  http.routes()
    .get("/", home)
    .get("/orders", orders.index)
    .get('/orders/{id}', orders.show)
    .group("/admin", admin)
}

fn main() -> ! {
  routes().serve(8080)
}
```

What it answers:

| Request | Answer |
|---|---|
| `GET /orders?city=Laval` | 200, the orders of Laval |
| `GET /orders/2` | 200, order 2 |
| `GET /orders/9`, `GET /orders/abc` | 404, `{"error":"no order 9","fields":{}}` |
| `PUT /orders/2` | 405, with `Allow: GET, HEAD` |
| `POST /admin/orders` without the key | 403 |
| The same with the key, and `pallets=many` | 422, `{"error":"some values are missing or wrong","fields":{"city":"required","pallets":"must be a whole number"}}` |

## Routes

`http.routes()` starts empty, and each call gives the routes with one more:

| Method | What it does |
|---|---|
| `.get(path, f)`, `.post`, `.put`, `.patch`, `.delete` | `f` answers this method at this path. A GET route answers `HEAD` too |
| `.any(path, f)` | Any method, when no route for the method itself fits |
| `.on(method, path, f)` | A method by its name, like `"PURGE"` |
| `.group(prefix, routes)` | Every route of `routes`, under a prefix, with the checks that go with them |
| `.before(check)` | Runs `check(req)` before every route here. If it fails, that's the answer |
| `.around(wrap)` | Runs `wrap(req, next)` around every route here, and around the answers to requests that no route takes: a 404, a 405, and the 204 to a browser that asks first (`OPTIONS`) |
| `.in_order()` | The first route that fits wins, instead of the fixed ones. Put into others with `.group`, these routes keep their order among themselves |
| `.serve(port)` | Serves them, as [`http.serve`](stdlib.md#serving) does |
| `.answer(req)` | The answer to one request: for tests, and for the other ways to serve: `http.serve_tls(443, cert, key, app.answer)` |
| `.describe()` | Each route as text, `"GET /orders/{id}"` |

`f` is a function that takes the request and gives an `http.Response`, or an `http.Response!` when it can fail: a [`NotFound`](language.md#kinds-of-failure-notfound-invalid-) becomes a 404, an `Invalid` a 422, and so on ([the list](stdlib.md#failures-the-right-status-by-itself)). It can be the method of a value, `orders.show`, which keeps `orders` with it.

**Paths.** `{id}` takes one part of a path, whatever it is, and `{path...}`, at the end, everything that's left. A path with either goes in **single quotes**: in double quotes, `{id}` would put a variable called `id` there. To put a value in a path on purpose, join it, `prefix + '/orders/{id}'`, keep the part with a backslash, `"{prefix}/orders/\{id}"`, or use `group(prefix, orders())`. When a path in double quotes has filled in `{id}` and the function still reads `req.param("id")`, the program doesn't compile. A `/` at the end of an address changes nothing.

**Which one wins.** A fixed path wins over one with `{id}`, whatever the order they're written in: `/orders/new` works even after `/orders/{id}`. That is among the routes that take the method: with `/login` for a POST and `/{name}` for a GET, `GET /login` is the second one. An address that has routes, and none for the method, gets a `405` that says which it has. With `.in_order()`, the first one written wins; a group of routes made with it keeps its own order, and among the others the usual rule holds. Two routes that would answer exactly the same requests stop the program when it starts, and so does a path that can't work.

**Before and around.** `before` is for a yes or no:

```
fn only_admins(req: http.Request) -> ! {
  if (req.header("X-Key") ?? "") != "s3cret" {
    return Forbidden("admins only")
  }
}
```

`around` can change the request, change the answer, or answer by itself. `next` goes on to the route:

```
fn logged_in(req: http.Request, next: fn(http.Request) -> http.Response!) -> http.Response! {
  let user = user_of(req.cookie("session").text() ?? "")     // Unauthorized: a 401
  let res = next(req.with("user", user))
  res.with_header("Cache-Control", "no-store")
}
```

`req.with(name, value)` leaves a note on the request, and `req.note("user").text()` reads it in the route. A note never comes from the visitor. Checks run in the order they're written, those of the outer routes first.

**Speed.** The routes are kept once for the whole server, not once per connection, and finding one takes about as long with 200 as with 2.

## Reading what was sent

Where the value comes from, what it should be, and a default:

```
let page  = req.query("page").int() ?? 1
let city  = req.query("city").text() ?? "Montreal"
let from  = req.query("from").date()                 // a time.Time?, none when missing
let email = req.form("email").required()             // missing: a 422 that names it
let theme = req.cookie("theme").text() ?? "light"
let id    = req.param("id").int() ?? 0
```

| Where from | What it reads |
|---|---|
| `req.param(name)` | The part of the path the route calls `{name}` |
| `req.query(name)` | The address's query string: `?page=2` |
| `req.form(name)` | A form's field (POST), with files or without |
| `req.cookie(name)` | A cookie |
| `req.note(name)` | What `req.with` left |

Each gives a [`url.Value`](stdlib.md#url-addresses-and-the-values-in-them), read as one of these. All but the last two give none when the value is missing **or isn't what you asked for**, so `?page=abc` gives the default too:

| Method | Gives | From |
|---|---|---|
| `.text()` | `String?` | The value as it was sent. Sent empty (`?city=`), it's `""` |
| `.int()` | `Int?` | `12`, `-3` |
| `.decimal()` | `Decimal?` | `19.90`, exactly: for money |
| `.float()` | `Float?` | `2.5` |
| `.bool()` | `Bool?` | `1`, `true`, `on` or `yes`; `0`, `false`, `off` or `no`. A box left unchecked isn't sent at all: `?? false` |
| `.date()` | `time.Time?` | `2026-12-26`, `2026-12-26T14:30`, and the other forms [`time.parse`](stdlib.md#time-dates-durations-and-waiting) reads |
| `.list()` | `List[String]` | Every value with this name: `?tag=a&tag=b`, or `?tag[]=a&tag[]=b` |
| `.sent()` | `Bool` | Whether it was sent, even empty |
| `.required()` | `String!` | The value; missing or empty, `Invalid` with `{name: "required"}` |

There is no function that looks in both the address and the form: a visitor could then put in a link what you expect from a form.

## Filling a type

Reading several values? Say what you want as a type, and it's filled from what was sent:

```
type NewOrder {
  city: String
  pallets: Int = 1
  price: Decimal
  note: String?
  fragile: Bool
  tags: List[String] = []
  day: time.Time?
}

fn store(req: http.Request) -> http.Response! {
  let order: NewOrder = req.validated()         // a form or JSON, by its Content-Type
  store_order(order)
  http.redirect("/orders")
}

type Filters {
  city: String = "Montreal"
  page: Int = 1
}

fn index(req: http.Request) -> http.Response! {
  let f: Filters = req.query_values()            // ?city=Laval&page=2
  ...
}
```

- **An enum whose cases have no fields** takes [its texts](language.md#an-enum-as-text), and nothing else: with `status: Status`, a form with `status=nope` gets `{"status": "must be one of pending, paid, in_transit"}`.
- **Every field that's missing or wrong is in the answer at once**, a 422 like `{"error": "some values are missing or wrong", "fields": {"pallets": "must be a whole number"}}`. To answer something else: `let order: NewOrder = req.validated() catch e { ... }`, where `e.fields` has them.
- A field with a default uses it when nothing was sent; an optional one is none. Anything sent that your type doesn't have is ignored, so nobody can set a field you didn't ask for.
- **In a form or an address, a value left empty counts as not sent**, since browsers send every field of a form. In JSON, `""` is a text like another.
- A `Bool` that a form doesn't send is `false`: that's how browsers send a box left unchecked. (With a default of `true`, add a hidden field with `0`.)
- A type inside a type, and lists of them, are sent with brackets: `address[city]`, `lines[0][sku]`. A wrong one is named `lines.0.sku`.
- **Each row of a list of types needs its number.** `lines[][sku]=a&lines[][boxes]=2` doesn't say which values belong together, so it's refused: `{"lines": "needs a number for each: lines[0]"}`. The numbers only keep a row together: they may have gaps. A list of plain values needs none: `tag[]=a&tag[]=b`, or `tag=a&tag=b`.
- A type may hold itself, as a comment with its replies: `replies[0][replies][0][text]`. At most 16 names inside each other (eight comments); deeper, the field is refused.
- Checks of your own come after, with the same kind of failure: `return Invalid("some values are missing or wrong", {"pallets": "at most 26 fit in a truck"})`.

Fields can be text, numbers, `Bool`, `time.Time`, other types made of those, and lists, Maps and optionals of them.

## Uploaded files

```
fn add_photo(req: http.Request) -> http.Response! {
  let photo = match req.file("photo") {
    some(f) -> f
    none -> return Invalid("send a photo", {"photo": "required"})
  }
  if photo.extension() != "jpg" and photo.extension() != "png" {
    return Invalid("send a picture", {"photo": "must be a JPEG or PNG"})
  }
  let name = photo.store("photos")              // "9f2c...e1.jpg"
  http.text("saved as {name}")
}
```

| | |
|---|---|
| `req.file(name)` | The file in that field, an `http.Upload?` |
| `req.files(name)` | Every file in it (`<input type="file" name="photos[]" multiple>`) |
| `f.data`, `f.size()` | Its `Bytes`, and how many |
| `f.name`, `f.content_type` | What the visitor's browser says it is. They can say anything: don't decide by them. Folders are already taken off the name, letters that aren't UTF-8 become `�`, and a name with nothing left (`..`) is `file` |
| `f.extension()` | What it really is, by its first bytes: `"jpg"`, `"png"`, `"gif"`, `"webp"`, `"avif"`, `"pdf"`, `"zip"`, `"gz"`, `"mp4"`, `"mp3"`, or `""` |
| `f.store(folder)` | Writes it under a name nobody can guess, with the right extension, and gives the name |
| `f.save(path)` | Writes it to exactly this path. Never one made from `f.name` |

A request's body is kept in memory, up to 16 MB, and of a form the first 1,000 fields and files are read (`validated()` refuses one that has more). `http.set_limits(http.Limits(max_body: 100_000_000, max_fields: 5_000))` changes both. All bodies together have a limit as well, [`kept`](server-limits.md#web-servers).

## Cookies

```
http.text("Saved").with_cookie("theme", "dark")                                   // until the browser closes
http.text("Saved").set_cookie(http.Cookie(name: "theme", value: "dark", days: 30))
http.text("Bye").without_cookie("theme")
```

A cookie is safe unless you say otherwise: scripts in the page can't read it (`HttpOnly`), it only travels over HTTPS (`Secure`; browsers take it on `localhost` too, except Safari), and forms on other sites don't send it (`SameSite=Lax`). Its name and value are written with `%` codes, and `req.cookie` reads them back, so nothing in a value can change the cookie. A name that hides a plain letter behind a `%` code isn't read back: `__%48ost-session` is never `__Host-session`, which browsers take only from your own site.

`http.Cookie` has `name`, `value`, `days` and `seconds` (added together; less than 0 removes it), `path` (`"/"`), `domain`, `secure`, `http_only`, and `same_site`: `http.Lax`, `http.Strict` (not even when following a link) or `http.AnySite` (for a page shown inside other sites).

A visitor can change a cookie. Don't put in one something you'd have to believe, like `admin=1`: keep a random code in it, and what it stands for on your side.

## Redirects

`http.redirect("/orders")` sends the browser to another page of your site, with a 303, so it's the way to end a form. It takes only a path: an address of another site stops the request with a clear message, because one taken from a visitor (`?next=https://...`) would send people away with your site's name on the link. For another site on purpose, `http.redirect_away("https://...")`.

## Who is asking

Everything the server can see of a request:

| | |
|---|---|
| `req.method`, `req.path`, `req.query_string`, `req.version` | The first line, in parts. `query_string` is the raw text after the `?` |
| `req.url()` | The whole address, as a [`url.Url`](stdlib.md#url-addresses-and-the-values-in-them): `scheme`, `host`, `port`, `path`, `query_string`, and `.text()` for all of it |
| `req.header(name)`, `req.headers()` | One header, or all of them in the order they came |
| `req.content_type()` | `"application/json"`, without its settings |
| `req.query_names()`, `req.form_names()` | The names that were sent |
| `req.ip()` | The address of who connected |
| `req.secure` | Whether it came over HTTPS to this server |
| `req.tls()` | How that connection is encrypted, and what it says of the visitor's program |

**The `#` part of an address never reaches a server**: browsers keep it. Only JavaScript in the page can send it. `url.parse(text)` reads it from an address you have as text.

**Behind nginx, a load balancer or Cloudflare**, `ip()` is theirs, and `tls()` is none, since they're the ones who connect. They put the visitor's address in a header, like `X-Forwarded-For`. Believe it only when nobody can reach your server around them ([`http.serve_at("127.0.0.1", ...)`](stdlib.md#serving), or a Unix socket with `http.serve_unix`): anyone else can send the same header.

A visitor can write that header too, and most proxies add to what came: `X-Forwarded-For: 1.1.1.1, 203.0.113.7` is what the visitor wrote, and then what your proxy saw. So **count from the right**, one address for each proxy of yours, and never take the first one. The package [`throttle`](https://github.com/binx-packages/throttle#behind-a-proxy) does it: `throttle.address(req, 1)` is the visitor's address behind one proxy. BinX itself believes none of these headers, nor the PROXY protocol: a connection that begins with its line gets a `400`.

**Browsers and bots.** `req.tls()` gives an `http.Tls?`:

```
match req.tls() {
  some(t) -> print("{t.version} {t.server_name} {t.fingerprint}")
  none -> print("plain HTTP")
}
// TLS 1.3 shop.example t13d1516h2_8daaf6152771_e5627efa2ab1
```

`fingerprint` is the connection's [JA4](https://github.com/FoxIO-LLC/ja4): a short text made from what the program says it can do when it connects. The same browser gives the same one, and a bot that only says it's Chrome gives another. It tells which program it is, not who, and it's a clue, not a proof: a careful bot can copy a browser's. Also there: `cipher`, `key_exchange`, `protocol`, and `certificate`, the visitor's own when the server asks for one (`http.serve_tls_clients`).

## Testing

`http.incoming(method, address)` is a request your test makes up, and `.answer` answers it with no network:

```
fn test_a_visitor_adds_an_order() {
  let ask = http.incoming("POST", "/admin/orders").with_header("X-Key", "s3cret")
  let res = routes().answer(ask.with_form({"city": "Laval", "pallets": "4"}))
  assert_eq(res.code, 201)
}
```

`.with_header(name, value)`, `.with_form(fields)` and `.with_body(text, content_type)` complete it.

## A page that describes your API

People who call your API need to know its addresses, what each one takes, and what it gives back. The package [`openapi`](https://github.com/binx-packages/openapi) writes that from your routes and types, in the OpenAPI format that other tools read (Swagger), and shows it as a page. It can also check each request against it before your function runs.

## HTTP/3

HTTP/3 is the newest way for a browser to talk to a server. It helps most where the network is bad: on a phone, on a train, far away. A lost packet holds up only the request it belongs to, and a phone that goes from Wi-Fi to mobile data keeps its connection.

The package [`quic`](https://github.com/binx-packages/quic) adds it to the server you already have, with the same routes:

```
import http
import quic

fn main() -> ! {
  let app = http.routes().get('/menu', menu)

  // HTTPS and HTTP/3, on the same port.
  quic.serve(443, "cert.pem", "key.pem", app.answer)
}
```

- **Browsers find it by themselves.** Their first visit goes over HTTPS, and the answer says that HTTP/3 is here too. A browser that can't use it stays with HTTPS, so nobody is left out.
- **Open the port for UDP too.** HTTP/3 travels over [UDP](stdlib.md#messages-without-a-connection-udp), and many firewalls let only TCP through. If port 443 is closed for UDP, everything works, but over HTTPS.
- **Behind a proxy you may not need it.** Browsers talk to the proxy (nginx, Cloudflare), so that's the one that has to speak HTTP/3.
- **WebSockets stay on HTTPS.** A route that opens one answers 501 over HTTP/3, and browsers use HTTPS for it.
- **It has limits for strangers from the start,** as the web server does: connections for each visitor, sizes, and how long somebody may be slow. [Its README](https://github.com/binx-packages/quic#limits) has each one and how to change it.

## Your own methods on a request

[`extend`](language.md#adding-methods-to-other-types-extend) adds methods to types that aren't yours. In a file `web.bx`:

```
import http

extend http.Request {
  // The key of an API's client: "Authorization: Bearer abc".
  fn bearer_token(self) -> String? {
    let h = self.header("Authorization") ?? ""
    if h.starts_with("Bearer ") {
      return h.slice(7, h.len())
    }
    none
  }
}
```

Every file with `import web` can then write `req.bearer_token()`.

## Not here yet

Sessions, logging in, named routes, validation rules (`min:3`, `email`) and protection against forged forms (CSRF) aren't in BinX itself: they belong to the framework that is [planned](roadmap.md). People who come from Laravel find each of its words, and BinX's, in [the guide for PHP developers](from-php.md#requests-and-routes).
