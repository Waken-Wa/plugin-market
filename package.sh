#!/usr/bin/env bash
# Builds every top-level plugin into dist/<id>/ and dist/<id>-<version>.zip.
# Each zip has plugin.yaml at its root and uses POSIX forward-slash paths.
set -euo pipefail
cd "$(dirname "$0")"

cargo build --release --locked --target wasm32-wasip1

rm -rf dist
mkdir -p dist

for manifest in */plugin.yaml; do
  plugin="$(dirname "$manifest")"
  id="$(sed -n 's/^id: //p' "$manifest" | tr -d '\r')"
  version="$(sed -n 's/^version: //p' "$manifest" | tr -d '\r')"
  wasm_name="${plugin//-/_}.wasm"
  out="dist/$id"

  mkdir -p "$out"
  cp "$manifest" "$out/plugin.yaml"
  cp "target/wasm32-wasip1/release/$wasm_name" "$out/plugin.wasm"
  if [ -d "$plugin/ui" ]; then
    cp -r "$plugin/ui" "$out/ui"
  fi

  (cd "$out" && zip -qr "../$id-$version.zip" .)
done
