# Editors and autocomplete

BinX's editor support comes from the compiler itself: `binx lsp` is a language server, and every editor that speaks the Language Server Protocol uses it. The [playground](https://binx-lang.org/playground) runs the same code in your browser. So the errors, suggestions and types you see while typing are exactly what `binx check` and `binx build` will say.

## What you get

| | |
|---|---|
| **Errors as you type** | The same errors as `binx check`, on the text you haven't saved yet. The first mistake of every function shows, not only the first of the file. Unused names show faded. An error in another file of the program shows on that file. |
| **Autocomplete** | What fits where you're writing comes first: an enum's cases where one is expected, the fields of a type you're making. Then names in scope, fields and methods after a `.` (after a call too), a module's functions and cases after `time.`, keywords, and the values some text takes, like time zone names inside `time.zone("...")`. [Details below](#autocomplete). |
| **Help with a call** | Inside the parentheses: what the function takes, which value you're writing, and its documentation. |
| **Warnings** | Things that compile but probably aren't what you meant, like a time zone your computer doesn't have. [Details below](#warnings). |
| **Hover** | The type of anything under the cursor (`city: String`), a function's signature and the comment above it, and what it can fail with ("Can fail with `NotFound` (line 17)"). |
| **Go to definition** | Functions, types, enum cases, fields, variables and parameters, in your files, your packages and the standard library. |
| **Format document** | `binx fmt`. |

## Setting it up

First install binx and check that `binx --version` works in a terminal. Then find your editor here:

| Editor | Colors | Errors, autocomplete, formatting |
|---|---|---|
| [VS Code, Cursor](#vs-code-and-cursor) | yes | yes |
| [PhpStorm, IntelliJ IDEA and the other JetBrains IDEs](#phpstorm-intellij-idea-and-the-other-jetbrains-ides) | yes | yes |
| [Sublime Text](#sublime-text) | yes | yes |
| [Neovim](#neovim) | not yet | yes |
| [Helix](#helix) | not yet | yes |
| [Zed](#zed) | not yet | not yet |

The files for VS Code, JetBrains and Sublime Text are in one repository. Get it once:

```sh
git clone https://github.com/binx-lang/editors
```

**If the errors never show**, your editor probably can't find `binx`: a program opened from the Dock doesn't always see what your terminal sees. Run `which binx` in a terminal, and use the full path it prints instead of `binx` in the steps below.

### VS Code and Cursor

The extension is built from the repository, which needs [Node.js](https://nodejs.org):

```sh
cd editors/vscode
npm install
npm run package
code --install-extension binx.vsix
```

For Cursor, the last line is `cursor --install-extension binx.vsix`. Without those commands in your terminal, open the command palette, run **Extensions: Install from VSIX...** and choose `binx.vsix`.

Open a `.bx` file, and it works. If `binx` isn't found, set **`binx.path`** in the settings to its full path. After updating binx, run **BinX: Restart the language server** from the command palette.

### PhpStorm, IntelliJ IDEA and the other JetBrains IDEs

Two parts, both in **Settings**.

**The colors:**

1. Open **Editor | TextMate Bundles**.
2. Click **+** and choose the folder `editors/vscode`. JetBrains IDEs can read the colors of a VS Code extension, so there's nothing to build.

**Errors, autocomplete and formatting:**

1. In **Plugins**, install **LSP4IJ** (by Red Hat, free), and restart the IDE.
2. Open **Languages & Frameworks | Language Servers (LSP4IJ)** and click **Import...**.
3. Choose the folder `editors/jetbrains`. It fills in the name, the command (`binx lsp`) and the files it's for (`*.bx`). Confirm.
4. Open a `.bx` file.

### Sublime Text

**The colors:**

1. Choose **Preferences > Browse Packages...**. A folder opens.
2. Copy `editors/sublime/binx.tmLanguage` into its `User` folder.

**Errors, autocomplete and formatting:**

1. Open the command palette, run **Package Control: Install Package** and choose **LSP**. (Without Package Control, run **Install Package Control** first.)
2. In the command palette, run **Preferences: LSP Server Configurations**, and write this in the file on the right:

```json
{
  "binx": {
    "enabled": true,
    "command": ["binx", "lsp"],
    "selector": "source.binx"
  }
}
```

Open a `.bx` file. `binx` shows on the left of the status bar when it's running. The colors have to be there first: they are what tells Sublime Text that a file is BinX.

### Neovim

Version 0.11 or later. Put this in your `init.lua` (`~/.config/nvim/init.lua`):

```lua
vim.filetype.add({ extension = { bx = "binx" } })
vim.lsp.config("binx", { cmd = { "binx", "lsp" }, filetypes = { "binx" }, root_markers = { "binx.json" } })
vim.lsp.enable("binx")
```

`:checkhealth vim.lsp` says whether it's running.

### Helix

Put this in `~/.config/helix/languages.toml`:

```toml
[language-server.binx]
command = "binx"
args = ["lsp"]

[[language]]
name = "binx"
scope = "source.binx"
file-types = ["bx"]
comment-token = "//"
language-servers = ["binx"]
```

`hx --health binx` says whether it finds the server.

### Zed

Not yet. Zed takes a new language only through an extension made for Zed, and BinX doesn't have one yet.

### Another editor

If it speaks the Language Server Protocol, give it three things: the command `binx lsp`, which talks over standard input and output; the files `*.bx`; and `binx.json` as the file that marks a project's folder.

**The playground** needs nothing: open it and type.

## Autocomplete

Suggestions appear as you type a name, and right after a `.`. Press **Ctrl+Space** to ask for them anywhere. **Enter** picks the highlighted one (in VS Code, **Tab** too), **Escape** closes the list.

### What fits there

Where only some values make sense, they come first, written the way your file has to write them. The list opens by itself after a `(`, a `,`, a `"` or a space:

| Where | Offered first |
|---|---|
| A parameter that takes an enum: `inflect.language(` | its [texts](language.md#an-enum-as-text): `"en"`, `"pt-BR"`...; a case that has no text of its own by its name, `kit.Small` |
| Inside the quotes: `inflect.language("` | the same texts; `"br` finds `pt-BR` too |
| A list of them: `mime.only([` | each one |
| A field: `Order(status: `, `order.status = ` | the cases of its enum |
| A comparison: `if order.status == ` | the same |
| `let status: Status = `, and `return ` | the same |
| `match order.status {` | the cases that aren't there yet |
| A type you're making: `Order(` | its fields, as `city: `, without those already given |

So a package that takes an enum needs no list of words to remember.

### Names

Typing a name offers, in this order:

1. the variables and parameters in scope at the cursor (`let city = ...` above it), with their types;
2. your functions and types, and the cases of your enums;
3. the modules you imported (`time`, `http`);
4. the built-in functions (`print`, `assert`, `channel`...);
5. the keywords (`fn`, `match`, `return`...).

### After a dot

What follows a `.` depends on what's before it:

| Before the dot | Offered | Example |
|---|---|---|
| A module you imported | Its functions, its types, and the cases of its enums | `time.` → `now`, `zone`, `date_time_in`, `Time`, `Zone`... |
| A call, or several | The fields and methods of what it gives, over several lines too | `http.routes().` → `get`, `post`, `serve`...; `find(1)?.` → an `Order`'s |
| Text (`String`) | Its methods, with their types | `city.` → `upper() -> String`, `split(String) -> List[String]`, `contains(String) -> Bool`... |
| A number | Its methods | `n.` → `to_float() -> Float`, `to_decimal() -> Decimal` |
| A list | Its methods, with their types (`join` for a list of text, `to_bytes` for a `List[Byte]`) | `names.` → `sort()`, `contains(String) -> Bool`, `pop() -> String?`... |
| A map | `len`, `has`, `remove`, `keys`, `values` | `ages.` → `keys() -> List[String]` |
| A channel | `send`, `send_within`, `receive`, `receive_within`, `close` | |
| One of your types | Its fields and its methods; after a field, that field's own | `f.` → `code: String`, `seats: Int`, `describe`; `f.code.` → `upper`... |
| A standard-library type | Its fields and its methods | `t.` (a `time.Time`) → `in_zone`, `add_days`, `is_weekend`, `format`... |

Only what you can actually call that way is offered. For example, `time` has helpers that take a number first, but `n.floor_div(...)` isn't valid code, so they aren't suggested after a number.

### While the code doesn't compile

While you type, the file usually has an error (`city.u` isn't finished). Suggestions then come from **the last version that compiled**, at the matching place:

- on a line that already existed, the same position in that version;
- on a new line, right after the last line above it that hasn't changed, so the variables declared above are offered.

So suggestions keep working while you type. Two limits follow from this:

- If the file has never compiled since you opened it, only keywords and built-in functions are offered. Fix the first error, and everything comes back.
- A variable declared on a line you're still writing isn't offered until that line compiles once (for example, after you finish it and the error underline goes away).

### Time zone names

Inside the quotes of `time.zone("...")`, the suggestions are the time zones of **your computer** (the same files the program reads):

- type the start of the name: `amer` offers `America/...`, in any capitals;
- or, from three letters, any part of it: `montreal` offers `America/Montreal`, `paulo` offers `America/Sao_Paulo`.

Picking one writes the official spelling. The names come from `/usr/share/zoneinfo` (or the folder in `ZONEINFO`), and the editor only offers names that exist there.

The playground has no zone files and can only use `"UTC"`, so that's the only name it offers there.

Text anywhere else gets no suggestions, so typing a message inside `print("...")` is never interrupted.

## Warnings

A warning is something that compiles but is likely a mistake. It's underlined differently from an error (yellow, not red), and the program still builds and runs.

**A time zone your computer doesn't have**: `time.zone("America/Montreall")` shows

```
this computer has no time zone "America/Montreall"
did you mean "America/Montreal"?
```

It's a warning, not an error, because the program will read the zone files of the computer it **runs** on, which may differ from yours. A server with fewer zones, or a container without `/usr/share/zoneinfo`, would fail there with `NotFound` instead ([Where the zone files come from](stdlib.md#time-dates-durations-and-waiting)).

Only names written directly in the code are checked. A name from a database or a form (`time.zone(user.tz)`) can only be checked when the program runs, so handle its `NotFound`: `time.zone(user.tz) ?? time.zone("UTC")?`.

## The playground

The playground gives the same errors, warnings and suggestions as an editor, made by the same compiler code running in your browser (WebAssembly). Its differences:

- one file only, so `import` works for the standard library but not for packages;
- no time zone files (only `"UTC"`), and no networking (`net`, `http.serve`);
- programs run in BinX's interpreter, with the same results as the compiled program.

## When it doesn't work

| What you see | What to do |
|---|---|
| VS Code: "couldn't start `binx lsp`" | binx isn't installed or isn't on the `PATH` VS Code sees. Set `binx.path` to the full path (`which binx` in a terminal gives it) |
| Only keywords are suggested | The file hasn't compiled since it was opened. Fix the first error in the Problems panel |
| No time zone names inside `time.zone("` | Your computer has no zone files where binx looks. Install `tzdata`, or set `ZONEINFO` to a folder of zone files (for VS Code, before starting it) |
| Suggestions or errors look out of date after updating binx | Restart the language server (**BinX: Restart the language server** in VS Code) |
| Something the editor says differs from `binx check` | That's a bug: please report it with the file |

## How it works

`binx lsp` and the playground call the same functions of the compiler (`src/ide.rs`): it parses and type-checks the program as `binx check` does, keeps the last version that compiled, and answers from it. The tests check both what's suggested and where (on a new line, after a dot, inside text), so the editor, the playground and the compiler stay in step.
