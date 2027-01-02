# Databases

A query fills your own types, the values go inside the SQL without ever becoming part of it, and a misspelled column stops the build. It works the same in PostgreSQL, MySQL, MariaDB and SQLite, and the packages [`sqlserver`](https://github.com/binx-packages/sqlserver) and [`cassandra`](https://github.com/binx-packages/cassandra) fill your types in the same way:

```binx
import sqlite

type User {
  id: Int
  name: String
  city: String?
}

fn in_city(db: sqlite.Conn, city: String) -> List[User]! {
  db.query("select id, name, city from users where city = {city} order by name")
}

fn find(db: sqlite.Conn, id: Int) -> User! {
  db.one("select id, name, city from users where id = {id}")
}

fn main() -> ! {
  let db = sqlite.open(":memory:")
  db.run("create table users (id integer primary key, name text not null, city text)")
  let name = "Ana"
  let city = "Montréal"
  db.exec("insert into users (name, city) values ({name}, {city})")

  for u in in_city(db, "Montréal") {
    print("{u.id}: {u.name}")
  }
}
```

| Database | How to get it |
|---|---|
| SQLite | Built in: `import sqlite` ([its page](sqlite.md)) |
| PostgreSQL | `binx add github.com/binx-packages/postgres` ([its page](https://github.com/binx-packages/postgres)) |
| MySQL, MariaDB | `binx add github.com/binx-packages/mysql` ([its page](https://github.com/binx-packages/mysql)) |

MongoDB keeps documents instead of tables, so it has functions in place of SQL: `binx add github.com/binx-packages/mongodb` ([its page](https://github.com/binx-packages/mongodb)).


## Rows that fill a type

Say which type you want, and the rows fill it, as [a form does](web.md#filling-a-type). Each field takes the column with its name.

| You write | You get |
|---|---|
| `let users: List[User] = db.query(...)` | Every row. |
| `let user: User = db.one(...)` | The only row. `NotFound` when there's none, which is a 404 in a [route](web.md); `Conflict` when there are more. |
| `let user: User? = db.one(...)` | The same, with `none` when there's no row. |
| `let n: Int = db.one("select count(*) from users")` | One value, from a query with one column. |
| `let names: List[String] = db.query("select name from users")` | One value for each row. |
| `let rows = db.query(...)` | The rows themselves, to read column by column. |

The type can also come from the function's result, as in `in_city` above.

**What if a column is empty, or missing?**

| In the database | In a field `city: String?` | In a field `city: String` |
|---|---|---|
| The column is empty (NULL) | `none` | A failure that names the column. Never a silent `""`. |
| The query doesn't give the column | It's an error, unless the field has a default value: then it takes that. | The same. |
| The query gives more columns than the type has | They're left out, so `select *` works. | The same. |

**What a field can be:** `Int`, `Float`, `Decimal`, `Bool`, `String`, `Bytes`, `time.Time`, [an enum](#enums) whose cases have no fields, any of them with `?`, and a list, a Map or a type of yours, read from JSON.

Money goes in a `Decimal`, from a `numeric` or `decimal` column: it's exact. SQLite has no exact numbers, and a `numeric` column there keeps about 15 digits: for more, and for sums to the cent, keep whole cents in an `integer` column, or the amount in a `text` one and add it up in BinX. A `Decimal` in a query is compared as a number with whatever SQLite works out (`price * qty > {limit}`), and digit by digit with a plain column (`price = {amount}`). One thing it can't see: a column of a view that is itself a calculation, compared with `=` or `in`. Write `round(total, 2) = {amount}` there.

### Enums

A column that holds one of a few texts goes in an enum, by [the text of its cases](language.md#an-enum-as-text). It's a value in the SQL too:

```binx
import sqlite

enum Status {
  Pending = "pending"
  Paid = "paid"
}

type Order {
  id: Int
  status: Status
}

fn paid(db: sqlite.Conn) -> List[Order]! {
  db.query("select id, status from orders where status = {Paid}")
}

fn open_or_paid(db: sqlite.Conn) -> List[Order]! {
  db.query("select id, status from orders where status in ({[Pending, Paid]})")
}
```

- **A text that isn't one of them is a failure** that names the column and what it can be, never a wrong case.
- **A column of numbers** works with a number in quotes for each case: `High = "2"`.
- **An `enum` column** of PostgreSQL or MySQL is read the same way.


## Values inside the SQL

A `{...}` in the SQL is a value, not text. It's sent apart from the SQL, so the database never reads it as SQL, whatever a visitor wrote in it:

```binx
import sqlite

fn rename(db: sqlite.Conn, id: Int, name: String) -> Int! {
  db.exec("update users set name = {name} where id = {id}")
}
```

With `name` set to `Robert'); drop table users; --`, that is the user's name, and nothing else.

- **A list goes where SQL wants several values:** `where id in ({ids})`. An empty list matches nothing.
- **`none` is NULL.** A `String?` or an `Int?` is written as it is.
- **A list, a Map or a type of yours** is written as JSON.
- **A table's or a column's name can't be a value**, in any database. Choose it with an `if` or a `match` between names your program wrote.

The placeholders of each database work too, with the values in a list: `db.query("... where city = ?", [city])` (`$1` in PostgreSQL). Then the text can't have a `{...}`.


## SQL checked when it compiles

When your project has a `migrations/` folder, every query is compared with the tables it makes. This finds a mistake before the program runs, without connecting to any database:

```text
error: the table `users` has no column `nmae`
  --> users.bx:12:23
   |
12 |   db.query("select id, nmae from users")
   |                        ^^^^
   = help: did you mean `name`? (migrations/0001_users.sql)
```

It checks that:

- the tables and the columns exist;
- each field of your type has its column, and can hold it: a text column can't fill an `Int`, nor a column of numbers an enum with other texts;
- a column that may be empty goes in a field with a `?`, unless the query leaves the empty ones out: `where city is not null`, or `where city = {city}`. Conditions joined with `and`, `or` and `not` are followed, and so are joins (the other side of a `left join` may be empty), `union` and groups;
- a value has its column's type: no text where a number goes.

SQL it can't follow is left alone: it says nothing rather than something wrong.

### When the database isn't yours

Often the tables belong to somebody else, or to an older program, and there are no migrations. You choose what to do, in `binx.json`:

```json
{
  "database": {
    "schema": "db/schema.sql",
    "check": "error",
    "ignore": ["legacy_*"]
  }
}
```

| Setting | Values | Without it |
|---|---|---|
| `schema` | What describes the tables: a folder of migrations, or a file with the whole schema. A list for several databases: a query is right when it's right for one of them. `[]` for none. | `migrations/`, when it's there |
| `check` | `"error"`: a mistake stops the build. `"warn"`: it's only said. `"off"`: no check. | `"error"` |
| `ignore` | Tables that the schema doesn't describe, by name, or by how the name starts. | none |

`"database": false` turns it all off.

**With no migrations and no schema,** there's nothing to compare the tables with, so BinX doesn't guess: it only compares the columns your query names with your type's fields.

**To check against a database you don't control,** save its schema in a file and name the file in `schema`: `pg_dump --schema-only shop > db/schema.sql`, `mysqldump --no-data shop > db/schema.sql`, `sqlite3 shop.db .schema > db/schema.sql`, or the [`migrate` package's `dump`](https://github.com/binx-packages/migrate#the-schema-dump-squashing). Do it again when the tables change.


## Speed

Rows go from the database's answer into your type, with nothing built in between. And each connection remembers the queries it repeats, so the database reads and plans them once. You don't write anything for that.

The setting `statement_cache` in the address says how many queries a connection remembers. `0` turns it off. You need that with PgBouncer in its transaction mode, unless its `max_prepared_statements` is set (version 1.21 and later):

```text
postgres://ana@localhost/shop?statement_cache=0
```

| Database | Remembers |
|---|---|
| PostgreSQL | 256 |
| MySQL, MariaDB | 100 |
| SQLite | 100 |


## Writing a driver

Any package can offer the same, for its own database. Three settings above a function say it:

```binx
import time

type Row {
  names: List[String]
  values: List[String?]
}

type Conn {
  address: String

  @sql(sql)
  @values(params, postgres)
  @fills(blocks)
  fn query(self, sql: String, params: List[String?]) -> List[Row]! {
    var rows: List[Row] = []
    for b in self.blocks(sql, params) {
      let n = b.names.len()
      for r in 0..b.size() {
        rows.push(Row(b.names, b.values.slice(r * n, (r + 1) * n)))
      }
    }
    rows
  }

  // Here a driver sends the SQL and the values, and reads the answer.
  @sql(sql)
  fn blocks(self, sql: String, params: List[String?]) -> List[Block]! {
    print("{self.address}: {sql} with {params.len()} values")
    [Block(["id", "city"], ["1", "Laval", "2", none])]
  }
}

// Many rows, their values one after the other.
type Block {
  names: List[String]
  values: List[String?]

  // How many rows.
  fn size(self) -> Int {
    self.values.len() / self.names.len()
  }

  // Which column has this name: below 0 when none has.
  fn place(self, name: String) -> Int {
    self.names.find(name) ?? -1
  }

  // Where a value is, in whatever way suits the driver: below 0 for NULL.
  fn spot(self, row: Int, column: Int) -> Int {
    let at = row * self.names.len() + column
    match self.values[at] {
      some(_) -> at
      none -> -1
    }
  }

  // The quick readers that work for a whole column of this block: 1 for
  // int_now, 2 for bool_now, 4 for float_now, added up. 0 for none of them.
  fn direct(self, _column: Int) -> Int {
    0
  }

  fn int_now(self, _spot: Int, _column: Int) -> Int {
    0
  }

  fn bool_now(self, _spot: Int, _column: Int) -> Bool {
    false
  }

  fn float_now(self, _spot: Int, _column: Int) -> Float {
    0.0
  }

  // A value as each type: none when it can't be read as one.
  fn string_at(self, spot: Int, _column: Int) -> String? {
    self.values[spot]
  }

  fn int_at(self, spot: Int, _column: Int) -> Int? {
    (self.values[spot] ?? "").to_int()
  }

  fn float_at(self, spot: Int, _column: Int) -> Float? {
    (self.values[spot] ?? "").to_float()
  }

  fn decimal_at(self, spot: Int, _column: Int) -> Decimal? {
    (self.values[spot] ?? "").to_decimal()
  }

  fn bool_at(self, spot: Int, _column: Int) -> Bool? {
    match self.values[spot] ?? "" {
      "true" -> true
      "false" -> false
      _ -> none
    }
  }

  fn bytes_at(self, spot: Int, _column: Int) -> Bytes? {
    (self.values[spot] ?? "").to_bytes()
  }

  fn time_at(self, spot: Int, _column: Int) -> time.Time? {
    match time.parse(self.values[spot] ?? "") {
      ok(t) -> t
      err(_) -> none
    }
  }

  // The text to read as JSON.
  fn json_at(self, spot: Int, _column: Int) -> String? {
    self.values[spot]
  }

  // The names, in order: for a single value, and for messages.
  fn columns_of(self) -> List[String] {
    self.names
  }

  // Always fails: why a value can't fill `field`.
  fn refused(self, spot: Int, column: Int, field: String, want: String) -> ! {
    let what = spot < 0 ? "is empty" : "can't be read as {want}"
    return Failed("column {self.names[column]} {what}, for {field}")
  }

  // Always fails: the query has no column for `field`.
  fn missing(self, name: String, field: String) -> ! {
    return Failed("no column {name}, which {field} needs")
  }
}

type Client {
  id: Int
  city: String?
}

fn main() -> ! {
  let id = 0
  let clients: List[Client] = Conn("example").query("select id, city from clients where id > {id}")
  for c in clients {
    print("{c.id} {c.city ?? "somewhere"}")
  }
}
```

| Setting | What it says |
|---|---|
| `@sql(sql)` | This parameter is [SQL](attributes.md#text-that-is-code): only text the program wrote. |
| `@values(params, postgres)` | A call may leave out `params`: then the `{...}` in the SQL are its values. The second word says how the database writes its placeholders: `postgres` (`$1`), `mysql` or `sqlite` (`?`). A third one names another function to call with them, for a driver whose values have types: `@values(values, sqlite, query_with)`. |
| `@fills(blocks)` | What it gives, a `Row!` or a `List[Row]!`, can fill the type wanted. Then `blocks`, a function of the same type with the same parameters, is called in its place. |

The compiler finds each column once, and then reads every row by position. If your `Block` lacks a function, the build says which one.

**Some values need a function of yours,** because each database writes them its own way. Put them in the file that declares the connection:

| Function | When a program sends |
|---|---|
| `fn time_text(t: time.Time) -> String` | a `time.Time` |
| `fn bytea(b: Bytes) -> String` | `Bytes`, to `postgres` |
| `fn array(items: List[String?]) -> String` | a list, to `postgres`: `where id in ({ids})` |

Without one of them, everything else works, and sending such a value is an error where it's written. A driver with `sqlite` placeholders gives typed values: its functions are `text`, `integer`, `real`, `blob` and `null_value`, each giving a type called `Value`.

**A driver can span several files.** `blocks`, like any function of the connection, can be in an `extend Conn { ... }` of another file ([A type over several files](language.md#adding-methods-to-other-types-extend)), and the functions above can come from another file by name: `import rows.times.{time_text}`.

**To make it fast,** keep the database's answer as it came, in one `Bytes`, and let `spot` say where each value starts in it. The `postgres`, `mysql` and `sqlite` drivers do this, and it's why they're quick. The three `_now` readers are for numbers that can be read straight from those bytes.
