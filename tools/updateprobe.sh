#!/bin/bash
# Prüfbauten für den Updater herstellen (in WSL oder unter Linux): bash tools/updateprobe.sh <Zielordner>
# Danach im Zielordner: linux/updateprobe linux   bzw. unter Windows: windows\updateprobe.exe windows
# Prüfbauten sprechen mit einem lokalen Testserver und dürfen nie weitergegeben werden.
set -e
ziel="$1"; [ -n "$ziel" ] || { echo "Zielordner fehlt"; exit 1; }
cd "$(dirname "$0")/.."
bauen() { # Bauskript, Zielplattform-Unterordner, Endung, Ordner, Ablage
  mkdir -p "$ziel/$4"
  export CARGO_TARGET_DIR="$5"
  while read -r v f; do
    STIMMPULT_TESTVERSION=$v STIMMPULT_TESTFEHLER=$f bash "tools/$1" build --release --features testbau --bin stimmpult 2>&1 | grep -E "^error" -A9 || true
    cp "$5/$2release/stimmpult$3" "$ziel/$4/$v$3"
  done <<< $'9.0.0 nein\n9.1.0 nein\n9.2.0 absturz\n9.3.0 haenger\n9.4.0 selbsttest'
  bash "tools/$1" build --release --features testbau --example updateprobe 2>&1 | grep -E "^error" -A9 || true
  cp "$5/$2release/examples/updateprobe$3" "$ziel/$4/"
}
bauen cargo.sh "" "" linux "$HOME/stimmpult-pruefbau" & p=$!
bauen cargo-win.sh x86_64-pc-windows-gnu/ .exe windows "$HOME/stimmpult-pruefbau-win"
wait $p
