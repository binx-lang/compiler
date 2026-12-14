#!/bin/sh
# Runs BinX's whole test suite on Linux, in Docker, from macOS or Linux.
#   ci/linux/test.sh            with clang: compute functions go through LLVM
#   ci/linux/test.sh --no-clang with gcc only: everything on BinX's own back end
# The build goes to a Docker volume, so the Mac's target/ is left alone.
set -eu
cd "$(dirname "$0")/../.."
image=binx-linux-dev
docker build --platform linux/arm64 -q -t "$image" ci/linux >/dev/null
[ "${1:-}" = "--no-clang" ] && image=rust:1.99-bookworm
exec docker run --rm --platform linux/arm64 --ulimit nofile=65536:65536 \
  -v "$PWD":/src:ro -v binx-linux-target:/target -e CARGO_TARGET_DIR=/target -w /src \
  "$image" cargo test --release
