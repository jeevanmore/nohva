#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")"

if ! command -v node >/dev/null 2>&1 || ! command -v npm >/dev/null 2>&1; then
  echo "Node.js and npm are required. Install a current Node.js LTS release first." >&2
  exit 1
fi
if ! command -v cargo >/dev/null 2>&1; then
  echo "Rust/Cargo are required. Install the stable Rust toolchain with Rustup first." >&2
  exit 1
fi

node_major="$(node -p 'Number(process.versions.node.split(".")[0])')"
if (( node_major < 20 )); then
  echo "Node.js 20 or newer is required (found $(node --version))." >&2
  exit 1
fi

echo "Installing JavaScript dependencies…"
npm ci
echo "Building the Nohva Debian package…"
npm run build:deb

echo
echo "Debian package(s):"
find src-tauri/target/release/bundle/deb -maxdepth 1 -type f -name '*.deb' -print
