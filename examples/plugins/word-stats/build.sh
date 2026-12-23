#!/bin/sh
# Build the word-stats example plugin and install it into sample-vault.
# The repo carries the prebuilt module as base64 text (main.wasm.b64);
# this script regenerates it. The local main.wasm is kept for manual
# installation but is gitignored.
set -e
cd "$(dirname "$0")"
rustup target add wasm32-unknown-unknown
cargo build --release --target wasm32-unknown-unknown
cp target/wasm32-unknown-unknown/release/word_stats.wasm main.wasm
base64 main.wasm | tr -d '\n' | fold -w 76 > main.wasm.b64
echo >> main.wasm.b64
mkdir -p ../../../sample-vault/.obnote/plugins/word-stats
cp manifest.json main.wasm ../../../sample-vault/.obnote/plugins/word-stats/
echo "installed to sample-vault/.obnote/plugins/word-stats (enable in Settings > Community plugins)"
