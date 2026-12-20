#!/bin/sh
# Install a prebuilt CI tool from its GitHub release instead of compiling it
# with `cargo install`, which took 75-110 seconds per job on a hosted runner.
#
# Usage: sh scripts/install-ci-tool.sh TOOL DIRECTORY
#   TOOL       wasm-bindgen or cargo-deny
#   DIRECTORY  where the executables go; add it to PATH afterwards
#
# Versions match the ones the workflows used to build, and each archive is
# checked against the SHA-256 that the project publishes beside it, so an
# upgrade changes the version and the digest here together. Linux x86-64 only,
# which is what the workflows run on.
set -eu

if [ "$#" -ne 2 ]; then
  echo "usage: $0 wasm-bindgen|cargo-deny DIRECTORY" >&2
  exit 2
fi
tool=$1
directory=$2

case "$tool" in
  wasm-bindgen)
    version=0.2.130
    name="wasm-bindgen-$version-x86_64-unknown-linux-musl"
    url="https://github.com/wasm-bindgen/wasm-bindgen/releases/download/$version/$name.tar.gz"
    sha256=9687f3bb551b9f66f37ed32a40d7913a00f7962db653054e56857bc306c3227f
    executables="wasm-bindgen"
    ;;
  cargo-deny)
    version=0.20.2
    name="cargo-deny-$version-x86_64-unknown-linux-musl"
    url="https://github.com/EmbarkStudios/cargo-deny/releases/download/$version/$name.tar.gz"
    sha256=9f12ed4c49936e09b48bf862b595cde2fe64fcbd9d74dfacac6131ca824c8d5f
    executables="cargo-deny"
    ;;
  *)
    echo "unknown tool: $tool" >&2
    exit 2
    ;;
esac

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
curl --fail --silent --show-error --location --retry 3 --output "$work/archive.tar.gz" "$url"
echo "$sha256  $work/archive.tar.gz" | sha256sum --check --quiet
tar -xzf "$work/archive.tar.gz" -C "$work"
mkdir -p "$directory"
for executable in $executables; do
  install -m 0755 "$work/$name/$executable" "$directory/$executable"
done
echo "$tool $version installed in $directory"
