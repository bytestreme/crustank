#!/bin/sh
set -e
cd "$(dirname "$0")/.."

cargo build -p crustank-wasm --target wasm32-unknown-unknown --release
wasm-bindgen target/wasm32-unknown-unknown/release/crustank_wasm.wasm \
    --target no-modules \
    --out-dir client/pkg
