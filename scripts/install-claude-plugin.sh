#!/usr/bin/env bash
set -euo pipefail

script_dir=$(CDPATH='' cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
repo_root=$(CDPATH='' cd -- "$script_dir/.." && pwd -P)
marketplace_name=document-svg

command -v claude >/dev/null 2>&1 || {
  echo "Claude Code is required: https://code.claude.com/docs/en/setup" >&2
  exit 69
}
if ! marketplaces=$(claude plugin marketplace list --json); then
  echo "Claude Code could not read its settings. Ensure the active settings.json files contain valid JSON, then retry." >&2
  exit 78
fi

"$script_dir/ensure-cli.sh"

# The marketplace may already be registered, from this checkout, from another
# one, or from GitHub. Reuse this checkout's entry and refuse to shadow another.
configured_path=$(python3 -c '
import json, os, sys
name = sys.argv[1]
for entry in json.load(sys.stdin):
    if entry.get("name") == name:
        path = entry.get("path")
        if entry.get("source") == "directory" and path:
            print(os.path.realpath(path))
        else:
            print("remote:" + str(entry.get("repo") or entry.get("url") or entry.get("source")))
        break
' "$marketplace_name" <<<"$marketplaces")
if [[ -z "$configured_path" ]]; then
  claude plugin marketplace add "$repo_root" --scope user
elif [[ "$configured_path" == remote:* ]]; then
  # Added from GitHub with "/plugin marketplace add ryusui-hiro/document-svg":
  # the same plugin, so enable it from there.
  echo "Using the '$marketplace_name' marketplace already added from ${configured_path#remote:}."
elif [[ "$configured_path" != "$repo_root" ]]; then
  echo "Claude Code marketplace '$marketplace_name' already points to: $configured_path" >&2
  echo "Remove it with 'claude plugin marketplace remove $marketplace_name' before installing this checkout." >&2
  exit 73
fi
if ! claude plugin install "document-svg@$marketplace_name" --scope user; then
  echo "Claude Code could not enable the plugin. If it reports an invalid settings file, remove JSON comments or otherwise repair that settings.json before retrying." >&2
  exit 78
fi

echo "Installed the document-svg Claude Code plugin."
echo "Restart Claude Code. Then ask for a conversion in plain words, or use"
echo "  /document-svg:convert, :library, :prompt, :check, :preview, :transform, :reverse, :formats or :setup."
