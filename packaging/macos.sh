#!/bin/sh
# Builds endlaser.app for Apple silicon and Intel in one, and packs it into
# dist/endlaser-<version>-mac.zip. Needs a Mac. Run: sh packaging/macos.sh
#
# The app is not signed with an Apple developer account. The signature made
# here ("ad hoc") names nobody; it only lets Apple silicon run the app at all
# and keeps macOS from calling the download damaged.
cd "$(dirname "$0")/.." || exit 1
set -e

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
target_dir=${CARGO_TARGET_DIR:-target}
name="endlaser-$version-mac"
folder="dist/$name"
app="$folder/endlaser.app"

# Recording system sound needs macOS 14.6 (see cpal, the audio library).
export MACOSX_DEPLOYMENT_TARGET=14.6

rustup target add aarch64-apple-darwin x86_64-apple-darwin
for target in aarch64-apple-darwin x86_64-apple-darwin; do
    cargo build --release --locked --bin endlaser --target "$target"
done

rm -rf "$folder" "dist/$name.zip"
mkdir -p "$app/Contents/MacOS"
lipo -create -output "$app/Contents/MacOS/endlaser" \
    "$target_dir/aarch64-apple-darwin/release/endlaser" \
    "$target_dir/x86_64-apple-darwin/release/endlaser"
sed -e "s/@VERSION@/$version/" -e "s/@MACOS@/$MACOSX_DEPLOYMENT_TARGET/" \
    packaging/Info.plist > "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"
cp LICENSE "$folder/LICENSE"

codesign --force --sign - "$app"
codesign --verify --strict "$app"

# ditto, unlike zip, keeps everything a Mac app needs.
ditto -c -k --norsrc --keepParent "$folder" "dist/$name.zip"
echo "Done: dist/$name.zip"
