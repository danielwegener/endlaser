#!/bin/sh
# Sets up everything needed to develop endlaser (Mac).
# Run: sh setup.sh    Running it again does no harm.
# On Windows: setup.ps1
cd "$(dirname "$0")" || exit 1
set -e

if [ "$(uname)" = Darwin ] && ! xcode-select -p >/dev/null 2>&1; then
    echo "Apple's developer tools (compiler and Git) are missing."
    echo "A window is about to open: please click Install."
    echo "When it has finished, run this script again."
    xcode-select --install
    exit 1
fi

PATH="$HOME/.cargo/bin:$PATH"
if ! command -v cargo >/dev/null 2>&1; then
    echo "Installing Rust (with rustup, from rust-lang.org) ..."
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
fi

if git rev-parse --git-dir >/dev/null 2>&1; then
    git config core.hooksPath .githooks
    echo "Check before every commit: switched on."
fi

echo "Building endlaser. The first time takes a few minutes ..."
cargo build
echo "Done. Start with: cargo run"
