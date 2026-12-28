#!/usr/bin/env python3
"""Schreibt LIZENZEN-DRITTER.md: alle Bibliotheken in den fertigen Programmen samt Lizenztexten.
Aufruf (Linux/WSL): python3 tools/lizenzen.py"""
import json, pathlib, subprocess

wurzel = pathlib.Path(__file__).resolve().parent.parent
pakete = {}
for ziel in ("x86_64-pc-windows-gnu", "x86_64-unknown-linux-gnu"):
    m = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--format-version", "1", "--filter-platform", ziel], cwd=wurzel))
    alle = {p["id"]: p for p in m["packages"]}
    kanten = {n["id"]: [d["pkg"] for d in n["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
              for n in m["resolve"]["nodes"]}
    offen, gesehen = [m["resolve"]["root"]], set()
    while offen:
        i = offen.pop()
        if i not in gesehen:
            gesehen.add(i)
            offen += kanten[i]
    for i in gesehen - {m["resolve"]["root"]}:
        pakete[i] = alle[i]

zeilen, texte, ohne = [], {}, []
for p in sorted(pakete.values(), key=lambda p: (p["name"], p["version"])):
    name = f'{p["name"]} {p["version"]}'
    zeilen.append(f'| [{name}]({p.get("repository") or "https://crates.io/crates/" + p["name"]}) | {p["license"] or "siehe Lizenztext"} |')
    ordner = pathlib.Path(p["manifest_path"]).parent
    dateien = [f for f in sorted(ordner.rglob("*"))
               if f.is_file() and f.suffix.lower() in ("", ".md", ".txt")
               and f.name.lower().startswith(("license", "licence", "copying", "notice", "unlicense", "ofl", "ufl"))]
    if not dateien:
        ohne.append(name)
    for f in dateien:
        t = f.read_text(encoding="utf-8", errors="replace").replace("\r\n", "\n").strip()
        texte.setdefault(t, []).append(name)

aus = ["# Bibliotheken anderer Autoren", "",
       "Stimmpult enthält die folgenden Bibliotheken. Automatisch erstellt mit `tools/lizenzen.py`.", "",
       "Ohne eigene Lizenzdatei im Paket (es gilt die in der Tabelle genannte Lizenz, die Texte stehen unten bei",
       "anderen Bibliotheken): " + ", ".join(ohne) + ".", "",
       "| Bibliothek | Lizenz |", "|---|---|", *zeilen, "", "## Lizenztexte", ""]
for t, namen in sorted(texte.items(), key=lambda x: x[1][0]):
    aus += [f'### {", ".join(dict.fromkeys(namen))}', "", "~~~text", t, "~~~", ""]
(wurzel / "LIZENZEN-DRITTER.md").write_text("\n".join(aus), encoding="utf-8", newline="\n")
print(len(pakete), "Bibliotheken,", len(texte), "Texte; ohne eigene Lizenzdatei:", ", ".join(ohne))
print("Lizenzen:", sorted({p["license"] or "?" for p in pakete.values()}))
