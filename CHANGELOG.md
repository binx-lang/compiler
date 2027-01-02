# Changelog

What changed in BinX, newest version first: what's new, what was repaired, and what to write instead when a feature changed. Every item links to what it is, in the docs.

## 0.1.1 (January 2027)

Two packages can have the same name, small versions install themselves, and more than 200 mistakes are gone, most of them found by looking for them on purpose. Nearly every one left a test behind, so that it doesn't come back.

**If you have 0.1.0, please update**: `binx self-update`. These are the reasons that matter most:

- **Packages**: a package you install could turn off some of BinX's checks without asking you, through a mark. Now it needs your yes in `binx.json`. And `binx.lock` covers every file of a package.
- **SQLite**: `delete ... where price * qty is not {total}`, with a `Decimal`, took every row, and so did a few other ways to write such a calculation. A failed transaction could stay open, and what was saved after it was lost.
- **Wrong answers without a message**: `roles.filter(can_delete)` could keep everybody, when `can_delete` is one `match` and the program also calls it with a case written in the code, `can_delete(Admin)`. `map` and `sort_by` too. And a loop in an arm of a `match` could use another variable of the same name.
- **Servers**: a full one didn't hear that it should stop, and closing a WebSocket at an unlucky moment could end the program.

And what's new:

- **Two packages with the same name** work together, and `binx install` gets what `binx.json` lists.
- **Small versions install themselves** from now on, a day after they come out. `BINX_NO_AUTO_UPDATE=1` turns that off.
- **`b`** is a short name for `binx`.
- **SQL that is checked when it compiles** reads much more, and refuses fewer right queries.
- **Some small programs with loops** took from 13 seconds to two minutes to build. They take a moment now.

Your programs build as they are, except where one relied on something that was wrong in silence: that's an error with its explanation now. `binx.lock` renews itself on the next build. If you use `binx protoc`, run it once more.

### Everything that changed

#### New

- **Small new versions install themselves** ([docs](docs/cli.md#small-versions-install-themselves)): when only the last number changes, a day after its files came out, and the next command says so. They come over an encrypted connection only, and wait for their checks where nobody else can reach them. `BINX_NO_AUTO_UPDATE=1` turns it off. The line that says there's a newer version is red now, from the moment it's found, and `binx self-update` installs it at once.
- **Two packages with the same name work together** ([docs](docs/packages.md#packages-with-the-same-name)): `binx add` calls the second one `rui_payments`, after its owner, and says so. They were refused, and so was a package called like a standard module. What one is allowed never counts for the other.
- **`binx install`** ([docs](docs/packages.md#changing-binxjson-by-hand-binx-install)) gets what `binx.json` lists, after you changed it by hand or on a new computer.
- **`b` is a short name for `binx`** ([docs](docs/getting-started.md#installing)): `b run app.bx`. The installer leaves it out when your computer has a `b` already.
- **`binx top` says `50% IN`**, beside `95% IN` and `99% IN` ([docs](docs/cli.md#binx-top)). It was `HALF IN`.

#### The language

- **A function that is one `match`, given to `filter`, `map` or `sort_by`**, runs the arm of each item. When the program also called it with a case written in the code (`name(Green)`), the arms of the other cases were gone from the loop: wrong answers, or a memory error.
- **A loop in an arm of a `match` uses the arm's own name.** When the function had a `let` with the same name further up, and the `match` stood inside a calculation or an argument, the loop used that one: wrong numbers, without a message.
- **Every read in a list is checked again** in a loop that goes through a file or a message by fixed steps (`while at + 20 <= b.len()`). That loop proves where it is in `b`; another list read at the same place lost its check too, and could give what lies behind it in memory.
- **A loop inside `for f in Self.fields`** ran the last field's code for every field: wrong sums, and lists read as lists of another kind. A name given again to something else inside that loop is now a mistake that the compiler names ([docs](docs/attributes.md)).
- **Two functions whose names differ only in where an underscore stands**, `cart._size` and `cart_.size`, were one, and a call of one ran the other.
- **In `g[xs[k]].push(f())` the index `xs[k]` is worked out first**, also when it stops the program: `f()` ran before that.
- **`Self.rate ?? 0.2` of a mark's `Decimal?`** is a Decimal. It was a Float, with a Float's mistakes in the last digits.
- **Rows fill a type that has another in it** (`Page[Int]`): the compiler stopped in the middle.
- **On ARM processors, `-(x.multiply_add(y, z))` in a loop** gives -0.0 where the sum is exactly 0. It gave 0.0, so 1 divided by it was the wrong infinity, and `math.atan2` of it an angle with the wrong sign.
- **In a mark's function**, a name that only some of the fields need is no longer "never used".
- **A list of a type where a list of its interface that may be missing is expected** (`List[Shape]?`) works. It didn't compile.
- **A method called `let`** is a method like any other. It was taken for a constant: called once, without what it was given, and sometimes that read memory that wasn't its own.
- **`@unchecked` beside a small function that checks** builds: a loop with a product in both stopped the compiler.
- **A function's last value can be what `return` can give**: a named channel, a function that can't fail where one that may is wanted, a list of failures or of functions. And `let scores: List[Int?] = [3, 5]` is right.
- **A block can begin with a `let` of its own variable's name** in every loop, `select` and `match`: `for i, x in list { let x = x + 1`.
- **`[[1, 2], [none]]` is right where a `List[List[Int?]]` goes**, and so is `{"q": [1, 2]}` in a `Map[String, List[Int?]]`.
- **A few small functions with loops that call each other build in seconds.** 41 lines took over two minutes and a gigabyte: a loop is written more than once, fast and with its checks, and what it calls was copied into every one of them. What one function takes in has a limit now.
- **Three short loops inside each other build in a tenth of a second.** Some took 13 to 33 seconds, and the program ran slower for it.

#### Security and packages

- **A package can't turn checks off without your yes, wherever it writes that** ([docs](docs/packages.md#safety)). `@unchecked` above a function of a mark wasn't seen: no `allow_unchecked` was asked for, and that function could read memory outside its list. If you use packages with marks from people you don't know, this is the reason to update.
- **A permission stays with the package you gave it to.** When another one with its name came later, it got what the first was allowed, and nobody was asked. `binx.lock` notes the address now ([docs](docs/packages.md#packages-with-the-same-name)).
- **Security: `binx.lock` covers every file of a package** ([docs](docs/packages.md#binxlock)): its code in all its folders, its tests, its README. Before, only the code beside its `binx.json`, in `c/` and in the folders it uses as packages counted, so a change to `parts/send.bx` in the download cache or in `vendor/` went unnoticed. A `binx.lock` written by 0.1.0 renews itself on the next build, which downloads your packages once more: commit it. Both versions read the renewed one. With a `vendor/` folder, run `binx vendor` once.
- **A key listed under `"signers"` counts however the package is written** ([docs](docs/packages.md#signed-packages)): with `https://`, with `.git`, or in capitals. It counted for nothing, without a word. Its short name stops the build now, and an address that the program doesn't use is a warning; also in `"replace"`.
- **`"permissions"` by a package's address** works also while `"replace"` takes it from a folder.
- **A proxy at an `https://` address is refused** ([docs](docs/http-client.md)): your password for it, and plain requests, went out unencrypted. And an address with a password in it is refused without repeating the password in the message.
- **A mistake in `SSL_CERT_FILE` or `SSL_CERT_DIR`** ([docs](docs/stdlib.md#tls-encrypted-connections)) is an error that names it. The system's authorities were trusted instead, and nobody said so.
- **A negative number right after a `-` in SQL that isn't given its values apart**, `db.run("... age > 30 -{n} and owner = 7")`, began a comment, and the rest of the line was gone: everybody's rows went. And a `Decimal` in `db.run` keeps its digits in SQLite ([docs](docs/sqlite.md)).
- **Security: a cookie whose name hides a letter behind a `%` code** isn't read as another one. `__%48ost-id` stood for `__Host-id`, which only the site itself may set.
- **Security: `binx.behaviour` sees through `..`** in a path that begins in the program's temporary folder and leads out of it.
- **Folders that `binx.behaviour` doesn't list** aren't made on the way to one that it does (`other/../storage/new`), and a `/` or `/.` after a link counts as the folder behind it.
- **Traps** ([docs](docs/security-guide.md#8-set-traps)): removing the folder that a fake file is in counts.
- **`"strict_network": ["[::1]8080"]`**, without the `:`, is refused. It allowed every port.
- **`net.is_public`** says no to `012.0.0.1` and `02606:4700::1` on macOS too: other programs read them as other addresses.
- **Critical mode** ([docs](docs/critical-mode.md)): `os.exit` inside a closure of `main` is refused too. Another process could end the program with it.
- **A host with a zero byte in it, or longer than a name can be**, leads nowhere. Its beginning was used: `127.0.0.1\0.example.com` connected to this computer, past a check of its ending.
- **`tls.upgrade` refuses a host with a zero byte**, as `tls.connect` does: the certificate was checked for the part before it.
- **A made-up number in place of a SQLite connection** is refused. One of them read memory in front of the table of connections.
- **A number that BinX never gave is refused**, in `tls.Conn`, `sim.Node`, `process.Landmark` and `command.collect`: it was used as a place in memory, or as the number of a file. `sim.test()` can be asked and set before there is any other node, which crashed.

#### Web servers, requests and TLS

- **A full server hears that it should stop.** It waited for a place to come free first ([docs](docs/server-limits.md#web-servers)). Three ways to keep a place on a full server are closed: a request's head letter by letter, an upload of which nothing comes, and waiting for the next request where that has no limit.
- **A streamed answer that other processes write too** ([docs](docs/stdlib.md)): their parts are never mixed, and who still writes after its end gets `false`. Those bytes went in front of the connection's next answer, which behind a proxy can be another visitor's. A writer that is stopped in the middle of a part ends the connection.
- **WebSockets: a process stopped in the middle of a message** closes the connection: nothing could be sent any more, and `is_open()` said true. **Who is thrown out by another process is out**: after `close_with`, what the visitor still says isn't heard, and the connection closes when no goodbye comes back within `write_within`.
- **WebSockets: closing a connection while another process receives on it** could end the whole program, when the visitor kept talking: both took what arrived from the same memory. One process at a time does now, and a second one that calls `receive()` meanwhile gets a `Conflict`.
- **WebSockets: processes that send on the same connection take turns** ([docs](docs/stdlib.md#websocket-settings)). One that sent without a pause, to a listener slower than it, kept everybody else waiting until the connection was closed, and the server's own pings too. What one process sends arrives in its order, also when it uses `send_to_all` and `send` in turn, and nothing goes out after the goodbye.
- **Who is stopped in the middle of writing** on a WebSocket or a streamed answer no longer leaves the other side waiting for the rest: the connection ends at once.
- **A WebSocket message that waited past `write_within`** closes the connection, as [the docs](docs/stdlib.md) say, and a client that asks for a window size gets its answer.
- **Every request sent ahead gets its answer** ([docs](docs/web.md)). Somebody who sends several requests without waiting for the answers lost those that were ready, when a later one stopped its process or left the server.
- **The lines after a request's last chunk** must be header lines, each with a whole line end. With a line feed alone, a proxy in front could see two requests where this server saw one. The HTTP client refuses such an answer too.
- **A limit on what requests may keep in memory**, set after there was none, counts from what is in use. It let in more, by as much as had been sent before.
- **Forms that fill a type** ([docs](docs/web.md)): rows sent without a number (`lines[][sku]=a`) are refused and named; they were skipped without a word, and an order was saved with no lines. A type that holds itself (a comment with its replies) and a list of `T?` can be filled from a form, as from JSON. A space after a `boundary` no longer makes the whole form read as empty.
- **Forms**: a Map sent without names (`rates=5`), or a list sent in two ways at once, is refused and named. They were dropped without a word.
- **A form with more parts than `max_fields`** is refused also when it's read straight into a type (`validated()`).
- **Routes made with `.in_order()` keep their order in a `.group`** ([docs](docs/web.md)). They lost it, and another function answered.
- **`req.query_names()`** of thousands of names is quick.
- **A streamed answer hears that its visitor left** ([docs](docs/stdlib.md)) also when the visitor sent something more before leaving. `alive()` stayed true for ever, and each one kept a place.
- **A server whose answer isn't text** where a number belongs (`HTTP/1.1 99é`), and a form with too many fields whose first byte isn't text, stopped the process that read them, also with a `catch`. They are failures, as every other broken answer.
- **An answer in tiny chunks** takes no more memory than one in large ones. It took forty times its size, past what `max_size` is there for.
- **A download that is stopped just when it's whole** leaves no `.part` file.
- **Downloads to the same path at the same moment** each have their own temporary file. They could fail, or give a mix of both.
- **`http.sink` keeps the permissions of the file it replaces** ([docs](docs/http-client.md#large-downloads)): a file that only you could read could be read by everybody afterwards.
- **A request to a server never goes twice after `each_part` has given its first pieces.** When the function that takes them failed with "closed", the request went again, and the pieces came twice.
- **An answer in chunks with more bytes after its end**: the HTTP client no longer uses that connection again. The next request could have taken them for the beginning of its own answer.
- **`Authorization` and cookies follow a redirect** between `https://a.example` and `https://a.example:443`, which are the same place.
- **`base_url` with an address in the query** (`/check?url=https://...`): the base goes before it.
- **TLS starts again after a first failure**, as when every file that the program may have was open just then. It stayed off until the program ended. `tls.serve_with` with limits that can't be leaves the port free.
- **A TLS listener can close while clients come in** ([docs](docs/stdlib.md#tls-encrypted-connections)). At an unlucky moment its certificate was used after it was freed, and the whole program crashed.
- **The certificates of a TLS connection go with its process** ([docs](docs/concurrency.md)): a client's with authorities, a certificate or protocols of its own, and a server's. They stayed in memory when the process crashed, was stopped or forgot to close, up to half a megabyte each time.
- **`tls.Conn.write_some` sends nothing twice** when the caller goes on with a slice of what is left.

#### Databases

- **A `Decimal` beside a calculation in SQLite** is a number also in parentheses, after `is not`, in `case ... when`, in front of `in (select ...)` and in pairs. `delete ... where price * qty is not {d}` took every row.
- **A `Decimal` in a calculation in SQLite** keeps its cents ([docs](docs/databases.md)): `amount > {budget} / 4` with a budget of `10.00` compared with 2, not 2.5. And it's a number in a list of pairs, beside `case ... end`, `over w`, `(select {a})` and `values` too: there it was equal to nothing.
- **A `Decimal` that a SQLite query first gives a name to**, `from orders, (select {limit} as v) x`, is a number beside a calculation. `delete ... where price * qty < x.v` took every row.
- **A failed transaction never stays open** ([docs](docs/sqlite.md#transactions)). When a process that helped with it read for longer than `busy_timeout`, the rollback gave up without a word, and what was saved afterwards was lost with it. It's undone now, whoever still reads.
- **A SQLite connection that several processes share: a large result is read in peace** ([docs](docs/sqlite.md#transactions)). Its rows come in blocks, and what others ran between two of them was one with the statement: 20,000 rows that were told "saved" were undone with another process's transaction, rows of others were undone with a time limit, and a query gave values that were never saved. The others now wait for the last block, up to `busy_timeout`.
- **Each process hears about its own SQLite statement.** On a shared connection, a failure could come with another process's message, or as another kind, a query with a comment after it could fail when another's failed, and `run` could give another's number of rows.
- **A SQLite database that a process opened is closed with it** ([docs](docs/sqlite.md#opening-a-database)), when it crashes, is stopped or forgets to, also in the middle of `backup_to`. It stayed open, two files each time. The same for a statement from `prepare`: one that nobody released kept its database open, also after `close()`, and a pool went over its size. So a statement used after its connection was closed now fails with `Unavailable`.
- **Copying a SQLite database's file with `fs` while the program has it open** ([docs](docs/sqlite.md)) took the database's locks away: another program could then write at the same moment, and what one of them wrote was lost.
- **A locked SQLite database no longer holds up its whole pool** ([docs](docs/sqlite.md)). The pool itself waited for the lock to open one more connection, for each who asked in turn: the sixth one with a limit of 0.3 seconds was told after 10. A path that is empty before its settings is refused, and so is a backup to a `file:` name that would be in memory: both looked done, and nothing was kept.
- **SQLite pools**: `savepoint`, `commit` and the like on the pool itself are refused, as `begin` was: they said "ok" and did nothing. With `pool_timeout=0`, a statement's own time limit counts while it waits for a connection. A folder called like a setting (`file:mode=ro/shop.db`) is a folder. And writing to an open database's file no longer keeps one more file open each time.
- **"Couldn't open the file" is no longer "there's no such row"** ([docs](docs/sqlite.md#failures)): a database or a pool that is open and can't open a file it needs, because the program has too many open, fails with `Unavailable`. It was `NotFound`, which `db.one` into an optional gives as `none`. `time.zone` does the same when the computer's zone files can't be read.
- **Who stops waiting for a shared SQLite connection leaves the line**, and the next one doesn't wait behind nobody.
- **With `busy_timeout=0`**, a SQLite statement that finds the database locked says so, and not that it took longer than 0 ms.
- **A comment in front of `commit`** in a SQLite transaction: what came after it was told that nothing was saved, when it was.
- **`db.insert`** gives 0 when only a trigger added a row. It gave the number of an older row, somebody else's.
- **The SQL check knows when a column can't be empty** ([docs](docs/databases.md#sql-checked-when-it-compiles)): conditions joined with `and`, `or` and `not`, joins, `union` and groups are followed as the database does. Some columns that could be empty were taken for never empty, and right queries were refused. Migrations that rename a table with its schema, or a table in two schemas, are understood.
- **SQL that is checked when it compiles**: right queries aren't refused any more for a column called `period`, `exclude` or `key`, a `primary key (id desc)`, a computed column, a backtick in a comment of a migration, `rowid`, a name with capitals, or a value after `is distinct from` and in `order by city = {city} desc`.
- **The SQL check** accepts an optional value for a key that SQLite or MySQL numbers by itself, and MySQL's `convert(age, char)`. In SQLite it refuses a written `null` for a column that can't have one.
- **Migrations that were read wrongly** ([docs](docs/databases.md)): a column called `key` or `index` that is renamed or dropped, names in `[brackets]`, `alter view`, `alter foreign table`, `select ... into`. Right queries were refused after them.
- **SQL that is checked when it compiles** ([docs](docs/databases.md)): a column that the `where` leaves no empty ones of (`where email = {email}`) isn't "can be empty" any more. Views as `mysqldump` writes them, `modify` of a key, `rename orders`, marks with an option (`-- migrate:down transaction:false`), sequences, and tables of another schema (`drop table legacy.orders` took `orders` away) are read as the database does.
- **SQL that is checked when it compiles** ([docs](docs/databases.md)) reads joins that share a column (`using`, `natural`), `except`, `intersect`, `rollup`, totals beside columns and `returning` as the databases do. Right queries were refused, and a few that can give NULL passed.

#### Processes, files and time

- **Processes that share a memory limit have it all the time.** While one of them was being stopped for going over, the others had no limit: in a group of 20 MB, one took 134 MB.
- **A memory limit counts what a process holds**, not the room that a loop over a big range made before it began.
- **Channels that hold channels never end the program** ([docs](docs/memory.md)). While BinX looked whether a dead loop of them was left, another process could take one out and let go of it, and the search still touched it: macOS ended the program without a word, and on Linux it could have changed other memory.
- **A message and a time limit at the same moment** ([docs](docs/concurrency.md)): when a message came just as `receive_within`'s time ran out, that process's next wait could end at once. If that was a `receive()`, another process could later wait for ever beside its message. So too after `send_within` and `wait_within`. It took millions of messages to see it once.
- **A text larger than the computer's memory** made with `replace` or `join` stops its own process, as with `repeat`. It ended the whole program.
- **A child of a supervisor that can't be started again** stops the supervisor and says why, where it was given up without a word.
- **Jobs that ask for `os.signals()` and end** give their place back: after 32 of them, no web server could start.
- **Many files open at once**: a C library, a listener and `os.signals()` say that no more files can be opened, and work again afterwards. A web server whose place was taken like that kept its port and never answered.
- **A program started with `command`** is heard to end whatever else this program does with its children: one that ignored them made `run()` wait for ever, past its time limit.
- **A process that is stopped just as `command.run` or `start` starts a program** takes the program with it ([docs](docs/stdlib.md#command-run-other-programs)). It went on with nobody waiting for it, and its files stayed open.
- **A landmark's alarms come in order** ([docs](docs/stuck-work.md)): `Moving` could be told before the `Stuck` it ends.
- **A landmark's watcher ends with the process that made it** ([docs](docs/stuck-work.md)), also when the landmark still had time: a thousand jobs with a landmark of an hour left a thousand processes.
- **Crashes at the same moment** each write their message in one piece.
- **A disk that gets full in the middle of a large piece**: the rest is kept and written later, or `close` fails. The piece counted as refused though a part of it was in the file.
- **A full disk**: a download or an uploaded file that doesn't fit leaves nothing behind, and a gzip whose end couldn't be written says so each time.
- **Files**: `fs.lines` of a file that isn't text, or that can't be read to its end, leaves nothing open; a file that one process begins to write and another closes keeps none of its memory; what `fs.sync` says when it fails ends with the path, and no longer goes on with other text of the program.
- **`fs.temp_dir()` leaves nothing behind** when it holds a folder that can't be written, or when a tool is still writing in it after your program was killed. `fs.remove_all` removes what it can, and then says what it couldn't.
- **A temporary folder goes with its program** also when the program's file was replaced while it ran, as an update does.
- **A server on a unix socket** whose queue was full was taken for a dead one: the next server to start took its socket away.
- **A UDP failure** is always the process's own. At an unlucky moment it had the kind of another process's.
- **`next(time.Sunday)`** and the like, in the hour that comes twice, on a clock that goes back over midnight, always give a later moment.
- **`add_days(0)`**, and no months or years, give the same moment also in the second time of an hour that comes twice.
- **`relative_to` of a later moment** counts days and months in its own time zone: a day with a clock change could be "23 hours from now".
- **`TZ` with the path of a zone's file**, and `UTC0`, are understood.
- **A damaged deflate or gzip with codes left over** is refused, as everywhere else.
- **A gzip file with a flag that means nothing yet** is refused, as its format asks.
- **In tests with simulated machines**, capitals don't count in a machine's name, as in every host's name.
- **`io.ask_secret` between keys** leaves the keys as they were: Ctrl+C after it ended the program. F1 to F5 are understood on a Linux console.
- **Smaller ones**: permissions of 22 digits or more are refused by `fs.set_permissions`, which stopped the process; `HTTP://` in capitals is understood in a proxy's address; `file_descriptor()` writes default numbers as Google's protoc does (`1e+22`); a WebSocket connects when 100 or 103 comes before the answer; zeros at the end of a Decimal's text take no room; a `url.Url` made by hand without a port is written without one; `sort_with` no longer takes your own `len` for the built-in one.
- **Small ones**: a JSON time with a fraction right after its minutes is refused (`14:30.5` was half a second); `process.limit_memory` takes 8 GB and more in bytes; a read near the largest `Int` names its line; a TLS connection that is cut off in its greeting says so in words; a simulated machine may crash in the middle of TLS.
- **Small ones of the last days**: `env.get` and `env.set` take names of any length; `io.pretend` understands lines that end as on Windows; `start_of_hour` and `truncate` stay in the second time of an hour also where clocks go back by half an hour; a key with an impossible number in its code is simply that key; `x.multiply_add(y, z) * -1.0` in a loop gives -0.0 on ARM processors; `http.respond_to` passes over an empty line first; and a certificate's file that can't be read says why.

#### Tools

- **A test that ends the program with `os.exit(0)` fails** ([docs](docs/testing.md#writing-tests)): it counted as passed, and the checks after it never ran.
- **Seeded tests**: SQLite's turns and the `Date` of an answer follow the seed's clock, and a simulated machine can be restarted while it starts.
- **`binx repl`** takes an `interface`, an `extend`, a `private fn` and marks, and no longer waits for more after a bracket inside a text inside braces.
- **`binx repl`**: `:quit` and the other commands work also in the middle of an unfinished line, which is dropped.
- **`binx check --fix`** removes dead code also when it has `xs[n + 1] = 3` or `for i, x in xs` in it.
- **`binx check --fix` leaves what does something**: a line that passes a failure up, or that puts a number in a `Byte`, was taken away as if nobody used it.
- **`binx upgrade --fix`** renames `q.where` given as a value, and `Query.select(4)`, as what they are. The first could become another function with that name.
- **The editor keeps the errors of every module of a folder**: looking at one took away what it had said of another. And a module that `main.bx` doesn't use yet is checked also while `main.bx` has an error.
- **Editors**: opening a file checks every open program it belongs to.
- **`binx top` answers again** after a moment in which every file that the program may have was open. Somebody who looks and never reads holds up the next one for ten seconds at most.
- **`binx self-update`** ends whatever a new version started during its trial run, instead of waiting for it.
- **`binx guard`** ends with 128 and the signal's number when the program was ended by one, as a shell does ([docs](docs/cli.md#binx-guard)). It ended with 0 or 1.
- **`binx mcp`** answers several requests in one message, says which version of the protocol it speaks, and gives back large request numbers as they came.
- **`binx sbom`** writes a license as an id only when it's one that the standard knows, and by its name otherwise: tools refused the whole file.
- **`binx sbom`** writes two licenses (`MIT OR Apache-2.0`), or one that isn't in the list, where the format has them.
- **Protobuf** ([docs](docs/protobuf.md#reading-messages)): a message with many unknown fields, or a field sent in many parts, is read in a time that grows with its size, and not with the square of it: 800 KB could take 5 seconds. A number that a proto2 enum in a `oneof` doesn't list no longer throws away what was set there. A type can begin with a dot (`.shop.Money`), and a message can be called `Invalid`. Run `binx protoc` again to get this in your code.
- **Protobuf** ([docs](docs/protobuf.md)): methods called `Print`, `Select` or `C`, a message called `Failed`, and a default of `-nan` give code that compiles.
- **Protobuf** ([docs](docs/protobuf.md)) refuses what Google's protoc refuses: `reserved` numbers and names, a name used twice, a default that doesn't fit. A default written `010` or `0x10` is read right, one too large for a `float` no longer stops `binx protoc`, a `oneof` around another field is written in the order of its numbers, and messages called `Byte`, `data` or `print` give code that compiles.

## 0.1.0 (January 2027)

The first version. You can install it and build with it today, and more versions are on the way: from the next one on, this page lists what changed.

BinX is a language that's a pleasure to write, with the power to run millions of processes in very little memory. The compiler, the standard library, the tests, the formatter and the editor's help are one file, for Macs with Apple Silicon and for Linux on ARM64 and x86-64. [Getting started](docs/getting-started.md) takes you to a first program.

BinX is still in development: some features may change before 1.0. When one does, this page says so, and what to write instead ([what to expect](docs/stability.md)).
