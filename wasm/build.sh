#!/bin/sh
# Builds the playground's WebAssembly module and copies it to the website.
#   rustup target add wasm32-unknown-unknown   (once)
set -e
cd "$(dirname "$0")"
cargo build --release --target wasm32-unknown-unknown
out=target/wasm32-unknown-unknown/release/binx_wasm.wasm
site=../../site/public/playground
if [ -d "$site" ]; then
  cp "$out" "$site/binx.wasm"
  echo "copied to $site/binx.wasm ($(wc -c < "$out" | tr -d ' ') bytes)"
else
  echo "built $out"
fi
