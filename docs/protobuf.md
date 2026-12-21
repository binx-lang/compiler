# Protocol Buffers

[Protocol Buffers](https://protobuf.dev) ("protobuf") is Google's format for sending structured data between programs: smaller and faster than JSON, and described once in a `.proto` file that every language reads. gRPC, Google's APIs, OpenTelemetry, Kubernetes and many payment networks speak it.

BinX reads `.proto` files itself: `binx protoc` writes BinX code from them, with no `protoc` to install. The code it writes uses the [`protobuf` package](https://github.com/binx-packages/protobuf) for the bytes on the wire.

- [In five minutes](#in-five-minutes)
- [`binx protoc`](#binx-protoc)
- [What each part of a .proto file becomes](#what-each-part-of-a-proto-file-becomes)
- [Reading messages](#reading-messages)
- [Messages from newer and older programs](#messages-from-newer-and-older-programs)
- [What isn't supported yet](#what-isnt-supported-yet)
- [The wire format by hand](#the-wire-format-by-hand)

## In five minutes

A `.proto` file, `proto/shop/order.proto`:

```proto
syntax = "proto3";

package shop.v1;

message Order {
  enum Status {
    STATUS_UNSPECIFIED = 0;
    STATUS_PAID = 1;
  }

  string city = 1;
  int64 cents = 2;
  Status status = 3;
  repeated string items = 4;
}
```

Add the package and write the code:

```sh
binx add github.com/binx-packages/protobuf
binx protoc proto/shop/order.proto -I proto -o src
```

That writes `src/order_pb.bx`. Use it like any module:

```
import order_pb

fn main() -> ! {
  let order = order_pb.Order(city: "Montreal", cents: 1299, items: ["poutine"])
  let bytes = order.encode()

  let back = order_pb.decode_order(bytes)
  print("{back.city}: {back.cents} cents, {back.items.len()} item(s)")

  match back.status {
    OrderStatusPaid -> print("paid")
    _ -> print("not paid yet")
  }
}
```

The bytes are exactly the ones Google's protoc, Go and Java write for the same message: BinX's tests compare them byte for byte.

## `binx protoc`

```sh
binx protoc file.proto [more.proto ...] [-I folder] [-o folder]
```

| Argument | What it does |
|---|---|
| `file.proto` | The files to write code for. Every file they import gets its code too. |
| `-I folder` (or `--include folder`, `-Ifolder`) | Where imports are found, as with protoc; give it as many times as needed. Without it, imports are found from the current folder. A file's name is its path from the folder it's in (`-I proto proto/shop/order.proto` is `shop/order.proto`), which is how other files import it. |
| `-o folder` (or `--out folder`) | Where the code goes; the current folder without it. |

Each `.proto` file becomes one module, named after the file with `_pb` added: `order.proto` writes `order_pb.bx`, used as `import order_pb`. Two files with the same name in different folders would write the same module, so binx stops and says so.

Google's well-known types (`google/protobuf/timestamp.proto`, `duration.proto`, `any.proto`, `empty.proto`, `field_mask.proto`, `struct.proto`, `wrappers.proto`) are built into binx: import them as usual, and their code is written next to yours (`timestamp_pb.bx`).

The code is written already formatted. Don't change it by hand: change the `.proto` file and run `binx protoc` again (a `binx task` is a good place for the command).

A mistake in a `.proto` file stops binx with the file, the line and the column, and what's wrong: `shop.proto:12:23: field numbers are 1 to 536870911, not 0`.

## What each part of a .proto file becomes

| In the .proto file | In BinX |
|---|---|
| `message Order` | `type Order`, its method `encode() -> Bytes`, and `decode_order(data: Bytes) -> Order!` |
| a message inside another: `Order.Line` | `type OrderLine` |
| `string city = 1;` (proto3) | `city: String = ""` |
| `optional int32 tip = 6;` (proto3 `optional`, or any proto2 `optional`) | `tip: Int? = none` |
| a message field: `Money total = 9;` | `total: Money? = none` |
| `repeated Line lines = 3;` | `lines: List[OrderLine] = []` |
| `map<string, int64> stock = 4;` | `stock: Map[String, Int] = {}` |
| `enum Status` inside `Order`, with `STATUS_PAID = 2` | `enum OrderStatus` with the case `OrderStatusPaid` |
| `oneof payment { string card = 10; Money cash = 11; }` | `payment: OrderPayment? = none`, where `OrderPayment` is an enum with the cases `OrderPaymentCard(value: String)` and `OrderPaymentCash(value: Money)` |
| proto2 `required` | `T? = none`, and decoding fails when it's missing |
| proto2 `[default = 10]` | a method `get_weight()`: the field's value, or 10 when it isn't set |
| proto2 `group` | a type like a message, written as a group on the wire |
| a field named like a BinX word (`type`, `match`) | the word with `_` after it: `type_` |

**Numbers.** Every whole-number type (`int32`, `int64`, `uint32`, `uint64`, `sint32`, `sint64`, `fixed32`, `fixed64`, `sfixed32`, `sfixed64`) is an `Int`, and `float` and `double` are `Float`. A `uint64` above 9,223,372,036,854,775,807 reads as a negative `Int` with the same bits, as in Java.

**Every field has a default**, so a message is built by name with only what it needs: `order_pb.Order(city: "Laval")`. See [default values](language.md#default-values).

**Enums** get, beside their cases:

- `x.number()`: the number in the `.proto` file;
- `order_status_from_number(n)`: the case for a number;
- a case for numbers the file doesn't list, `OrderStatusUnlisted(number: Int)`: a newer program may send one, and it's kept, never lost or turned into another value.

Enum cases start with the enum's name (`OrderStatusPaid`), and the enum's own prefix in the `.proto` file (`STATUS_`) is dropped, so cases of different enums never clash. Two names for one number (`allow_alias`) give one case, the first name's.

**Names.** A message, enum or oneof becomes one BinX name, the names it's inside joined: two of them that would end up the same (`Order.Line` and `OrderLine`) stop binx with both named.

## Reading messages

`decode_order(bytes)` follows protobuf's rules, as Google's libraries do:

- a plain field stored twice: the last one counts;
- a repeated field: every value adds to the list, packed or one by one (both are read, whichever the writer chose);
- a message field stored twice: the two are merged (in a `oneof`, the last field stored counts, whichever it is);
- a field stored with another wire type than its type needs: kept as an unknown field, not read as the wrong type;
- text that isn't valid UTF-8, a length past the end, a broken number, groups nested more than 100 deep: a failure (`Invalid`) that says which field, never a crash and never a wrong value.

A message from outside the program (the network, a file) can't make the program crash or run out of memory by being broken or hostile.

## Messages from newer and older programs

Protobuf is made so that programs built from different versions of a `.proto` file still talk:

- **Unknown fields are kept.** A field the program's `.proto` file doesn't have is kept in `unknown_fields` and written back by `encode()`, byte for byte. A service can read a message, change one field and pass it on without losing what a newer service added. (Rust's prost drops them; BinX keeps them, like Go and Java.)
- **Unknown enum numbers are kept**, as `...Unlisted(number)` (proto3), or as unknown fields for proto2's closed enums, as the spec says.
- **Fields at their default aren't written** in proto3 (0, `""`, `false`, an empty list), so adding a field costs nothing to messages that don't use it.

## What isn't supported yet

- **Editions** (`edition = "2023"`): binx stops with a message that says so. `syntax = "proto3"` and `"proto2"` files work.
- **The JSON form** of protobuf messages (protojson).
- **Descriptors and reflection at run time.**
- **Extensions** (proto2): read and written back as unknown fields, but there's no code to reach them by name.
- **Maps with `bool` keys**: BinX maps have `Int` or `String` keys; binx stops and says so.
- **Services** are read (a mistake in one is reported), and gRPC code for them is next: a `grpc` package, client and server.

## The wire format by hand

For tools that read or write protobuf without a `.proto` file, the `protobuf` package works directly with fields:

```
import protobuf

fn main() -> ! {
  var w = protobuf.writer()
  w.string(1, "Montreal")
  w.int(2, 1299)
  let bytes = w.done()

  for f in protobuf.fields(bytes) {
    print("field {f.number}: wire type {f.wire}")
  }
}
```

See the [package's README](https://github.com/binx-packages/protobuf#the-wire-format-by-hand) for every method.
