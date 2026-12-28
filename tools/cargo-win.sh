#!/bin/bash
# Windows-Fassung bauen (in WSL oder unter Linux, mit zig als Linker): bash tools/cargo-win.sh build --release
set -e
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
export PATH="$HOME/.local/bin:$PATH" CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/stimmpult-win}"
# Pfade des Baurechners (samt Benutzername) nicht ins Programm schreiben
export RUSTFLAGS="--remap-path-prefix=$HOME=/bau ${RUSTFLAGS:-}"
cd "$here/.."
sub="$1"; shift
[ "$sub" = "build" ] && sub=zigbuild
exec cargo-zigbuild "$sub" --target x86_64-pc-windows-gnu "$@"
