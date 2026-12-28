#!/bin/bash
# Linux-Fassung bauen/testen (in WSL oder unter Linux): bash tools/cargo.sh test | build --release
set -e
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
export PATH="$HOME/.local/bin:$PATH" CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/stimmpult-target}"
# Pfade des Baurechners (samt Benutzername) nicht ins Programm schreiben
export RUSTFLAGS="--remap-path-prefix=$HOME=/bau ${RUSTFLAGS:-}"
cd "$here/.."
exec cargo "$@"
