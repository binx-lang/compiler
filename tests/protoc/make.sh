#!/bin/sh
# Writes each .bin from its .txt with Google's protoc: the bytes the code
# `binx protoc` writes must produce. Run it again to check another protoc.
set -eu
cd "$(dirname "$0")"
protoc --encode=binx.test.All all.proto < all_full.txt > all_full.bin
protoc --encode=shop.v1.Order shop.proto < shop_order.txt > shop_order.bin
protoc --encode=old.Box old.proto < old_box.txt > old_box.bin
# Descriptors (FileDescriptorSet, one file each): what binx protoc's
# file_descriptor() must equal, byte for byte.
for f in shop all old common; do
  protoc --descriptor_set_out=$f.desc $f.proto
done
protoc -I desc --descriptor_set_out=desc/edge.desc desc/edge.proto
protoc -I desc --descriptor_set_out=desc/dep.desc desc/edge/dep.proto
protoc -I desc --descriptor_set_out=desc/three.desc desc/three.proto
for f in options old_options defaults; do
  protoc -I desc --descriptor_set_out=desc/$f.desc desc/$f.proto
done
echo "protoc $(protoc --version): wrote $(ls *.bin *.desc desc/*.desc | tr '\n' ' ')"
