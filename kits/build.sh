#!/bin/sh
# Builds BinX's cross-building kits from source (see kits/README.md).
#
#   kits/build.sh fetch   WORK            download and verify the sources
#   kits/build.sh linker  WORK HOST       LLVM's linker (lld) for the machine
#                                         it runs on: macos-arm64 on a Mac,
#                                         linux-arm64 / linux-x86_64 on Linux
#   kits/build.sh sysroot WORK TARGET     musl and compiler-rt's builtins for
#                                         linux-arm64 or linux-x86_64 (on
#                                         Linux, with clang)
#
# WORK is a scratch folder; finished kits land in WORK/out as
# <name>.tar.gz, with every project's license inside.
set -eu

LLVM=23.1.8
MUSL=1.2.6
# The sources' checksums, checked after their signatures.
LLVM_SHA=3c29e3e3f31b01df916fabbbf3590bb1901e6e88f96daa1891f9722a33916433
MUSL_SHA=d585fd3b613c66151fc3249e8ed44f77020cb5e6c1e635a616d3f9f82460512a
# The keys that sign them: LLVM's release managers, and musl's.
LLVM_KEYS=https://releases.llvm.org/release-keys.asc
MUSL_KEY=https://musl.libc.org/musl.pub
MUSL_FPR=836489290BB6B70F99FFDA0556BCDB593020450F

here=$(cd "$(dirname "$0")" && pwd)
step=${1:?step}
work=${2:?work folder}
mkdir -p "$work/src" "$work/out"
work=$(cd "$work" && pwd)
src=$work/src
llvm_src=$work/llvm-project-$LLVM.src
jobs=$(getconf _NPROCESSORS_ONLN 2>/dev/null || echo 4)

sha() { if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1; }
check() { [ "$(sha "$1")" = "$2" ] || { echo "checksum mismatch: $1" >&2; exit 1; }; }

fetch() {
  cd "$src"
  gh=https://github.com/llvm/llvm-project/releases/download/llvmorg-$LLVM
  [ -f llvm-project-$LLVM.src.tar.xz ] || curl -fsSLO $gh/llvm-project-$LLVM.src.tar.xz
  [ -f llvm-project-$LLVM.src.tar.xz.sig ] || curl -fsSLO $gh/llvm-project-$LLVM.src.tar.xz.sig
  [ -f musl-$MUSL.tar.gz ] || curl -fsSLO https://musl.libc.org/releases/musl-$MUSL.tar.gz
  [ -f musl-$MUSL.tar.gz.asc ] || curl -fsSLO https://musl.libc.org/releases/musl-$MUSL.tar.gz.asc
  g=$work/gnupg; mkdir -p "$g"; chmod 700 "$g"
  curl -fsSL $LLVM_KEYS | gpg --homedir "$g" --quiet --import
  [ -f musl.pub ] || curl -fsSL -o musl.pub $MUSL_KEY
  gpg --homedir "$g" --quiet --import musl.pub
  gpg --homedir "$g" --verify llvm-project-$LLVM.src.tar.xz.sig llvm-project-$LLVM.src.tar.xz
  gpg --homedir "$g" --status-fd 1 --verify musl-$MUSL.tar.gz.asc musl-$MUSL.tar.gz | grep -q "VALIDSIG.* $MUSL_FPR" \
    || { echo "musl's signature is not from its key" >&2; exit 1; }
  check llvm-project-$LLVM.src.tar.xz $LLVM_SHA
  check musl-$MUSL.tar.gz $MUSL_SHA
  cd "$work"
  [ -d "$llvm_src" ] || tar -xJf "$src/llvm-project-$LLVM.src.tar.xz" \
    llvm-project-$LLVM.src/llvm llvm-project-$LLVM.src/lld llvm-project-$LLVM.src/cmake \
    llvm-project-$LLVM.src/libunwind llvm-project-$LLVM.src/third-party llvm-project-$LLVM.src/compiler-rt \
    llvm-project-$LLVM.src/libc
  echo "sources verified"
}

# The licenses that travel with a kit.
licenses() {
  mkdir -p "$1/licenses"
  cp "$llvm_src/lld/LICENSE.TXT" "$1/licenses/LLVM-LICENSE.txt"
  [ -z "${2:-}" ] || cp "$2/COPYRIGHT" "$1/licenses/musl-COPYRIGHT.txt"
  cp "$here/README.md" "$1/README.md"
}

pack() {
  (cd "$work/out" && tar -czf "$1.tar.gz" "$1" && rm -rf "$1")
  echo "$work/out/$1.tar.gz $(sha "$work/out/$1.tar.gz")"
}

linker() {
  host=${3:?host}
  b=$work/build-lld-$host
  name=binx-linker-$host
  extra=""
  case $host in macos-*) extra="-DCMAKE_OSX_DEPLOYMENT_TARGET=11.0" ;; *) extra="-DLLVM_STATIC_LINK_CXX_STDLIB=ON -DCMAKE_EXE_LINKER_FLAGS=-static" ;; esac
  # (Linux: one self-contained file, which runs on any Linux. On ARM also
  # without position-independent code, which a static program doesn't
  # need: with it, ARM's table of addresses overflows when everything is
  # linked in.)
  [ "$host" != linux-arm64 ] || extra="$extra -DLLVM_ENABLE_PIC=OFF"
  # Only the linker, small: no LTO targets beyond the two BinX builds for,
  # no compression or XML libraries (one file with nothing to install).
  cmake -S "$llvm_src/llvm" -B "$b" -G Ninja \
    -DCMAKE_BUILD_TYPE=MinSizeRel -DLLVM_ENABLE_PROJECTS=lld \
    -DLLVM_TARGETS_TO_BUILD="AArch64;X86" \
    -DLLVM_ENABLE_ZLIB=OFF -DLLVM_ENABLE_ZSTD=OFF -DLLVM_ENABLE_LIBXML2=OFF \
    -DLLVM_ENABLE_TERMINFO=OFF -DLLVM_ENABLE_LIBEDIT=OFF -DLLVM_ENABLE_LIBPFM=OFF \
    -DLLVM_INCLUDE_TESTS=OFF -DLLVM_INCLUDE_BENCHMARKS=OFF -DLLVM_INCLUDE_EXAMPLES=OFF \
    -DLLVM_INCLUDE_DOCS=OFF -DLLVM_ENABLE_BINDINGS=OFF $extra >/dev/null
  ninja -C "$b" -j "$jobs" lld
  rm -rf "$work/out/$name"; mkdir -p "$work/out/$name/bin"
  cp "$b/bin/lld" "$work/out/$name/bin/ld.lld"
  strip "$work/out/$name/bin/ld.lld" 2>/dev/null || true
  licenses "$work/out/$name"
  pack $name
}

sysroot() {
  t=${3:?target}
  case $t in
    linux-arm64) triple=aarch64-linux-musl; arch=aarch64 ;;
    linux-x86_64) triple=x86_64-linux-musl; arch=x86_64 ;;
    *) echo "no sysroot for $t" >&2; exit 1 ;;
  esac
  name=binx-sysroot-$t
  root=$work/out/$name
  rm -rf "$root" "$work/build-musl-$t"; mkdir -p "$root" "$work/build-musl-$t"
  cc="clang --target=$triple"
  # musl: its headers, crt files and the static C library.
  (cd "$work/build-musl-$t" && tar -xzf "$src/musl-$MUSL.tar.gz" && cd musl-$MUSL &&
    CC="$cc" AR=llvm-ar RANLIB=llvm-ranlib ./configure --target=$triple --prefix=/ \
      --disable-shared >/dev/null &&
    make -j "$jobs" >/dev/null && make DESTDIR="$root" install >/dev/null)
  # compiler-rt's builtins: the helpers clang's code calls (128-bit and
  # long double arithmetic), in place of GCC's libgcc.
  b=$work/build-rt-$t
  cmake -S "$llvm_src/compiler-rt/lib/builtins" -B "$b" -G Ninja \
    -DCMAKE_BUILD_TYPE=Release -DCMAKE_C_COMPILER=clang -DCMAKE_ASM_COMPILER=clang \
    -DCMAKE_C_COMPILER_TARGET=$triple -DCMAKE_ASM_COMPILER_TARGET=$triple \
    -DCMAKE_AR="$(command -v llvm-ar)" -DCMAKE_RANLIB="$(command -v llvm-ranlib)" \
    -DCMAKE_SYSROOT="$root" -DCMAKE_TRY_COMPILE_TARGET_TYPE=STATIC_LIBRARY \
    -DCOMPILER_RT_DEFAULT_TARGET_ONLY=ON -DCOMPILER_RT_BAREMETAL_BUILD=OFF \
    -DLLVM_CMAKE_DIR="$llvm_src/llvm/cmake/modules" >/dev/null
  ninja -C "$b" -j "$jobs" >/dev/null
  cp "$(find "$b" -name "libclang_rt.builtins*.a" | head -1)" "$root/lib/libclang_rt.builtins.a"
  rm -rf "$root/bin"
  licenses "$root" "$work/build-musl-$t/musl-$MUSL"
  pack $name
}

case $step in
  fetch) fetch ;;
  linker) linker "$@" ;;
  sysroot) sysroot "$@" ;;
  *) echo "unknown step $step" >&2; exit 1 ;;
esac
