#!/bin/bash
# Fertige Programme und Pakete bauen (in WSL oder unter Linux): Stimmpult.exe, linux/stimmpult, dist/
set -e
cd "$(dirname "$0")/.."
# Die Version steht nur in Cargo.toml; stimmpult.rc ist eine Vorlage dafür
v=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
sed "s/@PUNKT@/$v/; s/@KOMMA@/${v//./,},0/" symbol/stimmpult.rc > symbol/tmp.rc
(cd symbol && "$HOME/.local/bin/zig" rc /fo stimmpult.res tmp.rc); rm symbol/tmp.rc
bash tools/cargo-win.sh build --release --bin stimmpult & w=$!
bash tools/cargo.sh build --release --bin stimmpult
wait $w
mkdir -p linux
cp "$HOME/stimmpult-win/x86_64-pc-windows-gnu/release/stimmpult.exe" Stimmpult.exe
cp "$HOME/stimmpult-target/release/stimmpult" linux/stimmpult
if grep -aqE "STIMMPULT_TEST(SERVER|VERSION|KNOPF)" Stimmpult.exe linux/stimmpult; then echo "FEHLER: Prüfbau statt fertiger Fassung"; exit 1; fi

# Pakete für das Release. Die Namen erwartet auch der Updater (src/update.rs), nicht ändern
python3 tools/lizenzen.py
rm -rf dist && mkdir -p dist
texte="README.md LICENSE LIZENZEN-DRITTER.md"
python3 - $texte <<'P'
import sys, zipfile
texte = sys.argv[1:]
with zipfile.ZipFile("dist/Stimmpult-windows-x64.zip", "w", zipfile.ZIP_DEFLATED) as z:
    for f in ["Stimmpult.exe", *texte]:
        z.write(f, f"Stimmpult/{f}")
P
tar --owner=0 --group=0 --numeric-owner --mode=u+rw,go+r --transform='s,^linux/,,;s,^,stimmpult/,' -czf "dist/stimmpult-linux-x64.tar.gz" linux/stimmpult $texte
(cd dist && sha256sum * > SHA256SUMS)
echo "Fertig: Version $v, Release-Dateien in dist/"
