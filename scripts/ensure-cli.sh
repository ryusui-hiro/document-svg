#!/bin/sh
# Make the docsvg CLI available for the plugin and extension installers.
#
# With cargo present the CLI is built from this checkout, so it matches the
# source being installed. Without cargo a checksum-verified release build is
# downloaded into the shared cache instead, which the wrappers also search.
set -eu

script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
repo_root=$(CDPATH='' cd -- "$script_dir/.." && pwd)
resolver="$repo_root/plugins/document-svg/skills/document-svg/scripts/ensure-docsvg.py"

# Every plugin and extension wrapper resolves docsvg through ensure-docsvg.py,
# so Python 3 is required whichever way the CLI itself is installed.
if ! command -v python3 >/dev/null 2>&1; then
  echo "Python 3 is required: the document-svg plugin and gh extension find docsvg with a Python script" >&2
  exit 69
fi

if command -v cargo >/dev/null 2>&1; then
  cargo install --path "$repo_root" --locked --force
  exit 0
fi

echo "cargo was not found; installing a verified docsvg release build instead." >&2
python3 "$resolver" --install
