#!/bin/sh
# What changed in the newest version, from CHANGELOG.md, up to "### Everything that changed":
# for a release's page, with how to install it. With --tag, only the changes, for the message
# of the version's tag:
#
#   ci/release-notes.sh --tag | git tag -a v0.1.0 --cleanup=whitespace -F -
set -eu
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
first=$(grep -m 1 '^## ' CHANGELOG.md)
case "$first" in
  "## $version"*) ;;
  *) echo "CHANGELOG.md begins with \"$first\", and Cargo.toml says $version" >&2; exit 1 ;;
esac
# Links that work outside the repository, to the docs as they were in this version.
changes() {
  awk '/^## /{n++; next} /^### Everything/{n++} n==1' CHANGELOG.md |
    sed "s|](docs/|](https://github.com/binx-lang/compiler/blob/v$version/docs/|g" |
    awk 'NF{seen=1} seen'
}
if [ "${1:-}" = --tag ]; then
  printf 'BinX %s\n\n' "$version"
  changes
  echo "Everything that changed: https://github.com/binx-lang/compiler/blob/v$version/CHANGELOG.md"
  exit
fi
changes
cat <<'END'

## Install it

```sh
curl -fsSL https://binx-lang.org/install.sh | sh
```

If you have BinX already, `binx self-update` brings this version.

Or download the file for your computer below, check it with its `.sha256`, make it executable (`chmod +x`) and put it in a folder of your `PATH`. BinX is one file.

| File | For |
|---|---|
| `binx-macos-arm64` | Macs with Apple Silicon (M1 or newer) |
| `binx-linux-arm64` | Linux on 64-bit ARM |
| `binx-linux-x86_64` | Linux on Intel and AMD |

Everything that changed, line by line, in this version and the others: [the changelog](https://github.com/binx-lang/compiler/blob/main/CHANGELOG.md).
END
