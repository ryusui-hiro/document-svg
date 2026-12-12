#!/bin/sh
set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
REPO_ROOT=$(CDPATH= cd -- "$SCRIPT_DIR/../.." && pwd)

# Honour CARGO_TARGET_DIR, so a shared or cached target folder builds the
# same files as the default one.
TARGET_DIR=${CARGO_TARGET_DIR:-$REPO_ROOT/target}

cd "$REPO_ROOT"
cargo build --release -p document-svg-wasm --target wasm32-unknown-unknown
wasm-bindgen \
  --target web \
  --out-dir "$SCRIPT_DIR/web/pkg" \
  --out-name document_svg_wasm \
  "$TARGET_DIR/wasm32-unknown-unknown/release/document_svg_wasm.wasm"
