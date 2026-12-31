#!/bin/sh
# Builds qglb.exe on Linux. `build.sh small` makes the smallest one, which takes longer.
#
# Needs clang, llvm-rc and:
#   rustup target add x86_64-pc-windows-msvc
#   cargo install cargo-xwin --locked
# The first run downloads Microsoft's libraries, whose licence cargo-xwin accepts for you.
set -e
cd "$(dirname "$0")/../../.."
profile="${1:-release}"
cargo xwin build --profile "$profile" -p qglb --target x86_64-pc-windows-msvc
echo "Done: $PWD/target/x86_64-pc-windows-msvc/$profile/qglb.exe"
