#!/bin/sh
# Builds the app for Windows without a Windows PC (cross-compiling), as one
# file that runs without installing: dist/endlaser-<version>-windows.exe.
# Needs zig and cargo-zigbuild. Run: sh packaging/windows.sh
cd "$(dirname "$0")/.." || exit 1
set -e

target=x86_64-pc-windows-gnu
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
exe="dist/endlaser-$version-windows.exe"

rustup target add "$target"
# subsystem,windows: no black console window behind the app.
cargo-zigbuild rustc --release --locked --bin endlaser --target "$target" -- \
    -C link-arg=-Wl,--subsystem,windows

mkdir -p dist
cp "${CARGO_TARGET_DIR:-target}/$target/release/endlaser.exe" "$exe"
echo "Done: $exe"
