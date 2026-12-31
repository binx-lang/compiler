#!/bin/sh
# What a release's page says: the newest version's introduction in the
# changelog, how to install it, and where the whole list is. (The list itself
# can be longer than the 125,000 characters GitHub takes.)
set -eu
cd "$(dirname "$0")/.."
awk '/^## /{n++; next} n==1 && /^### /{exit} n==1' CHANGELOG.md
cat <<'END'
## Install it

```sh
curl -fsSL https://binx-lang.vercel.app/install.sh | sh
```

Or download the file for your computer below, check it with its `.sha256`, make it executable (`chmod +x`) and put it in a folder of your `PATH`. BinX is one file.

| File | For |
|---|---|
| `binx-macos-arm64` | Macs with Apple Silicon (M1 or newer) |
| `binx-linux-arm64` | Linux on 64-bit ARM |
| `binx-linux-x86_64` | Linux on Intel and AMD |

Everything that's in it: [the changelog](https://github.com/binx-lang/compiler/blob/main/CHANGELOG.md).
END
