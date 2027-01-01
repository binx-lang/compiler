#!/bin/sh
# Runs BinX's whole test suite on Linux, in Docker, from macOS or Linux.
#   ci/linux/test.sh            64-bit ARM, with clang: compute functions go through LLVM
#   ci/linux/test.sh --no-clang 64-bit ARM, gcc only: everything on BinX's own back end
#   ci/linux/test.sh --amd64    Intel/AMD (x86-64), with clang (emulated on an ARM Mac)
# The build goes to a Docker volume, so the Mac's target/ is left alone.
set -eu
cd "$(dirname "$0")/../.."
arch=arm64
[ "${1:-}" = "--amd64" ] && arch=amd64
image=binx-linux-dev
[ "$arch" = amd64 ] && image=binx-linux-amd64-dev
docker build --platform "linux/$arch" -q -t "$image" ci/linux >/dev/null
[ "${1:-}" = "--no-clang" ] && image=rust:1.99-bookworm
# The rest goes to `cargo test` (like `--test random`): drop only this
# script's own option.
case "${1:-}" in --amd64 | --no-clang) shift ;; esac
# BINX_TEST_KITS=<folder of kits>: also test `--target` with real kits.
kits=""
[ -z "${BINX_TEST_KITS:-}" ] || kits="-v $BINX_TEST_KITS:/kits:ro -e BINX_TEST_KITS=/kits"
# seccomp=unconfined: ThreadSanitizer turns address randomization off at
# start (personality), which Docker's default system-call filter refuses.
# The container is a throwaway test machine with the source read-only.
# --init: somebody has to collect the programs whose parent was killed, or they
# count as running for ever (tests/run_stop.rs).
exec docker run --init --rm --platform "linux/$arch" --ulimit nofile=65536:65536 --security-opt seccomp=unconfined $kits \
  -v "$PWD":/src:ro -v "binx-linux-$arch-target":/target -e CARGO_TARGET_DIR=/target -w /src \
  -e BINX_FROM="$PWD" "$image" sh -c '
    # Cargo goes by file dates: after a run from another copy of the
    # repository (a git worktree), it could take that one for this one.
    if [ "$(cat /target/built-from 2>/dev/null)" != "$BINX_FROM" ]; then
      rm -f /target/built-from
      cargo clean --release -p binx
      echo "$BINX_FROM" > /target/built-from
    fi
    exec cargo test --release "$@"' sh "$@"
