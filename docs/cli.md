# Command line

```
binx build <file.bx> [-o <output>] [--emit-asm] [--unchecked]
binx run   [--unchecked] <file.bx> [program arguments...]
binx check <file.bx>
binx --version
```

## `binx build`

Compiles a program, and every module it imports, into a native executable.

```sh
binx build app.bx                 # writes ./app
binx build app.bx -o bin/server   # chooses the output path
```

| Flag | Meaning |
|---|---|
| `-o <path>` | Where to write the executable. The default is the source file's name without `.bx`, in the current folder. |
| `--emit-asm` | Also writes the generated ARM64 assembly next to the output, as `<output>.s`. Useful for seeing what the compiler produces, and for compiler work. |
| `--unchecked` | Leaves the integer-overflow and list-bounds checks out of your code (not the standard library). Faster for number-heavy loops, but overflow wraps and a bad index corrupts memory. Read [security.md](security.md#--unchecked-speed-in-exchange-for-safety) before using it. |

Flags can come in any order around the file name. The result is a single self-contained executable of about 35 KB for small programs, with nothing to install alongside it.

## `binx run`

Compiles to a temporary executable, runs it, then deletes it. The exit status is the program's own.

```sh
binx run app.bx
binx run --unchecked app.bx
binx run app.bx first second      # arguments after the file go to the program
```

`--unchecked` must come **before** the file name here, because everything after the file belongs to the program.

## `binx check`

Type-checks a program and everything it imports without producing any code. It prints `ok: <file>`, or the first error. It's quick, so it works well in an editor's save hook.

## Exit statuses

**From the compiler:**

| Status | Meaning |
|---|---|
| 0 | Success |
| 1 | A compile error in your program (printed with file, line and a hint), or a file that couldn't be read or written |
| 2 | Wrong command-line usage (the usage text is printed) |

**From a compiled program:**

| Status | Meaning |
|---|---|
| 0 | `main` returned normally |
| 101 | A panic in `main`, or a deadlock |

## Environment variables for compiled programs

| Variable | Meaning |
|---|---|
| `BINX_WORKERS=N` | Number of worker threads running processes (1 to 256). The default is the number of CPU cores. `BINX_WORKERS=1` runs everything on one thread, which is handy for checking that a program doesn't depend on parallel timing. |

## Error output

Compile errors show the file, the line, the exact spot and usually a fix:

```
error: cannot change `x`: it was declared with `let`
 --> app.bx:3:3
  |
3 |   x = 2
  |   ^
  = help: declare it with `var x = ...` if it needs to change
```

When printing to a terminal, the output is coloured.
