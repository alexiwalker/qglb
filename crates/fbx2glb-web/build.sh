#!/bin/sh
# Builds the wasm module. Needs clang, llvm-ar, and: rustup target add wasm32-unknown-unknown
set -e
cd "$(dirname "$0")/../.."
cargo build --profile web --target wasm32-unknown-unknown -p fbx2glb-web
echo "Done: $PWD/target/wasm32-unknown-unknown/web/fbx2glb_web.wasm"
