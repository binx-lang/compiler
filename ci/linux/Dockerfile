# A Linux environment (64-bit ARM or x86-64) for building and testing BinX:
# Rust, gcc, clang 16 (for the LLVM-compiled compute functions; Debian's
# default clang 14 is too old) and wrk (for load tests).
FROM rust:1.99-bookworm
RUN apt-get update \
 && apt-get install -y --no-install-recommends clang-16 wrk \
 && ln -s /usr/bin/clang-16 /usr/local/bin/clang \
 && rm -rf /var/lib/apt/lists/*
