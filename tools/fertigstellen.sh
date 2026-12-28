#!/bin/bash
# Fertige Programme und Pakete bauen (in WSL oder unter Linux): Stimmpult.exe, linux/stimmpult, dist/
set -e
cd "$(dirname "$0")/.."
(cd symbol && "$HOME/.local/bin/zig" rc stimmpult.rc)
bash tools/cargo-win.sh build --release --bin stimmpult & w=$!
bash tools/cargo.sh build --release --bin stimmpult
wait $w
mkdir -p linux
cp "$HOME/stimmpult-win/x86_64-pc-windows-gnu/release/stimmpult.exe" Stimmpult.exe
cp "$HOME/stimmpult-target/release/stimmpult" linux/stimmpult

# Pakete zum Weitergeben
python3 tools/lizenzen.py
v=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
rm -rf dist && mkdir -p dist
texte="README.md LICENSE LIZENZEN-DRITTER.md"
python3 - "$v" $texte <<'P'
import sys, zipfile
v, *texte = sys.argv[1:]
with zipfile.ZipFile(f"dist/Stimmpult-{v}-windows-x64.zip", "w", zipfile.ZIP_DEFLATED) as z:
    for f in ["Stimmpult.exe", *texte]:
        z.write(f, f"Stimmpult/{f}")
P
tar --owner=0 --group=0 --numeric-owner --mode=u+rw,go+r --transform='s,^linux/,,;s,^,stimmpult/,' -czf "dist/stimmpult-$v-linux-x64.tar.gz" linux/stimmpult $texte
(cd dist && sha256sum * > SHA256SUMS)
