# Stimmpult

Bearbeitet dein Mikrofon live und gibt es als virtuelles Mikrofon an Discord (oder jedes andere Programm) weiter.
Für Windows und Linux, kostenlos und quelloffen, ohne Konto und ohne Internetverbindung.

![Pegel, Equalizer, Rauschfilter, Kompressor und Limiter](docs/fenster.png)

Kette: Eingangspegel → Rauschfilter → Tiefschnitt → Rauschsperre → Equalizer (4 Bänder) → Kompressor → Ausgangspegel → Limiter.

## Herunterladen

Fertige Programme gibt es unter [Releases](https://github.com/Der-Daniel1980/Stimmpult/releases/latest):

- **Windows 10/11:** ZIP entpacken, `Stimmpult.exe` starten. Das Programm ist nicht signiert, Windows kann deshalb warnen.
- **Linux (x86-64, PipeWire oder PulseAudio):** Archiv entpacken, `./stimmpult` starten.

Nichts wird installiert; zum Entfernen genügt es, die Dateien zu löschen.

## Benutzen

1. Stimmpult starten und oben das Mikrofon wählen.
2. In Discord unter „Sprache & Video“ das grün angezeigte Mikrofon als Eingabegerät wählen.
3. Normal sprechen und den Eingangspegel so drehen, dass der Balken im hellen Bereich ausschlägt.
4. Bei „Klang“ eine Vorlage anklicken und nach Geschmack nachdrehen.

Stimmpult muss laufen, solange du sprichst; minimieren ist in Ordnung.
Wenn der Rauschfilter an ist, schalte die Rauschunterdrückung in Discord (Krisp) am besten aus: zwei hintereinander
lassen die Stimme oft blechern klingen.

**Testen:** „Mich selbst hören“ spielt dich live auf dem gewählten Gerät ab (Kopfhörer benutzen).
„Aufnehmen“ nimmt bis zu 30 Sekunden auf, „Anhören“ spielt sie in Schleife, während du an den Reglern drehst.
„Vergleich: Original“ schaltet die Bearbeitung zum Vergleichen aus, auch für Discord.

**Regler:** ziehen oder Mausrad, mit Umschalt feiner, Doppelklick setzt zurück. Zahlen lassen sich anklicken und eintippen.

## Rauschfilter

Er benutzt [RNNoise](https://jmvalin.ca/demo/rnnoise/), ein kleines neuronales Netz, das Sprache von Geräuschen trennt.

- **Stärke:** wie viel vom Geräusch verschwindet, auch während du sprichst. Klingt die Stimme dünn, weniger nehmen.
- **Pausen:** wie viel leiser es zusätzlich wird, solange keine Sprache erkannt wird.

Gemessen mit einer Computerstimme und künstlichen Geräuschen bei −40 dB, Voreinstellung (90 %, 20 dB):

| Geräusch | in Sprechpausen | davon das Netz allein |
|---|---|---|
| Lüfter und Brummen | −39 dB | −38 dB (Stärke 100 %) |
| Tastenklicks | −25 dB | −7 dB (Stärke 100 %) |
| Weißes Rauschen | −18 dB | −11 dB (Stärke 100 %) |

Tastenklicks **während** des Sprechens bleiben also teilweise hörbar, und reine Pfeif- oder Pieptöne lässt das Netz durch.
Der Filter verzögert um 20 ms.

## Virtuelles Mikrofon

- **Windows:** benutzt ein vorhandenes virtuelles Gerät, „Steam Streaming Microphone“ (kommt mit Steam) oder
  [VB-CABLE](https://vb-audio.com/Cable/) (noch nicht getestet). Das Steam-Gerät ist belegt, während Steam Remote Play es braucht.
- **Linux:** legt „Stimmpult-Mikrofon“ selbst an (PipeWire oder PulseAudio).

Einstellungen und gespeicherte Aufnahmen: `%APPDATA%\Stimmpult` bzw. `~/.config/stimmpult`.

## Entwickeln

Gebaut wird unter Linux oder in WSL; für die Windows-Fassung braucht es zusätzlich `zig` und `cargo-zigbuild`.

    bash tools/cargo.sh test --lib                  # Klangtests
    bash tools/cargo.sh run --example durchlauf     # ganze Strecke mit Prüfton messen (lautlos)
    bash tools/cargo.sh run --example bedienung     # Oberfläche automatisch bedienen
    bash tools/cargo.sh run --example rauschtest -- sprache.wav   # Rauschfilter messen
    bash tools/fertigstellen.sh                     # beide Programme und die Pakete in dist/ bauen

`src/dsp.rs` Klang, `src/bruecke.rs` Umrechnung und Taktausgleich zwischen Geräten, `src/motor.rs` Steuerung,
`src/audio/` Gerätezugriff (`exklusiv.rs`: Eigenheiten des Steam-Treibers), `src/oberflaeche.rs` Fenster.

## Lizenz

[MIT](LICENSE). Enthaltene Bibliotheken, darunter RNNoise als [nnnoiseless](https://github.com/jneem/nnnoiseless)
(BSD-3-Clause): [LIZENZEN-DRITTER.md](LIZENZEN-DRITTER.md).
