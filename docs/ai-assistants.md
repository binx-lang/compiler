# Writing BinX with an AI assistant

BinX is new, so AI assistants haven't learned it from the internet the way they know older languages. Left alone, they guess: they write `&&`, `null` or `try`, call functions that don't exist, and print values BinX can't print. BinX gives them two things so they write it well:

- **Skills**: instructions the assistant reads before it writes BinX: how the language works, the rules newcomers get wrong, how to tune a program, and how PHP and Laravel code maps to BinX. Every example in them is run by BinX's tests, so they can't teach what the compiler refuses.
- **An MCP server**: `binx mcp` lets the assistant check, run, format and test the code it writes, read the compiler's exact messages, and search these docs, instead of guessing.

Use both: the skills make the first draft right more often, and the MCP server lets the assistant fix what's left by itself.

For the [official packages](https://binx-lang.vercel.app/packages), the site has a page for each that an assistant can read before it uses one: what it's for, how to add it, an example, and every function and type. Start from [llms-packages.txt](https://binx-lang.vercel.app/llms-packages.txt), all of them in short, or [llms.txt](https://binx-lang.vercel.app/llms.txt), the language and the list. An assistant without the internet reads the package's README, which `binx add` puts on your computer.

When an assistant guesses all the same, the compiler answers with what exists: `http.get(url).header(...)` is told to write `http.with_headers({...}).get(url)`, and `limit.per_minute(5)` in a file without `import limit` learns that it's an official package, and which command brings it.

## Set it up

For [Claude Code](https://claude.com/claude-code):

```sh
binx skills install                 # the skills, for every project (~/.claude/skills)
claude mcp add binx -- binx mcp     # the MCP server
```

- `binx skills install --project` puts the skills in this project's `.claude/skills` instead, to commit them for your team.
- `binx skills install --dir <folder>` writes them anywhere, for assistants that read skills from another folder.
- `binx skills list` shows what each skill is for.

Any assistant that speaks [MCP](https://modelcontextprotocol.io) can use the server: point it at the command `binx mcp` (no arguments, standard input and output). For example, in a JSON configuration:

```json
{
  "mcpServers": {
    "binx": {"command": "binx", "args": ["mcp"]}
  }
}
```

The skills and the docs are built into `binx`, so they always match the version you have. After `binx self-update`, run `binx skills install` again.

## The skills

| Skill | The assistant reads it when |
|---|---|
| `binx` | Writing, reading or fixing any BinX code: the workflow (check, format, test), the rules newcomers get wrong, errors and failure kinds, types, processes, the web server, tests and settings. It comes with the docs in `references/`, read only when needed. |
| `binx-tuning` | A program should be faster or smaller, or someone compares BinX with C, Rust or Go: which build mode fits which program, the per-function settings, memory limits, and how to measure first. |
| `binx-from-php` | Porting PHP or Laravel code, or helping a PHP developer: syntax side by side, classes to types, exceptions to failure kinds, and what to use for routes, validation, queues and Eloquent. |

## The MCP server's tools

| Tool | What it does |
|---|---|
| `check` | Type-checks a file or code sent as text, and gives the compiler's errors exactly as it prints them, each with its line and help. |
| `run` | Builds and runs a program, and gives its exit code, output, the time it took and the most memory it used. Programs that don't end are stopped after a time limit (10 seconds unless the call says otherwise, at most 300). It takes arguments, standard input and build flags such as `--no-preempt`. |
| `format` | Formats code the one standard way, keeping every comment. |
| `test` | Runs `binx test` on a file, a folder or the whole project. |
| `failures` | `binx check --failures`: which kinds of failure each function can give, where they're handled, and what can stop the program. |
| `docs` | The list of topics, a whole topic (`language`, `stdlib`, `concurrency`, `errors`, `cli`, `testing`, `packages`, `settings`, `from-php`, `security`), or every section that mentions some words. |

Every tool runs your `binx` as a separate program in the folder the server was started in, so the assistant sees what you would see, and a program that crashes or never ends can't stop the server. Code sent as text is written to a temporary folder (as `main.bx`) that's removed when the server stops.

**What the assistant can do with it:** the same as you can in your project's folder. `run` builds and runs programs, which can read and write files and use the network like any program you run, and `format` with a path changes that file. Review what an assistant runs, as you would with any tool that runs code.
