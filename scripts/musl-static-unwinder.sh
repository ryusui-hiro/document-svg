#!/bin/sh
# Print the RUSTFLAGS that build a shared library on Alpine without a
# dependency on libgcc_s.so.1.
#
# Usage, inside the musl build container:
#   RUSTFLAGS="$(sh scripts/musl-static-unwinder.sh DIRECTORY)" cargo build ...
#
# Rust links a musl shared library against libgcc_s for stack unwinding.
# python:*-alpine and other small images do not have that library, and putting
# a copy into the wheel would add a separately licensed library to it. The Rust
# toolchain already carries LLVM's libunwind for its static musl programs (the
# released docsvg command contains it). DIRECTORY gets a linker script named
# libgcc_s.so that points at that archive, so -lgcc_s takes the unwinder into
# the library itself.
set -eu

if [ "$#" -ne 1 ]; then
  echo "usage: $0 DIRECTORY" >&2
  exit 2
fi

host=$(rustc -vV | sed -n 's/^host: //p')
case "$host" in
  *-linux-musl) ;;
  *) echo "$0: needs a musl Rust toolchain, not $host" >&2; exit 1 ;;
esac
archive="$(rustc --print sysroot)/lib/rustlib/$host/lib/self-contained/libunwind.a"
if [ ! -f "$archive" ]; then
  echo "$0: $archive is missing" >&2
  exit 1
fi

mkdir -p "$1"
directory=$(CDPATH='' cd -- "$1" && pwd)
printf 'INPUT(%s)\n' "$archive" > "$directory/libgcc_s.so"
printf '%s\n' "-C target-feature=-crt-static -L native=$directory"
