#!/bin/sh
# Checks everything that has to be right before a commit. Run: sh check.sh
cd "$(dirname "$0")" || exit 1
set -e
echo "1/2 Tests, including the zone tests across all effects ..."
cargo test --quiet
echo "2/2 Code check (style hints are allowed, errors are not) ..."
cargo clippy --quiet --all-targets
echo "All good."
