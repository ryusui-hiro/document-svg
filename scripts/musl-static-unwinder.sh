#!/bin/sh
# Print the RUSTFLAGS that build a shared library on Alpine without a
# dependency on libgcc_s.so.1.
#
# Usage, inside the musl build container:
#   RUSTFLAGS="$(sh scripts/musl-static-unwinder.sh DIRECTORY)" cargo build ...
#
# Rust links a musl shared library against libgcc_s for stack unwinding.
# python:*-alpine and other small images do not have that library, and putting
# a copy into the wheel would add a separately licensed library to it. GCC has
# the same unwinder as an archive, libgcc_eh.a, which a program may contain
# under its own licence (GCC Runtime Library Exception). DIRECTORY gets a
# linker script named libgcc_s.so that points at that archive, so -lgcc_s takes
# the unwinder into the library itself.
#
# Not LLVM's libunwind, which the Rust toolchain carries for static programs:
# on Arm64 it crashes when an error records its backtrace on the thread that
# runs JavaScript in Node.js.
set -eu

if [ "$#" -ne 1 ]; then
  echo "usage: $0 DIRECTORY" >&2
  exit 2
fi

case "$(rustc -vV | sed -n 's/^host: //p')" in
  *-linux-musl) ;;
  *) echo "$0: needs a musl Rust toolchain" >&2; exit 1 ;;
esac
unwinder=$(gcc -print-file-name=libgcc_eh.a)
runtime=$(gcc -print-libgcc-file-name)
# gcc prints the bare name of a file that it does not have.
if [ ! -f "$unwinder" ] || [ ! -f "$runtime" ]; then
  echo "$0: this GCC has no libgcc_eh.a" >&2
  exit 1
fi

mkdir -p "$1"
directory=$(CDPATH='' cd -- "$1" && pwd)
printf 'INPUT(%s %s)\n' "$unwinder" "$runtime" > "$directory/libgcc_s.so"
printf '%s\n' "-C target-feature=-crt-static -L native=$directory"
