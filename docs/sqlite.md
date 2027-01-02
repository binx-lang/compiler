# SQLite

SQLite is a whole SQL database in one file, with no server to run. It's the most widely deployed database in the world: in every phone, browser and Mac. BinX has it built in, as the `sqlite` module: SQLite 3.55.0, compiled into your program only when you use it (about 1.5 MB). There's nothing to install.

Use it for a program's own data (settings, a cache, a queue, an app on one machine), for tests that need a real database, and for websites with modest traffic: SQLite handles thousands of reads per second and one writer at a time. When many servers must share one database, use [PostgreSQL](https://github.com/binx-packages/postgres) or [MySQL](https://github.com/binx-packages/mysql).

```binx
import sqlite

fn main() -> ! {
  let db = sqlite.open("shop.db")
  db.run("""
    create table if not exists orders (
      id integer primary key,
      city text not null,
      cents integer not null,
      at text default (datetime('now'))
    )
    """)

  let city = "Montréal"
  let id = db.insert("insert into orders (city, cents) values ({city}, {1295})")
  print("order {id}")

  let sales: List[Sale] = db.query("select * from orders where cents > {500} order by id")
  for s in sales {
    print("{s.city}: {s.cents} cents")
  }
}

type Sale {
  id: Int
  city: String
  cents: Int
}
```

Rows fill your own types, and a `{value}` in the SQL is sent apart from it. How that works, and how the SQL is checked when it compiles, is the same for every database: see [Databases](databases.md). This page is what's special to SQLite.


## Opening a database

| Call | Gives |
|---|---|
| `sqlite.open(path) -> Conn!` | One connection. The file is created if it doesn't exist. |
| `sqlite.pool(path, size) -> Conn!` | Up to `size` connections, shared by every process (see [pools](#pools-many-processes-one-database)). |
| `sqlite.version() -> String` | The SQLite version, like `3.55.0`. |

The path is a file (`shop.db`, `/var/lib/shop/shop.db`), or `:memory:` for a database that lives in memory and disappears when the connection closes. Settings go after a `?`:

```binx
sqlite.open("shop.db?mode=ro")
sqlite.open("shop.db?busy_timeout=10000&timeout=2000")
sqlite.open(":memory:")
```

| Setting | Values | Default | What it does |
|---|---|---|---|
| `mode` | `ro`, `rw`, `rwc` | `rwc` | Read only, read and write, or read, write and create the file. |
| `busy_timeout` | milliseconds | `5000` | How long to wait for a lock another connection holds before failing with `Unavailable`. Only the process that asked waits: the others go on. |
| `pool_timeout` | milliseconds | `30000` | In a [pool](#pools-many-processes-one-database): how long to wait for a free connection before failing with `Unavailable`. Without a limit, a few slow queries would leave every later request waiting for ever. A shorter `timeout` counts here too; `0` waits without end. |
| `timeout` | milliseconds, `0` for none | `0` | Stops any statement that runs longer (see [time limits](#time-limits-and-cancelling)). |
| `statement_cache` | `0` to `10000` | `100` | How many queries a connection remembers, so that running one again doesn't prepare it again. `0`: none. |
| `foreign_keys` | `true`, `false` | `true` | Checks `references`. SQLite's own default is off: BinX turns it on. |
| `journal_mode` | `wal`, `delete`, `truncate`, `persist`, `memory`, `off` | `wal` | `wal` lets readers keep reading while one connection writes. |
| `synchronous` | `off`, `normal`, `full`, `extra` | `normal` | How often SQLite waits for the disk. `normal` with `wal` is safe against a crash of the program; `full` also against a power cut. |

A setting that doesn't exist, or a value it doesn't take, fails with `Invalid` and says what's allowed. SQLite's own `file:` addresses also work, as SQLite reads them (`file:shop.db?mode=ro&cache=private`).

Close a connection with `db.close()` when you're done with it. One that a process opened and forgot is closed when that process ends, crashes or is stopped, as a file is ([what goes with a process](concurrency.md#crashes-stay-inside-their-process)). It stays open when others have it: a process that crashes takes it along only if it opened it and was also the last to use it, and one that ends normally only if it never gave it to another process.

**`mode=ro` only reads, whatever the SQL says.** Writing fails with `Forbidden`, and so do `attach`, which could open another file to write in, and `vacuum into`, which makes one. Use it for reports, and wherever SQL comes from somebody else.


## Running SQL

Values go as a `{value}` in the SQL, or as `?` with a list, and are passed separately: SQLite never reads them as SQL, so a name like `Robert'); drop table orders;--` is only a name. Never build SQL by joining text with values.

| Method | Gives |
|---|---|
| `db.query(sql, values) -> List[Row]!` | Every row. |
| `db.one(sql, values) -> Row!` | The only row: `NotFound` when there's none, `Conflict` when there are more. |
| `db.exec(sql, values) -> Int!` | How many rows an UPDATE, DELETE or INSERT changed; 0 for a statement that changes none, like `create index`. |
| `db.insert(sql, values) -> Int!` | The rowid (the `integer primary key`) an INSERT made; 0 when it added no row, as `insert or ignore` may. |
| `db.run(sql) -> Int!` | Several statements separated by `;`, without values: creating tables, migrations. (A number in braces is written into the SQL as it is, a `Decimal` in quotes, which keeps its digits. For values, use `exec`.) Gives how many rows the last one changed. |
| `db.execute(sql, values) -> Outcome!` | All three at once: `.rows`, `.affected`, `.insert_id`. |

You can leave out `values` when they are in the SQL: `db.exec("update orders set cents = {cents} where id = {id}")`. Each then goes with its own type.

Written apart, `values` is a `List[String?]`: `none` is NULL, and SQLite converts text to the column's type (`"1295"` into an `integer` column is stored as the number 1295). To pass a value with its exact type, use the `_with` version of each method (`query_with`, `one_with`, `exec_with`, `insert_with`) with a `List[sqlite.Value]`:

```binx
db.exec_with("insert into photos (city, size, image) values (?, ?, ?)", [
  sqlite.text("Québec"),
  sqlite.integer(204_800),
  sqlite.blob(image_bytes),
])
```

| Value | SQLite type |
|---|---|
| `sqlite.null_value()` | NULL |
| `sqlite.integer(n)` | INTEGER (64 bits) |
| `sqlite.real(x)` | REAL (a 64-bit float) |
| `sqlite.text(s)` | TEXT (UTF-8) |
| `sqlite.blob(b)` | BLOB (bytes) |

One call runs one statement. SQL with two statements (`select 1; select 2`) fails with `Invalid`, so a value that sneaks a second statement in can't run it. Use `run` for several. SQL with a zero byte (`"\0"`), where SQLite would stop reading without a word, fails with `Invalid` too, in `run` as well; a text or bytes given for a `?` may have some.


## Reading rows

The easiest way is [a type of yours](databases.md#rows-that-fill-a-type): `let sales: List[Sale] = db.query(...)`. To read a row yourself, ask for each column by its name. Every reader gives `none` for NULL:

| Method | Gives |
|---|---|
| `row.string(name) -> String?` | Any column as text. Bytes that aren't UTF-8 stop the program, even in a TEXT column (see below). |
| `row.int(name) -> Int?` | A whole number (also from `2.0` or the text `"7"`). |
| `row.float(name) -> Float?` | A number. |
| `row.decimal(name) -> Decimal?` | An exact decimal: store money as text (`"12.50"`) or as integer cents, never as REAL. |
| `row.bool(name) -> Bool?` | SQLite has no booleans: `0` is false and `1` is true. |
| `row.bytes(name) -> Bytes?` | A BLOB as stored; text as its UTF-8 bytes. |
| `row.timestamp(name) -> time.Time?` | A moment in UTC, from the text SQLite's date functions write (`2026-12-20 14:30:00`, `2026-12-20`, ISO 8601) or from seconds since 1970 (`unixepoch()`; not milliseconds). |
| `row.value(name) -> sqlite.Value` | The column exactly as SQLite stored it: `match` on `Null`, `Integer(n)`, `Real(x)`, `Text(s)`, `Blob(b)`. |
| `row.columns_of() -> List[String]` | The names of the columns, in order. |

Reading a column as something it doesn't hold (`row.int("city")` on `Laval`), or a column that isn't in the row, is a bug in the program, not something to recover from: the program stops with a message that names the column and what it holds, like `sqlite: column "city" holds Laval, not a whole number`.

SQLite doesn't check that a TEXT is UTF-8, so another program can have written one that isn't (`Montréal` in Latin-1). `row.string` then stops the program (`sqlite: column "city" holds bytes that aren't UTF-8 text, not text (read it with bytes)`) instead of giving you something that isn't what is stored. When a database may hold such text, read it with `row.bytes(name)`, or look first: `row.value(name)` is a `Blob` with its bytes.


## Failures

Every failure comes back as its [kind](language.md#kinds-of-failure-notfound-invalid-), with SQLite's message and its result code in `e.fields["code"]`. Your code can react to the kind without knowing SQLite's codes:

| Kind | When |
|---|---|
| `Conflict` | A UNIQUE, PRIMARY KEY or FOREIGN KEY constraint. |
| `Invalid` | A NOT NULL or CHECK constraint, a value of the wrong type for the column, SQL that's wrong (`near "selct": syntax error`), a table that doesn't exist, the wrong number of values. |
| `NotFound` | The file doesn't exist (with `mode=rw` or `ro`), its folder doesn't, or the program has no permission to open it; `one` found no row. All but the last only while you open it. |
| `Forbidden` | Writing to a read-only database. |
| `Unavailable` | Another connection keeps the database locked (after `busy_timeout`; a later try may do), the disk is full, the connection was closed, a file that an open database needs can't be opened (too many are open, say), or a statement passed its time limit (`e.fields["timeout"]` is `"yes"`). |
| `Failed` | Anything else, like a file that isn't a database. |

```binx
match db.exec("insert into users (email) values (?)", [email]) {
  ok -> print("welcome")
  err(e) -> match e.kind {
    Conflict -> print("{email} already has an account")
    _ -> return e
  }
}
```


## Transactions

`transaction` runs a function in a transaction: it commits if the function succeeds, and rolls back if it fails, passing the failure on unchanged. A process that crashes inside it has it rolled back too.

**A transaction is of the process that began it**, also on one connection that several processes share: what the others run on that connection waits until it ends, up to `busy_timeout`, and then fails with `Unavailable`. Otherwise their rows would be part of your transaction, and a rollback would take them away after they were told "saved". A process that helps with the transaction gets its `tx`:

```
let lines = ["latte", "croissant"]
let done: Channel[Bool] = channel()
db.transaction(fn(tx) -> ! {
  tx.exec("insert into orders (city) values ({city})")
  spawn save_lines(tx, lines, done)    // part of it: it has `tx`
  let _ = done.receive()
})
```

**The rows of a large result are for one process at a time too.** They come in blocks of about a thousand, and until the last one the statement is still running. So what other processes run on that connection waits for it, in turns, up to `busy_timeout`; then it fails with `Unavailable`. They wait without keeping a core busy, and go on as well when the process that was reading is stopped or crashes. A process never waits for itself: a query for each row of another one is fine.

With [`sqlite.pool`](#pools-many-processes-one-database) each process has a connection of its own, and only writes wait for each other. Use one when several processes read many rows.

```binx
db.transaction(fn(tx: sqlite.Conn) -> ! {
  tx.exec("update accounts set cents = cents - ? where id = ?", ["5000", from])?
  tx.exec("update accounts set cents = cents + ? where id = ?", ["5000", to])?
})?
```

What the function gives, `transaction` gives, once everything is saved:

```binx
let id = db.transaction(fn(tx) -> Int! {
  let id = tx.insert("insert into orders (city) values ({city})")
  tx.exec("update stock set left = left - 1 where item = {"latte"}")
  id
})
```

`db.transaction_with("immediate", fn(tx) -> ! { ... })` chooses how it starts: `"deferred"` (the default: locks when first needed), `"immediate"` (takes the write lock at once, the usual choice for writes: two writers then never fail halfway with a lock conflict) or `"exclusive"`. They are the enum `sqlite.Begin`, so another word doesn't compile and the editor offers these. A choice that comes from a setting goes through `sqlite.Begin.from(text)`.

By hand, use `begin()`, `commit()` and `rollback()` from the same process, and `in_transaction()` to know where you are. A process that ends, or crashes, without either undoes what it began. Savepoints mark a point inside a transaction to go back to:

```binx
db.begin()?
db.exec("insert into orders (city, cents) values (?, ?)", ["Gatineau", "800"])?
db.savepoint("before_discount")?
db.exec("update orders set cents = cents - 100", [])?
db.rollback_to("before_discount")?      // undoes only the discount
db.release_savepoint("before_discount")?
db.commit()?
```

A savepoint's name has only letters, digits and `_`.


## Prepared statements

A connection remembers the queries it ran last (`statement_cache`), so repeating one is quick without doing anything. Preparing a statement by hand saves the last bit, for big imports:

```binx
let add = db.prepare("insert into cities (name) values (?)")?
for name in ["Laval", "Lévis", "Gatineau"] {
  add.apply([name])?
}
add.release()
```

A statement has `fetch` (rows) and `apply` (rows changed), each with a version taking `sqlite.Value`s: `fetch_with` and `apply_with`. `release()` frees it; using it afterwards fails with `Unavailable`. A statement belongs to one connection: on a pool, take one with `acquire()` first. When that connection is closed or given back, its statements go with it. One that nobody released also goes with the process that prepared it, unless others have it.


## Time limits and cancelling

`db.with_timeout(ms)` gives a copy of the connection whose statements stop after `ms` milliseconds, failing with `Unavailable` and `e.fields["timeout"] == "yes"`. The `timeout` setting does the same for every statement. With `run`, the limit is for all its statements together. On a pool it works the same: the copy's statements have the limit, whichever connection runs them.

A change that is stopped halfway inside a transaction takes the whole transaction with it: SQLite undoes all of it. Whatever comes after with that `tx` fails, and so does `transaction`, so that nothing is saved by half.

```binx
match db.with_timeout(2_000).query(report_sql, []) {
  ok(rows) -> show(rows)
  err(e) -> print("the report took too long")
}
```

`db.cancel()`, called from another process, stops the statement the connection is running now: it fails with `Failed` (`interrupted`).

On a pool, `cancel()` does nothing, `in_transaction()` is always `false` and `begin()` fails with `Invalid`: use `transaction`, or take one connection with `acquire()`.

## Backups

`db.backup_to(path)` copies the whole database into another file, consistently, while other connections keep reading and writing. The file at `path` is replaced. It waits for a lock on that file as long as the connection waits for its own (`busy_timeout`). A path that names no file, `""` or `"file::memory:"`, is refused: SQLite would make the copy in memory and forget it. An empty path, or `:memory:`, fails with `Invalid`: that backup would be gone at once.

```binx
db.backup_to("/backups/shop-{time.now().format("YYYY-MM-DD")}.db")?
```


## Pools: many processes, one database

A BinX program often has thousands of processes. `sqlite.pool(path, size)` gives a connection they can all share: each call borrows one of up to `size` real connections and gives it back when done. The first is opened at once, the others when they're needed, and a slow opening (a locked file) keeps nobody waiting who could have a free one. Many processes can read at once; writes take turns (each waits up to `busy_timeout`).

```binx
let db = sqlite.pool("shop.db", 8)?
for order in orders {
  spawn save(db, order)     // each process uses db as if it were its own
}
```

- `transaction` on a pool runs the whole transaction on one borrowed connection. `begin`, `savepoint`, `commit` and the like on the pool itself fail with `Invalid`: the next call could be on another connection.
- `acquire()` borrows one connection for you to keep, for prepared statements or `begin`/`commit` by hand; `close()` gives it back, and using it afterwards fails with `Unavailable`. On a single connection it fails with `Invalid`: that connection already is one. If a process ends while holding one, the pool gets it back and rolls back what it left open.
- `close()` on the pool closes its connections (those lent out, when they come back); calls after that fail with `Unavailable`.
- `:memory:` can't be pooled: each connection to it is a separate database.


## What's included

SQLite is compiled with:
- **JSON** functions (`json_extract`, `->>`).
- **FTS5** full-text search (`create virtual table notes using fts5(body)`).
- **R-tree** indexes for ranges and maps.
- **Math** functions (`sqrt`, `pow`, `ln`).

Double-quoted strings are refused, so `"name"` is always a column, never text. Loading extensions from files is turned off.

It runs on every system BinX builds for. It isn't available in the playground or `binx repl`, which can't open files: `binx run` the program instead.

SQLite is public domain. Its source is in the compiler's `runtime/sqlite`, with the steps to update it.


## Compared with Go and Rust

| | BinX `sqlite` | Go (`mattn/go-sqlite3`) | Rust (`rusqlite`) |
|---|---|---|---|
| SQLite included | ✅ built in | ✅ needs cgo and a C compiler | ✅ with the `bundled` feature |
| Values passed separately (`?`) | ✅ | ✅ | ✅ |
| Typed values and NULL | ✅ | ✅ | ✅ |
| Transactions, all three modes | ✅ | ✅ | ✅ |
| Savepoints | ✅ | ✅ (SQL) | ✅ |
| Prepared statements | ✅ | ✅ | ✅ |
| Repeated queries prepared once | ✅ by itself | by hand | with `prepare_cached` |
| Rows that fill a type | ✅ | by hand (`Scan`) | by hand |
| SQL checked against your tables when it compiles | ✅ | ❌ | ❌ |
| Online backup | ✅ | ✅ | ✅ |
| Time limit per statement | ✅ | ✅ (context) | ✅ (progress handler) |
| Cancelling from elsewhere | ✅ | ✅ (context) | ✅ (interrupt handle) |
| Pool for many threads/processes | ✅ built in | ✅ (`database/sql`) | `r2d2` crate |
| Failures by kind | ✅ | error codes | error codes |
| FTS5, JSON, R-tree, math | ✅ | build tags | features |
| Custom SQL functions written in the language | not yet | ✅ | ✅ |
| Loading extensions | off, for safety | ✅ | ✅ |
| Incremental BLOB reading | not yet | ❌ | ✅ |
