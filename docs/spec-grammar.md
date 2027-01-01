# Specification: grammar

This part of the specification says which texts are BinX programs and how
they are split into tokens and grouped into a syntax tree. What the tree
means (types, name lookup, evaluation) is specified in
[the semantics part](spec-semantics.md); how the parts fit together is in
[the specification's overview](spec.md).

The rules are taken from the compiler's lexer (`src/lexer.rs`), parser
(`src/parser.rs`), syntax tree (`src/ast.rs`) and edition rules
(`src/edition.rs`). "The compiler" means the current implementation. Where
the compiler's behaviour is a deliberate diagnostic for a common mistake, the
error text is quoted, because a second compiler must also reject that text.

Contents:

1. [Source text](#1-source-text)
2. [Comments](#2-comments)
3. [Line breaks and statement ends](#3-line-breaks-and-statement-ends)
4. [Tokens](#4-tokens)
5. [Notation for the syntactic grammar](#5-notation-for-the-syntactic-grammar)
6. [Modules and top-level declarations](#6-modules-and-top-level-declarations)
7. [Types](#7-types)
8. [Blocks and statements](#8-blocks-and-statements)
9. [Expressions](#9-expressions)
10. [Patterns](#10-patterns)
11. [Ambiguities and how they are resolved](#11-ambiguities-and-how-they-are-resolved)

---

## 1. Source text

**Files.** A source file has the extension `.bx`. Each file is one module.

**Encoding.** A source file is UTF-8. A file that is not valid UTF-8 is
refused before lexing ("cannot read FILE: stream did not contain valid
UTF-8"). A byte order mark (U+FEFF) at the start is not skipped: it is an
unexpected character.

**Characters outside strings and comments.** Outside string literals and
comments, only ASCII is allowed. Any other character is an error
("unexpected character `é`"). Non-ASCII text may appear freely inside
strings and comments.

```binx-error
// error: unexpected character `é`
fn main() {
  let café = 2
  print(café)
}
```

**Whitespace.** The whitespace characters are space (U+0020), horizontal tab
(U+0009) and carriage return (U+000D). They separate tokens and are otherwise
ignored. Line feed (U+000A) is the line break and is significant (section
3). Every other control character, including form feed and vertical tab, is
an unexpected character.

**Line endings.** A line ends at LF. Because CR is whitespace, CRLF line
endings work the same as LF. A lone CR is not a line break.

**Empty file.** A file with no declarations is a valid module. `fn main` is
needed only to run a program, not to check a module.

```binx
// A module may hold only declarations; no `fn main` is needed to check it.
type City {
  name: String
  population: Int
}
```

## 2. Comments

There are three kinds of comment. None of them nest.

| Form | Extent |
|---|---|
| `// ...` | From `//` to the end of the line (the LF is not part of the comment). |
| `# ...` | From `#` to the end of the line. |
| `/* ... */` | From `/*` to the first following `*/`, across lines. |

Rules:

- `#[` starts an attribute, never a comment: `#[Name]` is one token, `ATTR`
  (section 6.4). A `#` immediately followed by `[` but not by a name and
  `]` is an error ("an attribute is written `#[Name]`"). `# [` (with a
  space) is a comment.
- `/*` without a later `*/` is an error ("this `/*` comment is never
  closed").
- `/* */` comments do not nest: the first `*/` ends the comment.
- A `/* */` comment that contains a line break acts as one line break
  (section 3). A `/* */` comment on one line acts as whitespace.
- Inside string literals, `//`, `#` and `/*` are ordinary text.

```binx
// A line comment.
# Also a line comment.
/* A block comment,
   over two lines. */
fn main() {
  let gst = 5 /* inside a line */ + 0
  print(gst) # after code
}
// prints:
// 5
```

```binx-error
// error: BinX has no attribute `#[test]`
#[test]
fn main() {}
```

```binx-error
// error: expected `fn`, `type`, `enum`, `let` or `import` at the top level, found `still`
/* outer /* inner */ still outside */
fn main() {}
```

## 3. Line breaks and statement ends

BinX has no semicolon. A statement ends at the end of its line. The lexer
turns line breaks into `NL` tokens, but only where a line break can end
something. This section gives the exact rule.

### 3.1 When the lexer emits `NL`

The lexer keeps a stack of open brackets: `(`, `[` and `{` push, and any of
`)`, `]`, `}` pops the top entry.

At each LF, the lexer emits one `NL` token **unless** one of these holds:

1. The innermost open bracket is `(` or `[`.
2. No token has been emitted yet (line breaks at the start of a file are
   dropped).
3. The last emitted token is `NL` (blank lines collapse into one `NL`).
4. The last emitted token is a *continuation token*: a token after which a
   line cannot end. The continuation tokens are:

   | Group | Tokens |
   |---|---|
   | Arithmetic | `+` `-` `*` `/` `%` `+%` `-%` `*%` |
   | Comparison | `==` `!=` `<` `<=` `>` `>=` |
   | Logic | `and` `or` `not` |
   | Assignment | `=` `+=` `-=` `*=` `/=` `%=` `&=` `\|=` `^=` `<<=` `>>=` |
   | Bits | `&` `\|` `^` `~` `<<` `>>` |
   | Defaults | `??` `?:` |
   | Others | `,` `(` `[` `..` and the short-`if` `?` (section 4.6) |

   After a token of the groups Arithmetic, Comparison, Logic, Bits or
   Defaults, the line break is remembered: the expression it is in must be
   inside `( )` or `[ ]`, or it is an error,
   ``this calculation goes on to the next line without parentheses``
   (`binx check --fix` writes them; `binx fmt` accepts the file). This rule
   is about the innermost bracket: a block's `{` inside parentheses starts
   afresh.

   These tokens are **not** continuation tokens, so a line that ends with one
   of them still ends there: `.` `->` `=>` `:` `!` `@` `++`
   `--` `{`, the error-passing `?`, and the closing brackets.

A `/* */` comment that contains an LF is treated as one LF under the same
rule.

Inside `{ }`, newlines count again. The parser skips the `NL` tokens it does
not need there (blank lines in a block, line breaks around Map entries).

### 3.2 Lines that start with `?`, `:` or `.`

When the lexer emits a short-`if` `?`, a `:` or a `.` and the last token
emitted is `NL`, it removes that `NL`. A line starting with one of them
therefore continues the line before it. This lets a short `if` be split over
lines, and a chain of calls put one call per line (`.delay(5)` under
`queue.job("a", "")`). None of them can start a statement. A line starting
with `..` is not affected.

### 3.3 End of file

At the end of the file, if the last token is not `NL`, the lexer adds one
`NL`, then the end-of-file token `EOF`.

### 3.4 Statement terminator

The parser ends a statement, field, enum case, import or setting with a
*terminator*, written `Term` in the grammar:

```
Term = NL | (* nothing, when the next token is "}" or EOF *) ;
```

Inside a one-line `match` arm, a `,` also ends the statement without being
consumed by it (section 9.13).

So two statements can never share a line, and a statement may close a block
on its own line: `print(x)}` is fine.

```binx
fn main() {
  let total = (
    1_000 +
    500
  )
  let sum = (1
    + 2)
  let cities = [
    "Montreal",
    "Quebec",
  ]
  print(total, " ", sum, " ", cities.len())}
// prints:
// 1500 3 2
```

A line that starts with an operator does not continue the previous line,
because the previous line did not end with a continuation token (only `?`,
`:` and `.` at the start of a line continue it; see 3.2):

```binx-error
// error: a line can't start with `+` here
fn main() {
  let total = 1
    + 2
  print(total)
}
```

```binx-error
// error: this calculation goes on to the next line without parentheses
fn main() {
  let total = 1 +
    2
  print(total)
}
```

```binx
fn main() {
  let n = "  Quebec "
    .trim()       // a line starting with `.` continues the chain
    .len()
  print(n)
}
// prints:
// 6
```

```binx-error
// error: there's an extra `print` after number `1`
fn main() {
  let x = 1 print(x)
}
```

## 4. Tokens

The lexer reads the longest token at each position (operators: three
characters, then two, then one). Tokens are identifiers, keywords, literals,
operators and punctuation, `NL` and `EOF`.

### 4.1 Identifiers

```
IDENT = ( letter | "_" ) { letter | digit | "_" } ;   (* and not a keyword *)
letter = "A" ... "Z" | "a" ... "z" ;                  (* ASCII only *)
digit  = "0" ... "9" ;
```

Identifiers are case-sensitive. `_` alone is an identifier; the grammar gives
it a meaning in patterns and in `let _ = ...`. There is no length limit.

```binx
fn main() {
  let _ignored = 1
  let montreal_2027 = 2
  print(montreal_2027)
}
```

### 4.2 Keywords

These words are keywords:

| | | | | |
|---|---|---|---|---|
| `and` | `break` | `continue` | `else` | `enum` |
| `extern` | `false` | `fn` | `for` | `if` |
| `import` | `in` | `let` | `match` | `none` |
| `not` | `or` | `return` | `spawn` | `true` |
| `type` | `var` | `while` | | |

A keyword can't name a variable, a parameter, a function, a type, a constant
or an enum case. Every keyword but `true`, `false` and `none` can name a
**field or a method**, where nothing else could be meant:

- right after a `.` it's lexed as an identifier: `event.type`, `m.match(s)`;
- before `:` where a field is declared, in a `type` or in an enum case:
  `type: String`;
- before `(` where a method is declared: `fn match(self)`;
- before `:` as a named argument: `Event(type: "left")`.

```binx
type Event {
  type: String

  fn match(self, other: String) -> Bool {
    self.type == other
  }
}

fn main() {
  let e = Event(type: "left")
  print("{e.type} {e.match("left")}")
}
// prints:
// left true
```

```binx-error
// error: expected a name for the variable, found `type`
fn main() {
  let type = 1
}
```

**Refused words.** `null` and `nil` are lexer errors ("BinX has no `null`"),
wherever they appear outside strings and comments.

```binx-error
// error: BinX has no `null`
fn main() {
  let x = null
}
```

**Reserved words (edition 2027).** These words are lexed as identifiers, but
in edition 2027 (the only edition so far) a module may not use them as
names:

| | | | | | | |
|---|---|---|---|---|---|---|
| `as` | `const` | `defer` | `impl` | `interface` | `is` | `macro` |
| `pub` | `select` | `trait` | `unsafe` | `where` | `yield` | |

The check runs on the token list, before parsing. A reserved word is
refused ("`select` is a reserved word in edition 2027") everywhere except:

- right after a `.` (a field, a method, or another module's member:
  `job.select`, `queue.select()`);
- as a *label*: when the word is followed by `:` and preceded by `(`, `,`,
  `{` or `NL`, and it is not inside the parameter list of a top-level
  `fn name(...)`. This covers field declarations (`select: Int` in a
  `type`) and named arguments (`Job(select: 1)`);
- `select` before a `{`, where a value may stand: a `SelectExpr` (section 9.19).

The check also looks inside interpolated strings. A module's edition comes
from its project's `binx.json`; a file outside a project, and the standard
library, use the newest edition.

```binx
type Job {
  select: Int
}

fn main() {
  let job = Job(select: 1)
  print(job.select)
}
// prints:
// 1
```

```binx-error
// error: `where` is a reserved word in edition 2027
fn find(where: Int) -> Int {
  where
}
```

**Contextual words.** These are identifiers to the lexer; the parser treats
them specially only in one place, so they remain usable as names elsewhere:

| Word | Special where |
|---|---|
| `catch` | After a complete value in an expression (section 9.3). |
| `some` | At the start of a pattern: `some(name)`, `some("a")`. |
| `_` | As a whole pattern (wildcard), and as the name in `let _ = ...` / `var _ = ...`, where each use gets a fresh hidden name. |
| `assert`, `assert_eq` | As the name of a call: the parser rewrites the call (section 9.15). |
| `elseif`, `elif`, `elsif` | Where a statement should end: an error that suggests `else if`. |

```binx
fn main() {
  let catch = 5
  let some = 2
  print(catch + some)
}
// prints:
// 7
```

### 4.3 Integer literals

```
INT     = decimal | hex | binary ;
decimal = digit { digit | "_" } ;
hex     = "0" ( "x" | "X" ) { hexdigit | "_" } ;   (* at least one hexdigit *)
binary  = "0" ( "b" | "B" ) { "0" | "1" | "_" } ;  (* at least one bit *)
hexdigit = digit | "a" ... "f" | "A" ... "F" ;
```

- `_` may appear anywhere after the first character, any number of times,
  including at the end (`10_`) and right after the prefix (`0x_FF`). It has
  no value.
- A decimal literal may have leading zeros: `007` is 7. There are no octal
  literals; `0o17` is an error ("invalid number").
- A letter or `_` straight after a number's digits makes the whole run an
  error ("invalid number"): `12abc`, `1e`, `1e1_0`.
- In a hex or binary literal, any letter or digit that is not a valid digit
  is an error ("`2` is not a binary digit", "`g` is not a hexadecimal
  digit"). `0x` with no digit is an error ("a hexadecimal number needs at
  least one digit").
- A hex or binary literal above 2^63 - 1 is an error ("number is too large
  for Int").
- A decimal literal up to 2^63 is an Int literal token. Exactly 2^63 is
  allowed only right after a unary `-` (section 9.10), so that
  `-9223372036854775808` can be written. A decimal literal above 2^63 - 1
  that is not negated this way, of any length, becomes a *big integer
  literal*: the parser accepts it, and only a `Decimal` context gives it a
  meaning (the type checker rejects it elsewhere).
- There is no literal suffix and no separate Decimal literal syntax. A
  number literal written where a `Decimal` is expected is read as a
  `Decimal` (specified with the types).

```binx
fn main() {
  print(1_000_000, " ", 0xFF, " ", 0b1010, " ", 0X4002_0014, " ", 007)
  print(-9223372036854775808)
  let debt: Decimal = 31_000_000_000_000_000_000
  print(debt)
}
// prints:
// 1000000 255 10 1073872916 7
// -9223372036854775808
// 31000000000000000000
```

```binx-error
// error: invalid number
fn main() {
  print(0o17)
}
```

```binx-error
// error: number is too large for Int
fn main() {
  print(0x8000_0000_0000_0000)
}
```

### 4.4 Float literals

```
FLOAT    = digit { digit | "_" } ( fraction [ exponent ] | exponent ) ;
fraction = "." digit { digit | "_" } ;
exponent = ( "e" | "E" ) [ "+" | "-" ] digit { digit } ;
```

- A fraction needs a digit on both sides of the point. `1.` is the integer
  `1` followed by `.`; `.5` is `.` followed by `5`. So `7.to_float()` is a
  method call on `7`, and `0..10` is `0`, `..`, `10`.
- The exponent has no `_`.
- The value is the nearest IEEE 754 binary64 number. A literal whose value is
  infinite is an error ("number is too large for Float").
- A float literal is never negative; `-2.5` is unary minus applied to `2.5`
  (section 9.10).

```binx
fn main() {
  print(1.5, " ", 2e3, " ", 1.5E-3, " ", 1_000.25, " ", 3e+2)
  print(7.to_float())
}
// prints:
// 1.5 2000.0 0.0015 1000.25 300.0
// 7.0
```

```binx-error
// error: expected an expression, found `.`
fn main() {
  print(.5)
}
```

### 4.5 String literals

There are three kinds of string literal. Double-quoted and single-quoted
strings may go on over several lines: every character between the quotes is
part of the text, and a line break is one LF, also when the file has CR LF.
A string that reaches the end of the file is an error ("unterminated
string"). So is one that ends on a later line where its closing quote was
meant to open another string: right after it, on the same line, comes a
letter, a digit, `_` or another quote, or a quote without a pair. The error is at the line
where the string starts. `"""` text (below) also removes the indentation.

**Double-quoted strings** are interpolated and have escapes:

| Escape | Character |
|---|---|
| `\n` | line feed (U+000A) |
| `\t` | tab (U+0009) |
| `\r` | carriage return (U+000D) |
| `\0` | NUL (U+0000) |
| `\\` | backslash |
| `\"` | double quote |
| `\{` | `{` |
| `\}` | `}` |
| `\u{hex}` | the character with that Unicode number: one or more hexadecimal digits, from `0` to `10ffff` without `d800` to `dfff` |

Any other character after `\` is an error ("unknown escape sequence"; there is
no `\x` form), and so is `\u` without `{hex}` ("`\u` needs a number in
braces") or with a number no character has.
A lone `}` needs no escape.

**Interpolation.** In a double-quoted string, an unescaped `{` starts an
embedded expression, which runs to its matching `}` on the same line.
Matching counts nested `{ }` and skips over string literals (of both kinds)
inside the expression, so strings and Map literals can be nested:
`"{pop["Montreal"] ?? 0}"`. Rules:

- The text between the braces is lexed as ordinary tokens and must parse as
  exactly one expression (section 9). Anything left over is an error
  ("expected `}` after the value, found ..."). There are no format
  specifiers: `{x:2}` is an error.
- Empty braces, or braces holding only whitespace, are an error ("empty
  `{}` in string").
- A `{` without a matching `}` on the line is an error ("`{` in a string
  is never closed").
- A string with at least one `{...}` is an *interpolated string literal*;
  otherwise it is a plain string literal. Plain and interpolated strings are
  different tokens: only plain strings may be patterns.

**Single-quoted strings** are literal. There is no interpolation. The only
escapes are `\'` (a single quote) and `\\` (a backslash). Any other `\` is
kept as it is, with the next character: `'\n'` is two characters.

```binx
fn main() {
  let city = "Montreal"
  let pop = {"Montreal": 1_762_949}
  print("{city} has {pop["Montreal"] ?? 0} people")
  print("tab:\t| quote:\" | braces: \{x\} and } | sum: {1 + 2}")
  print('{"city": "Laval"} \' \\ \n')
}
// prints:
// Montreal has 1762949 people
// tab:	| quote:" | braces: {x} and } | sum: 3
// {"city": "Laval"} ' \ \n
```

```binx-error
// error: unknown escape sequence
fn main() {
  print("\q")
}
```

```binx-error
// error: empty `{}` in string
fn main() {
  print("{}")
}
```

```binx-error
// error: expected `}` after the value, found `:`
fn main() {
  let x = 1
  print("{x:2}")
}
```

```binx-error
// error: unterminated string
fn main() {
  print("Montreal)
  print("Laval")
}
```

**Text over several lines** starts with `"""` (three double quotes, not
part of a longer run of quotes) and is one string literal token:

- After the opening `"""`, the rest of its line must be blank (spaces, tabs,
  a CR). Otherwise it is an error ("the text of a `"""` starts on the next
  line").
- The closing `"""` is the first line after it whose first character other
  than spaces and tabs is `"""`. Its *indentation* is the run of spaces and
  tabs before it. Tokens may follow it on that line (`""".trim()`, `)`). If
  no such line exists, it is an error ("this `"""` text is never closed").
- The lines in between are the text's lines. A line made only of spaces,
  tabs and a CR is an empty line. Every other line must start with the
  indentation, byte for byte: a shorter one is an error ("this line is
  indented less than the closing `"""`"), and one that starts with other
  spaces or tabs is an error ("this line is indented with other characters
  than the closing `"""`").
- Each line, without the indentation and without a final CR, is read as the
  inside of a double-quoted string (same escapes and interpolation, each
  `{...}` closed on its line), except that `"` is an ordinary character.
- The value is the lines joined with LF: no LF before the first line or
  after the last. With no lines, it is the empty string.

```binx
fn main() {
  let city = "Montreal"
  let q = """
    select "name"
      from cities
    where name = '{city}'
    """
  print(q)
}
// prints:
// select "name"
//   from cities
// where name = 'Montreal'
```

```binx-error
// error: this line is indented less than the closing `"""`
fn main() {
  let q = """
      select name
    from cities
      """
}
```

### 4.6 Operators and punctuation

| Token | Name | Use |
|---|---|---|
| `(` `)` | parentheses | grouping, calls, parameter lists |
| `[` `]` | brackets | lists, indexing, type arguments |
| `{` `}` | braces | blocks, Maps, declarations' bodies |
| `.` | dot | fields, methods, module members, qualified types |
| `..` | range | only in `for i in a..b` |
| `,` | comma | separator |
| `:` | colon | type annotations, labels, Map entries, short `if` |
| `->` | arrow | result types, `match` arms |
| `=>` | fat arrow | only in closures: `fn(x) => x * 2` |
| `?` | question mark | three uses: see below |
| `??` | coalesce | default for `none` or an error |
| `?:` | elvis | default for an empty value |
| `!` | bang | only in types: `T!`, `!` |
| `@` | at | function settings: `@inline` |
| `+` `-` `*` `/` `%` | arithmetic | |
| `+%` `-%` `*%` | wrapping arithmetic | |
| `==` `!=` `<` `<=` `>` `>=` | comparison | |
| `&` `\|` `^` `~` `<<` `>>` | bit operators | |
| `=` | assignment | statements only |
| `+=` `-=` `*=` `/=` `%=` | compound assignment | statements only |
| `&=` `\|=` `^=` `<<=` `>>=` | compound assignment | statements only |
| `++` `--` | increment, decrement | statements only |

**The three `?`.** A single `?` is lexed as one of two tokens, decided by the
character just before it:

- If that character is a space, tab, CR or LF, the token is the *short-if
  `?`* (written `"?"t` in the grammar).
- Otherwise (the `?` touches what precedes it, or it is the first character
  of the file), the token is the *postfix `?`* (written `"?"p`).

In a type, both tokens mean "optional" (`Int?` and `Int ?` are the same).
In an expression, `"?"t` starts a short `if` and `"?"p` passes an error up.
`??` and `?:` are single tokens wherever they occur, with or without
spaces around them.

**Longest match.** Two- and three-character operators win over shorter ones.
Some consequences: `5--1` is `5`, `--`, `1` (an error), and `5 - -1` is
needed; `a+%b` is a wrapping add; `x ?: y` is always the elvis operator;
`0..=3` is `0`, `..`, `=`, `3` (an error: there is no inclusive range).

**Refused characters and sequences.** These are lexer errors with a hint:

| Text | Message |
|---|---|
| `&&`, `\|\|` | "unexpected `&&`" (BinX writes `and`, `or`) |
| `=<` | "BinX has no `=<`" |
| `;` | "unexpected character `;`" |
| `$` | "unexpected character `$`" |
| any other character | "unexpected character `c`" |

`=>` outside a closure is a parser error ("BinX uses `=>` only in
closures"). `!` before a value is a parser error ("unexpected character `!`",
with a hint to write `not`).

```binx-error
// error: unexpected `&&`
fn main() {
  print(true && false)
}
```

```binx-error
// error: BinX uses `=>` only in closures
fn main() {
  let age = 20
  if age => 18 {
    print(age)
  }
}
```

## 5. Notation for the syntactic grammar

The grammar uses EBNF:

| Notation | Meaning |
|---|---|
| `Rule = ... ;` | definition |
| `"text"` | a token, written as in the source |
| `A B` | A followed by B |
| `A \| B` | A or B |
| `[ A ]` | A, optional |
| `{ A }` | A, zero or more times |
| `( A )` | grouping |
| `(* ... *)` | a comment or a condition in words |

Token classes: `IDENT`, `INT` (integer literal, including big ones),
`FLOAT`, `STRING` (plain string, either quote), `ISTRING` (interpolated
string), `NL` (line break token), `EOF`. `"?"t` and `"?"p` are the two `?`
tokens of section 4.6. `Term` is the statement terminator of section 3.4.

Two helper rules are used throughout:

```
Open  = { NL } "{" ;          (* an opening brace, on the same line or a later one *)
Comma = "," ;                 (* in every comma list, a trailing comma is allowed *)
```

Every comma-separated list in the grammar (parameters, arguments, list
items, Map entries, fields of an enum case, pattern bindings, setting
arguments, function-type parameters) accepts one trailing comma.

## 6. Modules and top-level declarations

```
Module    = { NL } { TopItem { NL } } EOF ;
TopItem   = Import | Export | Function | TypeDecl | EnumDecl | Interface | Extend | ExtendMark | Constant | Extern ;

Import    = "import" IDENT { "." IDENT } [ "." "{" IDENT { "," IDENT } [ "," ] "}" | "as" IDENT ] Term ;
Export    = "export" IDENT { "." IDENT } "." "{" IDENT { "," IDENT } [ "," ] "}" Term ;
Function  = { Setting } [ "private" ] FnSig Block Term ;
Extern    = "extern" FnSig Term ;      (* a function in C, 6.6 *)
FnSig     = "fn" IDENT [ TypeParams ] "(" [ Param { "," Param } [ "," ] ] ")" [ "->" Type ] ;
Param     = IDENT ":" Type ;
Setting   = "@" IDENT [ "(" [ IDENT { "," IDENT } [ "," ] ] ")" ] Term { NL } ;
TypeDecl  = { Attribute } [ "private" ] "type" IDENT [ TypeParams ] [ Implements ] Open { { NL } { Attribute } Field ( Term | "," ) } { { NL } Method } { NL } "}" Term ;
Attribute = ATTR NL { NL } ;           (* `#[Sensitive]`, `#[Mark]`, or a mark: `#[Model(table: "orders")]` *)
Field     = [ "private" ] IDENT ":" Type ;
EnumDecl  = [ "private" ] "enum" IDENT [ TypeParams ] [ Implements ] Open { { NL } Case ( Term | "," ) } { { NL } Method } { NL } "}" Term ;
Case      = IDENT [ "(" [ Field { "," Field } [ "," ] ] ")" | "=" STRING ] ;
TypeParams = "[" IDENT [ ":" TypeName ] { "," IDENT [ ":" TypeName ] } [ "," ] "]" ;
Implements = "implements" Type { "," Type } ;
Interface = [ "private" ] "interface" IDENT [ TypeParams ] Open { { NL } ( Method | Needed ) } { NL } "}" Term ;
Needed    = [ "var" ] "fn" IDENT "(" "self" { "," Param } [ "," ] ")" [ "->" Type ] Term ;
Method    = { Setting } [ "private" ] [ "var" ] "fn" IDENT [ TypeParams ]
            "(" [ ( "self" | Param ) { "," Param } [ "," ] ] ")" [ "->" Type ] Block Term ;
Extend    = "extend" Type [ Implements ] Open { NL } Method { { NL } Method } { NL } "}" Term ;
ExtendMark = "extend" ATTR Open { NL } Method { { NL } Method } { NL } "}" Term ;
Constant  = "let" IDENT [ ":" Type ] "=" Expr Term ;
```

`private` is a word only in front of `fn`, `var fn`, `type`, `enum`,
`interface` and the name of a type's field, `implements` only after the name of a type, and `extend` and
`export` only where a top-level item starts; elsewhere they are ordinary names. The type after `extend` is not an optional, a result or a function
type. A field or case after the first method is an error ("a field
comes after a method"). A `var` at the top level
is an error ("a `var` outside functions would be one value shared by the
whole program").

Only these items may appear at the top level. Anything else is an error
("expected `fn`, `type`, `enum`, `let` or `import` at the top level, found ..."), with
specific hints for `function`, `def`, `class`, `struct`, `const` and similar
words. Declarations may appear in any order and may be used before they are
declared.

### 6.1 Imports

`import` takes one module name, an identifier with the folders it is in
before it (`models.order`), then optionally either a
list of names in braces (the list may span lines and end with a comma) or
`as` and a new name for the module, not both. `as` is not a keyword: it is
an identifier this rule reads, and a reserved word everywhere else in
edition 2027. There is no path string and no wildcard. A module named in an
`import` must be used, and so must each listed name (both rules belong to
the checker).

```binx
import math

fn main() {
  print(math.pi() > 3.0)
}
// prints:
// true
```

```binx
import math.{pi, tau}

fn main() {
  print(tau() == 2.0 * pi())
}
// prints:
// true
```

```binx
import math as m

fn main() {
  print(m.pi() > 3.0)
}
// prints:
// true
```

```binx-error
// error: an import takes a list of names or a new name, not both
import math.{pi} as m
```

`export` is written as an `import` with names in braces. It has no `as`, and
the names can't be left out.

```binx-error
// error: `math` is a module of BinX, so its names can't be exported
export math.{pi}
```

```binx-error
// error: an `export` gives no new name
export math as m
```

```binx-error
// error: no names between the braces of `import math.{}`
import math.{}
```

```binx-error
// error: there's an extra `,` after `math`
import math, json
```

### 6.2 Functions

A function is a signature and a block body. Parameters always have a type.
The result type follows `->`; without it, the function returns nothing.

`private` (an identifier, not a keyword) before `fn` makes the function
private to its module: it may be called, or named as a value, only by code
of the same module, and by a test file (a main file named `*_test.bx`) of
the same project; never by code using it as a package. Anywhere else it is an
error ("`shop.taxes` is private to the `shop` module"), and an import list
naming it is an error at the import. `private type` and `private enum` hold
the type's name, and an enum's cases, to the same code. A `private` field of
a type is read, changed and given a value by the same code only, and by what
an `extend` that is a part of the type adds; elsewhere a value of the type is
made only when each private field has a default. Such a type doesn't go to or
from JSON, a form or a row. `private` before anything else is an error ("`private` goes before `fn`, `type`, `enum` or
`interface`").
A function name is a single identifier: there is no `fn Type.name` form
(methods are ordinary functions called with `.`; see 9.12).

```binx
fn add(a: Int, b: Int,) -> Int {
  a + b
}

fn greet(city: String) {
  print("Bonjour, {city}")
}

fn main()
{
  greet("Montreal")
  print(add(2, 3))
}
// prints:
// Bonjour, Montreal
// 5
```

```binx-error
// error: expected `(` after the function name, found `.`
type User {
  name: String
}

fn User.greet(u: User) {
  print(u.name)
}
```

### 6.3 Settings on a function

A function may be preceded by settings, one per line. A setting must be
followed by a line break, and the settings must be followed by `fn` (not
`extern`, `type` or anything else). The parser validates the settings:

| Setting | Arguments allowed |
|---|---|
| `@inline` | none |
| `@noinline` | none |
| `@cold` | none |
| `@ignorable` | none |
| `@endless` | none; the function has exactly one `while true` |
| `@sql`, `@html`, `@code` | one or more of the function's parameters |
| `@trusted` | none, or any of `sql`, `html`, `code` |
| `@checked` | none |
| `@unchecked` | `overflow`, `bounds` (zero, one or both) |

An unknown setting is an error ("there is no setting `@fast`"), as is an
unknown argument, the same setting twice, `@inline` with `@noinline`, and
`@checked` with `@unchecked`.

```binx
@inline
@unchecked(overflow)
fn checksum(a: Int, b: Int) -> Int {
  a * 31 + b
}
```

```binx-error
// error: there's an extra `fn` after `inline`
@inline fn add(a: Int, b: Int) -> Int {
  a + b
}
```

```binx-error
// error: there is no setting `@fast`
@fast
fn add(a: Int, b: Int) -> Int {
  a + b
}
```

### 6.4 Record types

`type Name { fields }` declares a record. Each field is `name: Type` and ends
with a terminator or a `,`, so fields are one per line, or separated by commas
(a trailing comma is allowed; the last field may share the line with `}`).
`binx fmt` writes them one per line, without commas. A type with no fields is
accepted by the parser.

```binx
type City {
  name: String
  population: Int?
  zones: List[String]
}

type Point { x: Int }
```

```binx
type Point { x: Int, y: Int }

type Size {
  width: Int,
  height: Int,
}

fn main() {
  let p = Point(x: 3, y: 4)
  print(p.x + Size(width: 2, height: 5).height)
}
// prints:
// 8
```

An attribute (`ATTR`, the token `#[Name]`) on its own line marks the
`type` or field below it. The only one is `#[Sensitive]` ([Hiding
secrets](language.md#hiding-secrets-sensitive)): any other name is an error,
and so is an attribute before anything else (a method, a function, an
`enum`), or with more on its line.

```binx-error
// error: an attribute goes on its own line
type Login {
  #[Sensitive] password: String
}
```

### 6.5 Enums

`enum Name { cases }` declares a type whose value is one of several cases.
A case is a name, with fields in parentheses if it has any. Cases are one
per line, or separated by commas (a trailing comma is allowed); `binx fmt`
writes them one per line. An enum needs at least one case ("`Z` has no
cases"). A case without fields may have its text after `=`, a string with no
`{...}` in it (2.13 of the semantics).

```binx
enum Payment {
  Cash
  Card(last4: String, cents: Int)
  Transfer(bank: String, reference: String, cents: Int)
}
```

```binx
enum Size { Small, Large(extra: Int), }

fn main() {
  match Large(2) {
    Small -> print("small")
    Large(n) -> print("large +{n}")
  }
}
// prints:
// large +2
```

### 6.6 Extern functions

`extern fn` declares a function implemented outside BinX, in C. It is a
signature with no body. Outside the standard library, its C code is in the
folder `c` of its package or project ([Using C libraries](c-libraries.md));
without one it is an error. Its parameters and result are `Int`, `Float`,
`Bool`, `String`, `Bytes`, or one of them with `?`.

```binx-error
// error: there is no C code for `strlen`
extern fn strlen(s: String) -> Int
```

## 7. Types

```
Type      = "!"                                    (* nothing, or an error *)
          | FnType
          | "(" FnType ")" ( ( "?"t | "?"p ) [ "!" ] | "!" )
          | BaseType [ "?"t | "?"p ] [ "!" ] ;
FnType    = "fn" "(" [ Type { "," Type } [ "," ] ] ")" [ "->" Type ] ;
BaseType  = "Map" "[" Type "," Type "]"
          | ( "List" | "Channel" | "Received" ) "[" Type "]"
          | TypeName "[" Type { "," Type } [ "," ] "]"  (* a generic type of the program *)
          | TypeName ;
TypeName  = IDENT [ "." IDENT ] ;                  (* "shapes.Rect": a type of another module *)
```

- **Type arguments** are written in square brackets. `List[T]`,
  `Channel[T]`, `Received[T]` and `Map[K, V]` take them, and the types that a
  program declares with parameters (`type Page[T]`). Any other type followed by `[` is
  an error ("`Tag` does not take a type argument"), and a name that no type has is
  unknown, with or without `[`. A qualified name
  (`m.List`) does not take type arguments.
- **Optional** `T?` and **result** `T!` are suffixes. At most one `?` and one
  `!`, in that order: `T?!` is allowed, `T??` and `T!?` are errors.
- **`!` alone** is the result type of a function that returns nothing but can
  fail.
- **Function types** are written `fn(A, B) -> R`; without `->`, the function
  returns nothing. `fn(Int) -> Int?` is a function returning `Int?`: the `?`
  belongs to the result type. An optional function, or a result that holds
  one, goes in parentheses: `(fn(Int) -> Int)?`, `(fn(Int) -> Int)!`. No other
  type takes parentheses ("this type doesn't need parentheses").
- Built-in type names (`Int`, `Float`, `Decimal`, `Bool`, `String`, `Bytes`,
  `Json`, `Error`, ...) are ordinary identifiers to the grammar.

```binx
type Route {
  stops: List[String]
  fares: Map[String, Int]
  next: Route?
  check: fn(Int) -> Bool
}

fn load(id: Int) -> Int?! {
  if id < 0 {
    return error("negative id")
  }
  none
}

fn save() -> ! {
  let _ = load(1)?
}

fn main() {
  let inbox: Channel[String] = channel()
  let _ = inbox
}
```

```binx-error
// error: `!` must come last in a type
fn f(x: Int!?) {
  let _ = x
}
```

```binx-error
// error: a type can only be optional once
fn f(x: Int??) {
  let _ = x
}
```

```binx-error
// error: `Tag` does not take a type argument
type Tag {
  name: String
}

type Tags {
  names: Tag[String]
}
```

```binx-error
// error: unknown type `Set`
type Tags {
  names: Set[String]
}
```

## 8. Blocks and statements

```
Block     = Open { { NL } Statement } { NL } "}" ;
Statement = ( Let | While | For | "break" | "continue" | Return | Spawn | ExprStmt ) Term ;

Let       = ( "let" | "var" ) IDENT [ ":" Type ] "=" Expr ;
While     = "while" CondExpr Block ;
For       = "for" IDENT [ "," IDENT ] "in" CondExpr [ ".." CondExpr ] Block ;
Return    = "return" [ Expr ] ;      (* no Expr when the next token is NL, "}", EOF,
                                        or "," in a one-line match arm *)
Spawn     = "spawn" Expr ;           (* Expr must be a call or a method call *)
ExprStmt  = Expr [ AssignOp Expr | "++" | "--" ] ;
AssignOp  = "=" | "+=" | "-=" | "*=" | "/=" | "%="
          | "&=" | "|=" | "^=" | "<<=" | ">>=" ;
```

`CondExpr` is `Expr` parsed in *condition mode* (section 11.1).

- **Declarations inside a block.** `fn name`, `type`, `enum`, `import` and
  `extern` are not statements. Inside a block they are an error
  ("functions and types are declared at the top level", or, for `fn name`,
  "`fn helper` declares a function, which goes at the top level"). A
  `fn(` inside a block starts a closure expression.
- **`let` and `var`** always have an initial value. A type annotation is
  optional. `let _ = e` evaluates `e` and discards it.
- **Assignment** is a statement, never an expression. Its left side is
  parsed as an expression and must be a *place*: a variable, a field
  (`p.x`), an index (`xs[0]`), or a chain of these. Otherwise: "cannot
  assign to this expression". `a op= b` means `a = a op b`.
- **`++` and `--`** follow a place and end the statement: `i++` means
  `i += 1`. Inside an expression they are an error ("`++` can't be used
  inside an expression"). There is no prefix form and no `+%=`.
- **`if` and `match` statements** are expression statements (sections 9.5
  and 9.13).
- **`for`** has two forms: over a range `a..b` (the end excluded) and over a
  value (a list, a channel, ...). With two names, `for i, x in xs`, the value
  is a list or a Map, never a range. The names are identifiers, and different
  ones (both may be `_`); there is no destructuring. `..` exists only here.
- **There is no bare block statement.** A `{` at the start of a statement
  begins a Map literal (section 9.8).
- `break` and `continue` take no label and no value.

```binx
type Counter {
  n: Int
}

fn main() {
  var i = 0
  i++
  i += 10
  i -= 1
  i *= 3
  i /= 2
  i %= 7
  i <<= 2
  i |= 1
  var xs = [1, 2]
  xs[0]++
  xs[1] = 5
  var c = Counter(n: 1)
  c.n--
  let label: String = "Laval"
  let _ = label
  print(i, " ", xs[0], " ", xs[1], " ", c.n)
}
// prints:
// 5 2 5 0
```

```binx
fn main() {
  for i in 0..3 {
    if i == 1 {
      continue
    }
    print(i)
  }
  for city in ["Montreal", "Quebec"] {
    print(city)
  }
  var k = 0
  while true {
    k++
    if k > 2 {
      break
    }
  }
  print(k)
}
// prints:
// 0
// 2
// Montreal
// Quebec
// 3
```

```binx-error
// error: `++` can't be used inside an expression
fn main() {
  var i = 0
  let j = i++
  print(j)
}
```

```binx-error
// error: cannot assign to this expression
fn main() {
  1 = 2
}
```

```binx-error
// error: expected an expression, found `=`
fn main() {
  for i in 0..=3 {
    print(i)
  }
}
```

```binx-error
// error: there's an extra `..` after number `0`
fn main() {
  let r = 0..3
}
```

```binx-error
// error: functions and types are declared at the top level
fn main() {
  type Inner {
    x: Int
  }
}
```

## 9. Expressions

### 9.1 Precedence and associativity

From lowest to highest precedence. Each level's operands are expressions of
the next higher level, except where the table says otherwise.

| Level | Operators | Associativity | Notes |
|---|---|---|---|
| 1 | `c ? a : b` | right | short `if`; `?` is `"?"t` |
| 2 | `v catch ...` | right | only after a complete value; section 9.3 |
| 3 | `??` `?:` | right | one level: `a ?: b ?? c` is `a ?: (b ?? c)` |
| 4 | `or` | left | |
| 5 | `and` | left | |
| 6 | `not` | prefix | may repeat: `not not x` |
| 7 | `==` `!=` `<` `<=` `>` `>=` | none | a second comparison is an error |
| 8 | `\|` | left | |
| 9 | `^` | left | |
| 10 | `&` | left | |
| 11 | `<<` `>>` | left | |
| 12 | `+` `-` `+%` `-%` | left | |
| 13 | `*` `/` `%` `*%` | left | |
| 14 | `-` `~` | prefix | may repeat; folds `-literal` (9.10) |
| 15 | `.name` `.name(...)` `[i]` `"?"p` | left (postfix) | |
| 16 | literals, names, calls `f(...)`, `( )`, lists, Maps, `if`, `match`, closures, `spawn` | | |

Consequences worth stating:

- `not` binds looser than comparisons: `not a == b` is `not (a == b)`. A
  `not` cannot appear as an operand of a comparison or arithmetic operator:
  `true == not false` is an error.
- Bit operators bind tighter than comparisons, as in Rust: `a & 1 == 1` is
  `(a & 1) == 1`.
- Unary minus binds looser than postfix: `-2.5.abs()` is `-(2.5.abs())`.
- Comparisons do not chain: `a < b < c` is an error ("comparisons cannot be
  chained").
- There is no unary `+` and no `**`.

```binx
fn main() {
  print(1 + 2 * 3, " ", 10 - 4 - 3, " ", 1 << 2 + 1, " ", 6 & 3 == 2)
  print(not 1 == 2, " ", true or false and false, " ", -2 * -3, " ", ~5)
  print(-2.5.abs(), " ", (-2.5).abs(), " ", 9223372036854775807 +% 1)
  let n = 0
  print(n > 0 ? "positive" : n < 0 ? "negative" : "zero")
}
// prints:
// 7 3 8 true
// true true 6 -6
// -2.5 2.5 -9223372036854775808
// zero
```

```binx-error
// error: comparisons cannot be chained
fn main() {
  print(1 < 2 < 3)
}
```

```binx-error
// error: expected an expression, found `not`
fn main() {
  print(true == not false)
}
```

```binx-error
// error: unexpected character `!`
fn main() {
  print(!true)
}
```

### 9.2 Expression grammar

```
Expr       = CatchExpr [ "?"t Expr ":" Expr ] ;
CatchExpr  = Coalesce [ { "catch" CatchBlock } "catch" CatchTail ] ;
CatchTail  = CatchBlock
           | CatchExpr ;                            (* anything else: a fallback value *)
CatchBlock = Block                                  (* "{" is the next token *)
           | IDENT Block                            (* IDENT then "{" *)
           | IDENT "(" IDENT ")" Block ;            (* IDENT starts with A-Z, then "(" IDENT ")" "{" *)
Coalesce   = OrExpr [ ( "??" | "?:" ) Coalesce ] ;
OrExpr     = AndExpr { "or" AndExpr } ;
AndExpr    = NotExpr { "and" NotExpr } ;
NotExpr    = "not" NotExpr | CmpExpr ;
CmpExpr    = BitOr [ CmpOp BitOr ] ;                (* followed by another CmpOp: error *)
CmpOp      = "==" | "!=" | "<" | "<=" | ">" | ">=" ;
BitOr      = BitXor { "|" BitXor } ;
BitXor     = BitAnd { "^" BitAnd } ;
BitAnd     = Shift { "&" Shift } ;
Shift      = Additive { ( "<<" | ">>" ) Additive } ;
Additive   = Multiplic { ( "+" | "-" | "+%" | "-%" ) Multiplic } ;
Multiplic  = Unary { ( "*" | "/" | "%" | "*%" ) Unary } ;
Unary      = ( "-" | "~" ) Unary | Postfix ;
Postfix    = Primary { "." IDENT [ "(" Args ")" ] | "[" Expr "]" | "?"p } ;
Primary    = INT | FLOAT | STRING | ISTRING | "true" | "false" | "none"
           | IDENT [ "(" Args ")" ]
           | "(" Expr ")"
           | ListLit | MapLit
           | IfExpr | MatchExpr | SelectExpr | Closure
           | "spawn" Unary ;                        (* Unary must be a call or method call *)
Args       = [ Arg { "," Arg } [ "," ] ] ;
Arg        = [ IDENT ":" ] Expr ;
ListLit    = "[" [ Expr { "," Expr } [ "," ] ] "]" ;
MapLit     = "{" { NL } [ Entry { { NL } "," { NL } Entry } [ { NL } "," ] ] { NL } "}" ;
Entry      = Expr ":" Expr ;
IfExpr     = "if" CondExpr Block [ { NL } "else" ( IfExpr | Block ) ] ;
MatchExpr  = "match" CondExpr Open { { NL } Arm } { NL } "}" ;  (* at least one Arm *)
SelectExpr = "select" "{" { { NL } SelectLine } { NL } "}" ;     (* section 9.19 *)
Arm        = Patterns "->" ( Block | ArmStatement ) [ "," ] ;
Closure    = "fn" "(" [ CParam { "," CParam } [ "," ] ] ")" [ "->" Type ]
             ( "=>" { NL } Expr | Block ) ;
CParam     = IDENT [ ":" Type ] ;
```

Inside `( )`, `[ ]`, call arguments, list items, Map entries and blocks,
condition mode is switched off (section 11.1).

### 9.3 `catch`

`catch` is recognised only where an operator could follow a complete value
(after a `Coalesce`). The parser looks at the tokens after `catch` to choose
the form:

| Tokens after `catch` | Form |
|---|---|
| `{` | `v catch { ... }`: any failure, unnamed |
| `IDENT {`, IDENT starts with `A`-`Z` | `v catch NotFound { ... }`: one kind of failure |
| `IDENT {`, otherwise | `v catch e { ... }`: any failure, bound to `e` |
| `IDENT ( IDENT ) {`, first IDENT starts with `A`-`Z` | `v catch NotFound(e) { ... }`: one kind, bound |
| anything else | `v catch fallback`: a fallback expression, itself a `CatchExpr` |

The block forms take the `{` only as the very next token (no line break
before it). Several may follow one another, on the line of the `}` before:
`v catch NotFound { } catch Invalid(e) { } catch e { }`. All of them handle
failures of `v`, never one that another's block lets out. Each kind stands
once, and one that handles every kind comes last. When the last one names a
kind too, the other kinds pass up to the caller. The fallback form can only
be the last one, and nests to the right: `a catch b catch c` is `a catch (b
catch c)`.

```binx
fn half(n: Int) -> Int! {
  if n % 2 != 0 {
    return error("{n} is odd")
  }
  n / 2
}

fn main() -> ! {
  let a = half(4) catch 0
  let b = half(5) catch e {
    print("caught: {e.message}")
    -1
  }
  let c = half(7) catch {
    -2
  }
  let d = half(9) catch Failed(e) {
    print(e.message)
    -3
  }
  let f = half(1) catch half(3) catch 6
  print(a, " ", b, " ", c, " ", d, " ", f)
}
// prints:
// caught: 5 is odd
// 9 is odd
// 2 -1 -2 -3 6
```

### 9.4 The short `if`

`c ? a : b` is the same as `if c { a } else { b }`. The `?` must be the
short-if token, so it needs whitespace before it. A `?` that touches the
condition is the postfix `?`; if a literal, a name, `true`, `false` or
`none` follows it, the parser reports "a short `if` needs a space before its
`?`". The condition is a `CatchExpr`; each branch is a full `Expr`, so the
operator is right-associative.

A short `if` may be split over lines: a line may end with the `?` (a
continuation token), and a line may start with `?` or `:` (section 3.2). A
line ending with `:` does not continue.

```binx
fn main() {
  let total = 50
  let fee = total >= 40
    ? 0
    : 9
  let tip = total >= 40 ?
    5
    : 1
  print(fee, " ", tip)
}
// prints:
// 0 5
```

```binx-error
// error: a short `if` needs a space before its `?`
fn main() {
  let n = 1
  print(n > 0? "yes" : "no")
}
```

### 9.5 `if`

`if` is an expression. The condition is parsed in condition mode and needs
no parentheses (parentheses are allowed, as in any expression). The `{` may
be on the line after the condition. `else` may follow the `}` on the same
line or on a later line (blank lines between are skipped). `else if`
chains are nested `if` expressions. There is no `elif`, `elseif` or `elsif`.

When `if` begins a statement, it is an expression statement, so an `if`
followed on the same line by an operator continues as an expression: `if c
{ 1 } else { 2 } + 1` is `(if ...) + 1`.

```binx
fn sign(n: Int) -> String {
  if n < 0 {
    "negative"
  }
  else if (n == 0)
  {
    "zero"
  } else {
    "positive"
  }
}

fn main() {
  let x = if sign(-3) == "negative" { 10 } else { 20 } + 1
  print(sign(4), " ", x)
}
// prints:
// positive 11
```

```binx-error
// error: BinX has no `elif`
fn main() {
  let x = 1
  if x == 1 {
    print(x)
  } elif x == 2 {
    print(x)
  }
}
```

### 9.6 Literals and names

Integer, float and string literals are described in section 4. `true` and
`false` are the Bool literals; `none` is the empty optional. A plain
identifier is a variable, a function used as a value, an enum case without
fields, or a module name before `.`.

### 9.7 List literals

`[a, b, c]`, with an optional trailing comma. Line breaks inside are ignored
by the lexer. `[]` is the empty list.

### 9.8 Map literals

`{k: v, ...}`, with an optional trailing comma. Newlines are allowed after
`{`, after each entry, around each comma, and before `}`. A newline between
a key and its `:` is also accepted (the lexer drops a `NL` before `:`), but
a line may not end with the `:`. `{}` is the empty Map. In condition mode a
Map literal must be in parentheses (section 11.1).

```binx
fn main() {
  let population = {
    "Montreal": 1_762_949,
    "Laval": 438_366,
  }
  let empty: Map[String, Int] = {}
  let codes = [514, 418, 450,]
  print(population.len(), " ", empty.len(), " ", codes[1])
}
// prints:
// 2 0 418
```

### 9.9 Calls and named arguments

A call is an identifier followed directly by `(`: `f(a, b)`. Each argument
may carry a label, `name: value`; the label is recognised when an
identifier is followed by `:` at the start of an argument. The grammar
accepts labels in every call; the checker allows them only when creating a
value of a record type or an enum case. A value of a record type is created
by calling the type's name: there is no `Type { field: value }` syntax.

What an index, a call or a method call gives can be called too, when it's a
function: `checks[0](5)`, `maker()(5)`. So can a field that holds one:
`rule.test(5)`. A type's method comes before a field of the same name. A
parenthesised callee such as `(f)(1)` is not a call: the `(` after `)` is
left over.

```binx
type City {
  name: String
  population: Int
}

fn main() {
  let a = City(name: "Quebec", population: 549_459)
  let b = City("Gatineau", 291_041)
  print(a.name, " ", b.population)
}
// prints:
// Quebec 291041
```

```binx
fn above(limit: Int) -> fn(Int) -> Bool {
  fn(x) => x > limit
}

fn main() {
  let checks = [above(0), above(10)]
  print(checks[1](5), " ", above(3)(5))
}
// prints:
// false true
```

```binx-error
// error: this is Int, not a function: it can't be called
fn main() {
  let ages = [18, 65]
  print(ages[0](1))
}
```

A name followed by a value on the same line, with no operator between them,
gets a specific message:

```binx-error
// error: `print` is missing its parentheses
fn main() {
  print "Laval"
}
```

### 9.10 Unary operators

`-x` negates and `~x` flips every bit. Both are prefix and may repeat.
When `-` is directly followed by an integer, big-integer or float literal,
and that literal is not followed by `.` or `[`, the parser folds the two
into one negative literal. This is how `-9223372036854775808` is written.
Otherwise `-` applies to the whole following unary expression, postfix
operators included.

Logical negation is the keyword `not` (level 6). `!` before a value is an
error.

### 9.11 Postfix operators

- `e.name` reads a field, or names a member of a module.
- `e.name(args)` calls a method: a function whose first parameter receives
  `e` (or a module's function, when `e` is a module name).
- `e[i]` indexes a list, a Map or another indexable value. Line breaks inside
  the brackets are ignored.
- `e?` (the postfix `?`, touching `e`) passes an error up to the caller.

A chain of calls can go over several lines: a line that starts with `.`
continues the previous one (section 3.2). A postfix `?` stays at the end of
its line, touching the value; at the start of a line, `?` is the short `if`.

```binx
type User {
  name: String
}

fn find(id: Int) -> User! {
  if id < 0 {
    return error("no user {id}")
  }
  User("Ana")
}

fn main() -> ! {
  let n = find(1)?
    .name
    .len()
  print(n, " ", find(2)?.name)
}
// prints:
// 3 Ana
```

### 9.12 Methods

`x.f(a, b)` is the method form of a call. The grammar does not distinguish
method calls on values from calls to another module's function
(`math.pi()`) or to a function of a type (`Order.find(1)`); the checker does.

### 9.13 `match`

```
MatchExpr = "match" CondExpr Open { { NL } Arm } { NL } "}" ;
Arm       = Patterns "->" ( Block | ArmStatement ) [ "," ] ;
```

- The scrutinee is parsed in condition mode.
- A `match` needs at least one arm ("`match` needs at least one arm").
- **Block arm.** If the token after `->` is `{`, the arm's body is a block.
  After its `}` must come a line break, a `,` or the `}` of the `match`.
- **One-statement arm.** Otherwise the body is one statement (any form of
  section 8, including `return` and assignment). It ends at a line break,
  at `}`, or at a `,`.
- Arms are separated by line breaks or by `,`.
- `=>` instead of `->` is an error.

`match` is an expression. Its value, when used, is the value of the arm that
runs.

```binx
enum Payment {
  Cash
  Card(last4: String, cents: Int)

  fn describe(self) -> String {
    match self {
      Cash -> "cash"
      Card(last4, _) -> "card ending {last4}"
    }
  }
}

fn main() {
  let n = -1
  match n {
    -1 -> print("minus one"), 0 -> print("zero")
    _ -> print("other")
  }
  let o: Int? = 4
  match o {
    some(v) -> {
      print(v)
    }
    none -> {}
  }
  let code = match "Laval" {
    "Montreal" -> 514
    'Laval' -> 450
    _ -> 0
  }
  print(code, " ", Card("4242", 1250).describe())
}
// prints:
// minus one
// 4
// 450 card ending 4242
```

```binx-error
// error: `match` needs at least one arm
fn main() {
  match 1 {
  }
}
```

```binx-error
// error: expected the next arm, found `_`
fn main() {
  match 1 {
    1 -> { print("one") } _ -> print("other")
  }
}
```

### 9.14 Closures

A closure is `fn` followed directly by `(`. Its parameters may omit their
types (the checker then needs them from context). An optional `-> Type`
gives the result type. The body is either `=> Expr` (line breaks after `=>`
are skipped) or a block (its `{` may be on the next line).

The expression after `=>` cannot be followed by `=`, `+=` or `-=` ("after
`=>` comes the closure's result, which can't be an assignment"). A
parameter written `x Int` (without `:`) is an error ("put `:` between `x`
and its type").

```binx
fn apply(f: fn(Int) -> Int, x: Int) -> Int {
  f(x)
}

fn main() {
  let double = fn(x: Int) => x * 2
  let add = fn(a: Int, b: Int) -> Int {
    a + b
  }
  let later = fn(x: Int) =>
    x + 100
  let typed = fn(x: Int) -> Int => x - 1
  let r = apply(fn(x: Int) -> Int {
    let y = x + 1
    y * 2
  }, 3)
  print(double(4), " ", add(1, 2), " ", later(1), " ", typed(1), " ", apply(fn(x) => x * x, 3), " ", r)
}
// prints:
// 8 3 101 0 9 8
```

```binx-error
// error: `fn helper` declares a function, which goes at the top level
fn main() {
  fn helper() {
  }
}
```

### 9.15 Assertions

`assert(...)` and `assert_eq(...)` look like calls, but the parser rewrites
them, so their shape is part of the grammar:

- `assert(cond)` or `assert(cond, message)`: one or two arguments.
- `assert_eq(actual, expected)`: exactly two arguments.
- Neither takes labelled arguments.

```binx
fn main() {
  assert(1 < 2)
  assert(2 > 1, "two is more than one")
  assert_eq(1 + 1, 2)
  print("ok")
}
// prints:
// ok
```

```binx-error
// error: `assert_eq` takes two values
fn main() {
  assert_eq(1)
}
```

### 9.16 `spawn`

`spawn` has a statement form, `spawn Expr`, and an expression form,
`spawn Unary`, whose value is the new process. In both, the operand must be
a call or a method call ("`spawn` needs a function call").

```binx
fn work(n: Int) {
  print(n)
}

fn main() {
  spawn work(1)
  let p = spawn work(2)
  let _ = p
}
```

```binx-error
// error: `spawn` needs a function call
fn main() {
  spawn 1 + 2
}
```

### 9.17 Interpolated strings

Each `{...}` part of an `ISTRING` is parsed on its own, as one `Expr`, with
condition mode off. See 4.5.

### 9.18 How deep code can be nested

Blocks, `match` arms, parentheses, brackets, Maps, calls, `not` and `-` can be
inside one another up to 1,000 levels. A chain, where each step holds the one
before it (`a + b + c`, `a and b`, `a ?? b ?? c`, `c ? a : d ? b : e`,
`x.f().g()`, `else if`), can have 20,000 steps, counting what is inside each.
Strings can be inside the values of other strings 100 times. Past that, the
parser reports an error at the place ("the code is nested more than 1000 levels
deep here", "a chain of more than 20000 steps ends here", "strings are inside
one another more than 100 times here"). In the playground, which runs in a
browser's smaller stack, the limits are 50 levels and 200 steps.

### 9.19 `select`

```
SelectExpr = "select" "{" { { NL } SelectLine } { NL } "}" ;
SelectLine = [ IDENT "=" ] Expr "->" ArmBody
           | "after" Expr "->" ArmBody ;
ArmBody    = ( Block | ArmStatement ) [ "," ] ;
```

- `select` isn't a keyword: the identifier `select` begins a `SelectExpr` when
  a `{` follows it and a value may stand there.
- The `Expr` of a line without `after` must be a call of `receive` without
  arguments: "a line of `select` receives from a channel".
- `after` begins a time limit unless a `.`, `=`, `[` or `->` follows it. There
  is at most one, on any line.
- At least one line receives: "`select` needs at least one channel".
- An `ArmBody` ends as that of a `match` (section 9.13).

`select` is an expression, as `match` is: its value, when used, is that of the
line that runs.

```binx
fn main() {
  let words: Channel[String] = channel()
  let stop: Channel[Bool] = channel()
  words.send("latte")
  let heard = select {
    stop.receive() -> "stopped"
    w = words.receive() -> w ?? "closed"
    after 1_000 -> {
      "nothing"
    }
  }
  print(heard)
}
```

## 10. Patterns

```
Patterns = Pattern { "," { NL } Pattern } ;
Pattern = "_"
        | "none"
        | "true" | "false"
        | STRING                                   (* plain, either quote *)
        | [ "-" ] INT                              (* see below *)
        | "some" "(" ( IDENT | Pattern ) ")"       (* see below *)
        | "ok" "(" Pattern ")"                     (* see below *)
        | "err" "(" CASE ")"                       (* one kind of failure *)
        | IDENT [ "(" [ IDENT { "," IDENT } [ "," ] ] ")" ] ;
```

- **Integers.** A decimal, hex or binary literal. Without `-` it must be at
  most 2^63 - 1; with `-` it may be 2^63. Float literals and big integers
  are not patterns.
- **Strings.** Plain string literals only; an interpolated string is not a
  pattern.
- **`some(name)`** binds the value inside an optional. A name that starts with
  a lowercase letter, or `_`, is a new variable. Anything else is a pattern
  that the value must fit: `some("a")`, `some(-1)`, `some(true)`,
  `some(Paid)`, `some(Circle(r))`. `some(none)` and `some(some(x))` are errors.
- **`ok(some(d))`**, `ok(none)`, `ok("a")`, `ok(Paid)`: what a result must
  hold, as in `some(...)`. `ok(name)` binds the value.
- **`err(NotFound)`**, a `CASE` being an identifier that starts with a capital,
  is a failure of that kind. `err(e)` binds the error.
- **Cases.** `Name` matches an enum case without reading its fields, and
  `Name(a, b)` binds its fields in order; `_` skips one. The bindings are
  identifiers only. The names `ok` and `err` used to match results are case
  patterns to the grammar.
- **Several patterns**, separated by commas, share one arm: `"sat", "sun" ->`.
  The arm means the same as one arm per pattern, in that order, each with the
  same body. When there are several, none of them may bind a name (`_` is
  allowed). A comma after the last one is an error.
- There are no ranges or guards, no patterns inside a case's fields, no
  `1 | 2`, and no qualified case names (`m.Case`).

```binx
fn main() {
  let x = 0x10
  match x {
    16 -> print("sixteen")
    _ -> print("other")
  }
}
// prints:
// sixteen
```

```binx-error
// error: expected a pattern, found number `1.5`
fn main() {
  match 1.5 {
    1.5 -> print("x")
    _ -> print("y")
  }
}
```

```binx-error
// error: several patterns are separated by commas
fn main() {
  match 1 {
    1 | 2 -> print("small")
    _ -> print("big")
  }
}
```

```binx-error
// error: `some(...)` always holds a value: there's no optional in it
fn main() {
  let o: Int? = 1
  match o {
    some(none) -> print("nothing")
    _ -> print("other")
  }
}
```

## 11. Ambiguities and how they are resolved

### 11.1 `{` after a condition: block or Map

After `if`, `while`, `for ... in` (both ends of a range) and `match`, the
expression is parsed in *condition mode*. In condition mode, a `{` where a
primary expression is expected is an error ("a Map here needs
parentheses"), so the first `{` after the condition always opens the
block. Condition mode is switched off inside `( )`, `[ ]` (list literals),
call and method arguments, Map literals, blocks (including closure bodies
and `catch` blocks) and string interpolations. Because records are built
with call syntax, there is no struct-literal ambiguity.

```binx
fn main() {
  if ({"Montreal": 1}).len() == 1 {
    print("one city")
  }
}
// prints:
// one city
```

```binx-error
// error: a Map here needs parentheses
fn main() {
  if {"Montreal": 1}.len() == 1 {
    print("one city")
  }
}
```

### 11.2 `{` after a `match` arm's `->`: block or Map

After `->`, a `{` always starts a block. An arm whose value is a Map
literal must put it in parentheses.

```binx
fn zones(n: Int) -> Map[String, Int] {
  match n {
    1 -> ({"Montreal": 514})
    _ -> ({"Quebec": 418})
  }
}
```

```binx-error
// error: there's an extra `:` after string
fn zones(n: Int) -> Map[String, Int] {
  match n {
    1 -> {"Montreal": 514}
    _ -> {}
  }
}
```

### 11.3 `{` at the start of a statement

A statement starting with `{` is an expression statement whose expression
is a Map literal. There is no bare block.

```binx-error
// error: expected `:` between a key and its value in a Map
fn main() {
  {
    print(1)
  }
}
```

### 11.4 `catch NAME {` in a condition

`catch` followed by an identifier and `{` is always the block form (9.3),
even in a condition. So `if f() catch fallback {` takes `fallback { ... }`
as the catch handler, and the `if` then has no block. Write
`if (f() catch fallback) {`.

```binx-error
// error: expected `{` to start the `if`
fn parse(s: String) -> Bool! {
  if s == "" {
    return error("empty")
  }
  true
}

fn main() {
  let fallback = false
  if parse("x") catch fallback {
    print("parsed")
  }
}
```

### 11.5 `?`: short `if`, error passing, or optional type

Decided by the lexer from the preceding character (section 4.6), and in
types both forms mean "optional". A `?` at the start of a line is the
short-if `?`, and it joins the line to the previous one (section 3.2).

### 11.6 Line break before an operator

A line break ends a statement unless the line ends with a continuation token
or is inside `( )` or `[ ]` (section 3). A line starting with an operator
does not continue the previous line; it is parsed as a new statement. A
line starting with `-` or a value is therefore a new expression statement,
not a continuation, and an error unless it is the block's result (its value
goes nowhere):

```binx-error
// error: the result of this line goes nowhere
fn main() {
  let a = 3
  let b = a
    - 1
  print(b)
}
```

In parentheses both lines are one expression:

```binx
fn main() {
  let a = 3
  let b = (
    a
    - 1
  )
  print(b)
}
// prints:
// 2
```

Only `?`, `:` and `.` at the start of a line join it to the previous one.

### 11.7 `[` after a type name versus indexing

Type arguments (`List[Int]`) appear only in type positions: after `:` in
`let`, `var`, parameters and fields, after `->`, and inside other types.
There is no generic-call syntax in expressions, so in an expression `x[...]`
is always indexing. `List.filled(3, 0)` is a method-style call on the name
`List`.

### 11.8 `-` and `.` after a number literal

`1.5` is a float only when a digit follows the point; otherwise `.` is a
separate token, so `0..10`, `7.to_float()` and `2.5.round()` work as
expected. `-2.abs()` is `-(2.abs())`: the negative literal is folded only
when no `.` or `[` follows it.

### 11.9 Reserved words used as labels

A reserved word is accepted as a label (`select: 1`) because of its
surrounding tokens (section 4.2), not because of what the parser later
decides the construct is. One consequence: a reserved word declared as a
closure parameter (`fn(select: Int) => ...`) is not refused at the
declaration, but every use of it in the body is.
