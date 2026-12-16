#!/bin/sh
# Builds the files of a BinX release, in the form `binx self-update` reads:
# one binx per platform, and its checksum next to it.
#   ci/release.sh                build them into dist/
#   ci/release.sh --publish      and publish them as a GitHub release (asks first)
# The version is Cargo.toml's; tag it `v<version>`. Run on an ARM Mac: it
# builds macOS natively and Linux (ARM and x86-64) in Docker, as the tests do.
# Linux builds link glibc 2.36 (Debian 12) or newer.
set -eu
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
rm -rf dist && mkdir dist

# BINX_RELEASE marks a release build: only one replaces itself in `binx
# self-update` (a build from source updates with git).
BINX_RELEASE=1 cargo build --release
cp target/release/binx dist/binx-macos-arm64

for arch in arm64 amd64; do
  image=binx-linux-dev; name=arm64
  [ "$arch" = amd64 ] && image=binx-linux-amd64-dev && name=x86_64
  docker build --platform "linux/$arch" -q -t "$image" ci/linux >/dev/null
  docker run --rm --platform "linux/$arch" -v "$PWD":/src:ro -v "binx-linux-$arch-target":/target \
    -e CARGO_TARGET_DIR=/target -e BINX_RELEASE=1 -w /src "$image" cargo build --release
  docker run --rm --platform "linux/$arch" -v "binx-linux-$arch-target":/target -v "$PWD/dist":/dist \
    "$image" cp /target/release/binx "/dist/binx-linux-$name"
done

cd dist
for f in binx-*; do
  shasum -a 256 "$f" > "$f.sha256"
done
./binx-macos-arm64 --version | grep -q "^binx $version " || { echo "dist/binx-macos-arm64 isn't $version"; exit 1; }
ls -l
echo "release v$version is in dist/"

if [ "${1:-}" = "--publish" ]; then
  printf 'Publish v%s to github.com/binx-lang/compiler? [y/N] ' "$version"
  read -r answer
  [ "$answer" = y ] || { echo "not published"; exit 1; }
  notes=$(awk '/^## /{n++} n==1' ../CHANGELOG.md)
  gh release create "v$version" --repo binx-lang/compiler --title "BinX $version" --notes "$notes" binx-*
fi
