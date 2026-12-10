#!/bin/sh
set -eu

usage() {
  echo "usage: reverse-document.sh INPUT.svg-or-directory OUTPUT [docsvg reverse options]" >&2
  exit 64
}

script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)

[ "$#" -ge 2 ] || usage

input=$1
output=$2
shift 2

case "$output" in
  -*) usage ;;
esac

[ -e "$input" ] || {
  echo "input does not exist: $input" >&2
  exit 66
}

[ ! -e "$output" ] || {
  echo "output already exists: $output" >&2
  exit 73
}

# Every .svg/.svgz in a directory becomes a page, in file-name order. Name the
# files that do not look like docsvg pages, so a stray file is noticed.
if [ -d "$input" ]; then
  find "$input" -mindepth 1 -maxdepth 1 -type f \( -name '*.svg' -o -name '*.svgz' \) \
    ! -name 'page-[0-9][0-9][0-9][0-9].svg' ! -name 'page-[0-9][0-9][0-9][0-9].svgz' |
    LC_ALL=C sort |
    while IFS= read -r extra; do
      echo "note: $(basename "$extra") is not named page-NNNN.svg; it is packaged as a page in file-name order" >&2
    done
fi

exec "$script_dir/run-docsvg.sh" reverse "$input" --output "$output" "$@"
