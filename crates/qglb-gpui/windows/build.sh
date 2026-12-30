#!/bin/sh
# Builds qglb.exe on Linux.
#
# Needs clang, llvm-rc and:
#   rustup target add x86_64-pc-windows-msvc
#   cargo install cargo-xwin --locked
# The first run downloads Microsoft's libraries, whose licence cargo-xwin accepts for you.
set -e
cd "$(dirname "$0")/../../.."
cargo xwin build --release -p qglb-gpui --target x86_64-pc-windows-msvc
echo "Done: $PWD/target/x86_64-pc-windows-msvc/release/qglb.exe"
