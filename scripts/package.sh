#!/bin/sh
# Build cas and cas-menubar for Apple silicon and Intel, join each pair into
# one universal binary, and pack them into dist/cas-<version>-macos-universal.tar.gz.
set -eu
cd "$(dirname "$0")/.."

version="$(cargo pkgid -p cas | sed 's/.*[#@]//')"
name="cas-$version-macos-universal"

for target in aarch64-apple-darwin x86_64-apple-darwin; do
    cargo build --release --locked --target "$target" -p cas -p cas-menubar
done

rm -rf "dist/$name"
mkdir -p "dist/$name"
for program in cas cas-menubar; do
    lipo -create -output "dist/$name/$program" \
        "target/aarch64-apple-darwin/release/$program" \
        "target/x86_64-apple-darwin/release/$program"
    # Joining keeps each half's signature; sign the result so that is certain.
    codesign --force --sign - "dist/$name/$program"
done
cp LICENSE README.md "dist/$name/"

cd dist
tar -czf "$name.tar.gz" "$name"
shasum -a 256 "$name.tar.gz" > "$name.tar.gz.sha256"
echo "dist/$name.tar.gz"
