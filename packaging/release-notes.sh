#!/bin/sh
# Prints the CHANGELOG.md text of one version, for its page on GitHub.
# Run: sh packaging/release-notes.sh 0.1.0
cd "$(dirname "$0")/.." || exit 1
version=${1:?Which version? For example: sh packaging/release-notes.sh 0.1.0}
notes=$(awk -v version="$version" '
    /^## / { wanted = ($2 == version); next }
    wanted { print }
' CHANGELOG.md)
if [ -z "$(printf %s "$notes" | tr -d '[:space:]')" ]; then
    echo "CHANGELOG.md has no text for version $version." >&2
    exit 1
fi
printf '%s\n' "$notes"
