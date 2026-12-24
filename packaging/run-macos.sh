#!/bin/sh
# `cargo run` on a Mac: starts endlaser as an app of its own.
#
# macOS asks "may it record the sound of this Mac?" on behalf of the app that
# started the program. For a program started in a terminal that is the
# terminal, and most terminals have not registered for that. Then macOS does
# not ask at all, and endlaser hears nothing but silence. The same goes for
# finding lasers in the local network. So this wraps the program into a small
# app and lets macOS start it. Everything else (tests, preview) runs as usual.
exe=$1
shift
case "$exe" in
*/endlaser) ;;
*) exec "$exe" "$@" ;;
esac

here=$(cd "$(dirname "$0")" && pwd) || exit 1
exe=$(cd "$(dirname "$exe")" && pwd)/endlaser
app=$exe.app
stamp=$exe.app.stamp

# Only wrap it again when something has changed: for macOS, a changed app is a
# new one, and it asks again.
now=$(cat "$exe" "$here/Info.plist" "$0" | cksum)
if [ ! -d "$app" ] || [ "$(cat "$stamp" 2>/dev/null)" != "$now" ]; then
    rm -rf "$app" "$stamp"
    mkdir -p "$app/Contents/MacOS"
    cp "$exe" "$app/Contents/MacOS/endlaser"
    version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$here/../Cargo.toml" | head -n 1)
    sed -e "s/@VERSION@/$version/" -e "s/@MACOS@/14.6/" -e "s/\.endlaser</.endlaser.dev</" \
        "$here/Info.plist" >"$app/Contents/Info.plist"
    codesign --force --sign - "$app" 2>/dev/null || exit 1
    echo "$now" >"$stamp"
fi

# Ctrl+C or a closed terminal ends the app too. It switches the lasers off
# first.
stop() {
    trap '' INT TERM HUP
    pkill -TERM -f "^$app/Contents/MacOS/endlaser"
    exit 130
}
trap stop INT TERM HUP

# Its messages appear here, if this is a terminal.
if out=$(tty); then
    open -n -W --stdout "$out" --stderr "$out" "$app" --args "$@" &
else
    open -n -W "$app" --args "$@" &
fi
wait $!
