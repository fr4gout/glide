#!/bin/sh
# Native build by default. --portable also produces static x86-64 and ARM64 packages.
set -eu
cd "$(dirname "$0")/.."
cargo test --locked
cargo build --release --locked --bins
id=glide@glide.local
out="$PWD/release"
mkdir -p "$out" target
stage=$(mktemp -d "$PWD/target/glide-package.XXXXXX")
cp linux/gnome/*.js linux/gnome/metadata.json LICENSE assets/Onest-OFL.txt "$stage/"
mkdir "$stage/schemas"
cp linux/gnome/schemas/*.xml "$stage/schemas/"
glib-compile-schemas --strict "$stage/schemas"
install -m755 linux/install.sh "$out/install.sh"
cp linux/README.md linux/x11-panel.py "$out/"
targets=${CARGO_TARGET_DIR:-target}
package() {
    arch=$1
    install -m755 "$2" "$stage/Glide"
    (cd "$stage" && zip -q -r "$stage.zip" .)
    mv "$stage.zip" "$out/$id.shell-extension.zip"
    archive="Glide-linux-$arch.tar.gz"
    tar -czf "$out/$archive" -C "$out" "$id.shell-extension.zip" install.sh README.md x11-panel.py
    printf 'Built %s\n' "$out/$archive"
}
if [ "${1:-}" = --portable ]; then
    export CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld
    export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld
    cargo build --release --locked --bin Glide --target x86_64-unknown-linux-musl --target aarch64-unknown-linux-musl
    # Leave the host bundle in release/ for local testing.
    case "$(uname -m)" in
        aarch64) order='x86_64 aarch64' ;;
        x86_64) order='aarch64 x86_64' ;;
        *) echo "Use a native build on this host." >&2; exit 1 ;;
    esac
    for machine in $order; do
        package "$machine" "$targets/$machine-unknown-linux-musl/release/Glide"
    done
else
    package "$(uname -m)" "$targets/release/Glide"
fi
