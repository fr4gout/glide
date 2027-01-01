#!/bin/sh
# Build a portable archive for the current Linux host.
set -eu
cd "$(dirname "$0")/.."
cargo build --release --locked --bins
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
name="Glide_${version}_linux_$(uname -m)"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
mkdir -p "release" "$stage/$name"
cp "${CARGO_TARGET_DIR:-target}/release/Glide" "${CARGO_TARGET_DIR:-target}/release/GlidePanel" "$stage/$name/"
cp LICENSE assets/Onest-OFL.txt "$stage/$name/"
cp docs/linux.md "$stage/$name/README.md"
tar -czf "release/$name.tar.gz" -C "$stage" "$name"
echo "release/$name.tar.gz"
