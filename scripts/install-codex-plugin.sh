#!/bin/sh
set -eu

script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
repo_root=$(CDPATH='' cd -- "$script_dir/.." && pwd -P)
marketplace_name=document-svg

codex_bin=${CODEX_BIN:-}
if [ -z "$codex_bin" ]; then
  codex_bin=$(command -v codex || true)
fi
[ -n "$codex_bin" ] || {
  echo "codex CLI is required: https://developers.openai.com/codex/cli" >&2
  exit 69
}

"$script_dir/ensure-cli.sh"

# "codex plugin marketplace list" prints a header and then one
# "NAME<whitespace>ROOT" row per marketplace; the root may contain spaces.
configured_path=$("$codex_bin" plugin marketplace list |
  awk -v name="$marketplace_name" '$1 == name { sub(/^[^[:space:]]+[[:space:]]+/, ""); sub(/[[:space:]]+$/, ""); print; exit }')
if [ -n "$configured_path" ] && [ -d "$configured_path" ]; then
  configured_path=$(CDPATH='' cd -- "$configured_path" && pwd -P)
fi
if [ -z "$configured_path" ]; then
  "$codex_bin" plugin marketplace add "$repo_root"
elif [ "$configured_path" != "$repo_root" ]; then
  echo "marketplace '$marketplace_name' already points to: $configured_path" >&2
  echo "remove or rename that marketplace before installing this repository" >&2
  exit 73
fi

"$codex_bin" plugin add "document-svg@$marketplace_name"

echo "Installed docsvg and enabled the document-svg Codex plugin."
echo "Start a new Codex task, then invoke \$document-svg."
