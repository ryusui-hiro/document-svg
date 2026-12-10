#!/bin/sh
# Transform one SVG/SVGZ file, or every page in a directory, with docsvg.
#
# A file inside a converted page directory (one holding conversion.json) is
# written to "<directory>-transformed/<page name>" by default, so the result
# never becomes an extra page of a later "docsvg reverse" of that directory.
set -eu

usage() {
  echo "usage: transform-document.sh INPUT.svg-or-directory [OUTPUT] [docsvg transform options]" >&2
  exit 64
}

script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)

[ "$#" -ge 1 ] || usage

input=$1
shift
output=
if [ "$#" -ge 1 ] && [ "${1#-}" = "$1" ]; then
  output=$1
  shift
fi

[ -e "$input" ] || {
  echo "input does not exist: $input" >&2
  exit 66
}

refuse_existing_directory() {
  if [ -e "$1" ] && [ ! -d "$1" ]; then
    echo "output path exists and is not a directory: $1" >&2
    exit 73
  fi
  if [ -d "$1" ] && [ -n "$(find "$1" -mindepth 1 -maxdepth 1 -print -quit)" ]; then
    echo "output directory is not empty: $1" >&2
    exit 73
  fi
}

if [ -d "$input" ]; then
  input=$(CDPATH= cd -- "$input" && pwd)
  [ -n "$output" ] || output="${input}-transformed"
  refuse_existing_directory "$output"

  pages=$(find "$input" -mindepth 1 -maxdepth 1 -type f \( -name '*.svg' -o -name '*.svgz' \) | LC_ALL=C sort)
  [ -n "$pages" ] || {
    echo "no .svg or .svgz pages in: $input" >&2
    exit 66
  }

  mkdir -p "$output"
  count=0
  # Page names come from docsvg or the user; newlines in names are not supported.
  old_ifs=$IFS
  IFS='
'
  for page in $pages; do
    IFS=$old_ifs
    "$script_dir/run-docsvg.sh" transform "$page" --output "$output/$(basename "$page")" "$@"
    count=$((count + 1))
  done
  IFS=$old_ifs
  echo "transformed $count page(s) into $output"
  exit 0
fi

if [ -z "$output" ]; then
  input_dir=$(CDPATH= cd -- "$(dirname -- "$input")" && pwd)
  input_base=$(basename "$input")
  if [ -f "$input_dir/conversion.json" ]; then
    output="${input_dir}-transformed/$input_base"
    mkdir -p "${input_dir}-transformed"
  else
    output="$input_dir/${input_base%.*}.transformed.svg"
  fi
fi

[ ! -e "$output" ] || {
  echo "output already exists: $output" >&2
  exit 73
}

exec "$script_dir/run-docsvg.sh" transform "$input" --output "$output" "$@"
