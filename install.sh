#!/bin/sh
# Installs BinX:
#
#   curl -fsSL https://binx-lang.org/install.sh | sh
#
# It downloads one file, the newest binx for this computer, from
# https://github.com/binx-lang/compiler/releases, checks that it's the file the
# release says (SHA-256) and that it runs here, and puts it in ~/.binx/bin. Then
# it adds that folder to your PATH, in your shell's own file, and says which.
# It never asks for a password, and changes nothing else. `b` is a short name for
# binx, unless this computer has a `b` already.
#
#   BINX_VERSION=0.1.0       that version, instead of the newest
#   BINX_INSTALL=~/tools     another folder: binx goes to ~/tools/bin
#   BINX_NO_PATH=1           leaves your shell's file alone
#   BINX_DOWNLOADS=url       a mirror, with the same files as a release
#
# To remove it: delete ~/.binx, and the line with ".binx/bin" in that file.

set -eu

say() { printf '%s\n' "$*"; }
stop() { printf 'binx: %s\n' "$*" >&2; exit 1; }
has() { command -v "$1" >/dev/null 2>&1; }

# This computer's file in a release.
file_for() {
  case "$1-$2" in
    Darwin-arm64) say binx-macos-arm64 ;;
    Linux-aarch64 | Linux-arm64) say binx-linux-arm64 ;;
    Linux-x86_64 | Linux-amd64) say binx-linux-x86_64 ;;
    Darwin-*) stop "BinX runs on Macs with Apple Silicon (M1 or newer). It isn't there for Intel Macs yet." ;;
    Linux-*) stop "BinX runs on 64-bit ARM and Intel/AMD. There's no binx for $2 yet." ;;
    *) stop "BinX runs on macOS and Linux for now. On Windows, use WSL: https://learn.microsoft.com/windows/wsl/install" ;;
  esac
}

# Downloads a file, or stops and says why. What matters is that the file is there:
# with --retry, macOS's curl 8.14 calls a "not found" a success.
fetch() {
  if [ -n "${BINX_DOWNLOADS:-}" ]; then
    curl -fsSL --retry 2 -o "$2" "$1" 2>"$2.why" || rm -f "$2"
  else
    curl -fsSL --retry 2 --proto '=https' --tlsv1.2 -o "$2" "$1" 2>"$2.why" || rm -f "$2"
  fi
  [ -s "$2" ] && return
  case "$(cat "$2.why")" in
    *404*) stop "there's nothing to download at $1 yet, so nothing was installed. BinX's versions come out here: https://github.com/binx-lang/compiler/releases" ;;
    *) stop "can't download $1, so nothing was installed: $(cat "$2.why")" ;;
  esac
}

sum_of() {
  if has sha256sum; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d ' ' -f 1
}

# Adds the folder to PATH for the next terminals, once.
add_to_path() {
  case "$(basename "${SHELL:-sh}")" in
    zsh) rc="${ZDOTDIR:-$HOME}/.zshrc" ;;
    bash) if [ "$(uname -s)" = Darwin ]; then rc="$HOME/.bash_profile"; else rc="$HOME/.bashrc"; fi ;;
    fish) rc="${XDG_CONFIG_HOME:-$HOME/.config}/fish/conf.d/binx.fish" ;;
    *) rc="$HOME/.profile" ;;
  esac
  case "$rc" in
    *.fish) line="fish_add_path \"$bin\"" ;;
    *) line="export PATH=\"$bin:\$PATH\"" ;;
  esac
  if [ -f "$rc" ] && grep -qF "$line" "$rc"; then
    say "Open a new terminal to use it, or run:  $line"
    return
  fi
  if mkdir -p "$(dirname "$rc")" && printf '\n# BinX\n%s\n' "$line" >> "$rc"; then
    say "Added $bin to your PATH, in $rc."
    say "Open a new terminal to use it, or run:  $line"
  else
    say "Add this line to your shell's file:  $line"
  fi
}

# `b run app.bx` is `binx run app.bx`. Somebody else's `b` stays what it is.
short_name() {
  if [ ! -e "$bin/b" ] && [ ! -L "$bin/b" ] && ! has b; then
    ln -s binx "$bin/b" 2>/dev/null || return 0
  fi
  if [ "$(readlink "$bin/b" 2>/dev/null)" = binx ]; then say "Its short name is b:  b run app.bx"; fi
}

main() {
  has curl || stop "this needs curl, which isn't installed. To install it: sudo apt install curl (Debian, Ubuntu), sudo dnf install curl (Fedora)"
  [ -n "${HOME:-}" ] || stop "HOME isn't set, so there's no folder to install in: try  HOME=/root  before sh, or your own folder"
  file=$(file_for "$(uname -s)" "$(uname -m)")
  # Said before the download: "not found" is all that such a Linux says after it.
  if [ "$(uname -s)" = Linux ] && ldd --version 2>&1 | grep -qi musl; then
    stop "binx itself needs a Linux with glibc, like Debian, Ubuntu or Fedora, and this one (Alpine?) has musl. The programs you build with it run here too: build them there, or in a container like debian:12"
  fi
  dir="${BINX_INSTALL:-$HOME/.binx}"
  bin="$dir/bin"
  case "$bin" in
    /*) ;;
    *) stop "BINX_INSTALL is a whole path, like $HOME/tools" ;;
  esac
  case "$bin" in
    *[\"\$\`\\]*) stop "BINX_INSTALL has a character that a shell's file can't hold" ;;
  esac

  # A part of an address, so nothing but a version.
  version="${BINX_VERSION:-}"
  case "${version#v}" in
    *[!0-9.]*) stop "BINX_VERSION is a version, like 0.1.0" ;;
  esac
  if [ -n "${BINX_DOWNLOADS:-}" ]; then
    from="${BINX_DOWNLOADS%/}"
  elif [ -n "$version" ]; then
    from="https://github.com/binx-lang/compiler/releases/download/v${version#v}"
  else
    from="https://github.com/binx-lang/compiler/releases/latest/download"
  fi

  mkdir -p "$bin" || stop "can't make the folder $bin"
  # In the same folder, so that putting it in place is one step.
  new=$(mktemp -d "$bin/.new.XXXXXX") || stop "can't write in $bin"
  trap 'rm -rf "$new"' EXIT
  trap 'exit 1' HUP INT TERM

  say "Downloading $file..."
  fetch "$from/$file" "$new/binx"
  fetch "$from/$file.sha256" "$new/sum"
  want=$(cut -d ' ' -f 1 "$new/sum" | tr 'A-F' 'a-f' | head -n 1)
  got=$(sum_of "$new/binx")
  [ -n "$want" ] && [ "$want" = "$got" ] || stop "the download isn't the file of the release (its checksum is $got, and the release says ${want:-nothing}): nothing was installed"

  chmod 755 "$new/binx"
  if ! says=$("$new/binx" --version 2>&1); then
    case "$says" in
      *GLIBC_*) stop "this Linux is too old for binx, which needs glibc 2.35 or newer: Ubuntu 22.04, Debian 12, Fedora 36, or later ones. The programs you build run on old ones too" ;;
      *) stop "the downloaded binx doesn't run on this computer: $says" ;;
    esac
  fi
  mv -f "$new/binx" "$bin/binx"
  say "Installed $(printf '%s' "$says" | head -n 1) in $bin/binx"
  short_name

  if ! has cc; then
    say ""
    say "BinX needs the system's C compiler to finish a program. To install it:"
    if [ "$(uname -s)" = Darwin ]; then
      say "  xcode-select --install"
    else
      say "  sudo apt install build-essential clang     (Debian, Ubuntu)"
      say "  sudo dnf install gcc clang                 (Fedora)"
    fi
  elif [ "$(uname -s)" = Linux ] && ! has clang; then
    say "With clang, code with many numbers runs much faster:  sudo apt install clang"
  fi

  say ""
  case ":$PATH:" in
    *":$bin:"*) ;;
    *) if [ -n "${BINX_NO_PATH:-}" ]; then say "Add it to your PATH:  export PATH=\"$bin:\$PATH\""; else add_to_path; fi ;;
  esac
  say "Then:  binx new hello"
}

# At the end, so that a download cut in the middle runs nothing.
main
