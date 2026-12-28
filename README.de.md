# OsuGlass

[English](README.md) · [Русский](README.ru.md) · **Deutsch**

![OsuGlass-Produktillustration](github-preview.png)

**Ein schlankes, anpassbares Glassmorphism-Overlay für osu! stable unter Windows.**

[OsuGlass v0.2.39 für Windows herunterladen](OsuGlassRust-0.2.39.exe) · [Quellcode](rust)

## Funktionen

| Funktion | Beschreibung |
|---|---|
| Spiel-Overlay | Seitenpanels mit Shift+Tab ein- und ausblenden. |
| Gameplay-Analyse | Aim, Tapping, Reading, Tablet-Fläche, Geschwindigkeit und Ausdauer anhand von Aufnahmen auswerten. |
| Replay-Viewer | Lokale Replays, Timing und geschätzte Fehlermarkierungen ansehen. |
| Beatmap-Suche | Nach Titel, Genre und Sternen filtern, Spieldauer anzeigen und lokale .osz-Dateien importieren. |
| Live-Widgets | Audio-Visualizer, Tasten-Overlay mit Haltespuren und Anschlagzahlen, PP-Zähler über tosu. |
| Anpassung | Transparenz, Farbe, Leuchten, Position und Bildschirmvorschau einstellen. |
| Sprachen | Englisch als Standard; Russisch und Deutsch unter Einstellungen → Allgemein. |

![Konzeptillustration der Einstellungen und Widgets](interface-preview.png)

*Die Bilder sind Illustrationen der Benutzeroberfläche. Die Anwendung nutzt native Windows-Overlay-Fenster.*

## Erste Schritte

1. Lade `OsuGlassRust-0.2.39.exe` herunter und lege die Datei in einen beschreibbaren Ordner.
2. Starte osu! stable und anschließend OsuGlass.
3. Drücke **Shift+Tab**, um das Overlay zu öffnen. Die Einstellungen erreichst du über das Zahnradsymbol.
4. Starte für Live-PP [tosu](https://github.com/tosuapp/tosu/releases) mit seiner lokalen API auf Port 24050.

Die Sprachauswahl wird automatisch gespeichert. Einstellungen und Spielsitzungen bleiben neben der ausführbaren Datei.

Das Overlay ist für den Fenster- und randlosen Modus vorgesehen. Die Unterstützung des exklusiven Vollbildmodus hängt von Windows und der Grafikkonfiguration ab.

## Aus dem Quellcode bauen

Erfordert Windows x64 und [Rust](https://rustup.rs/).

```powershell
cargo build --release --locked --manifest-path rust/Cargo.toml
```

Die ausführbare Datei wird unter `rust/target/release/osu-glass.exe` erstellt.

OsuGlass ist ein unabhängiges Community-Projekt und steht nicht in Verbindung mit den Entwicklern von osu!.
