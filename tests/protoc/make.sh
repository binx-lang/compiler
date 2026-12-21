#!/bin/sh
# Writes each .bin from its .txt with Google's protoc: the bytes the code
# `binx protoc` writes must produce. Run it again to check another protoc.
set -eu
cd "$(dirname "$0")"
protoc --encode=binx.test.All all.proto < all_full.txt > all_full.bin
protoc --encode=shop.v1.Order shop.proto < shop_order.txt > shop_order.bin
protoc --encode=old.Box old.proto < old_box.txt > old_box.bin
echo "protoc $(protoc --version): wrote $(ls *.bin | tr '\n' ' ')"
