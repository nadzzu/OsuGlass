<p align="center"><a href="README.md">English</a>　·　<a href="README.ru.md">Русский</a>　·　<strong>Deutsch</strong></p>

![OsuGlass 0.2.66 für osu! stable unter Windows x64. Der Visualizer wechselt von Balken zu Liquid Wave.](media/banner.gif)

# OsuGlass

**Finde eine Beatmap, spiele sie und sieh dir die Jumps an, bei denen du danebenlagst.** OsuGlass ist ein Windows-Overlay für osu! stable. Mit **Umschalt + Tab** blendest du die Seitenleisten ein und aus. Beim Spielen verschwinden die Leisten und Klicks gelangen durch die Widgets direkt ins Spiel.

**[Für Windows x64 herunterladen](OsuGlassRust-0.2.66.exe?raw=1)**　·　[SHA-256](SHA256SUMS.txt)　·　[Quellcode](rust)　·　[Designgalerie](media/themes.gif)

## Erste Schritte

1. Speichere `OsuGlassRust-0.2.66.exe` in einem Ordner mit Schreibzugriff. Starte zuerst osu! stable und dann OsuGlass.
2. Bewege den Mauszeiger über **Beatmaps**. Suche nach Titel, Sternen, Genre, Status oder Länge. Du kannst einen Ausschnitt anhören und die Lautstärke anpassen. Die Downloads kommen vom hinai-Mirror und seinen Partnern. OsuGlass prüft das Archiv und übergibt es zum Import an osu! stable. Die Verfügbarkeit hängt von der jeweiligen Map ab.
3. Öffne über das Zahnrad die Einstellungen. Wähle unter **Allgemein** die Sprache und das Design. Trage unter **Tasten** deine beiden osu!-Tasten ein.
4. Spiele eine Map mit aktivierter automatischer Aufnahme. Öffne danach **Analyse**, um einzelne Stellen anzusehen.

Am besten funktioniert das Overlay im Fenstermodus oder im randlosen Fenster. Im exklusiven Vollbildmodus kann es unsichtbar bleiben.

## Beim Spielen

| Live-PP | Tastenanschläge |
| :---: | :---: |
| ![Rollende PP-Ziffern mit Genauigkeitsfarbe und Fortschrittsanzeige](media/pp.gif) | ![Zwei Tastenzähler mit Leuchtspuren und Funken beim Loslassen](media/keys.gif) |
| Der Rahmen zeigt den Anteil der gewerteten Objekte. Gold erscheint, wenn deine aktuellen PP den bisherigen lokalen Bestwert auf dieser Schwierigkeit übertreffen. | Die Länge der Leuchtspur zeigt, wie lange du die Taste hältst. Farbe, Dicke, Richtung und Geschwindigkeit lassen sich einzeln einstellen. |

Standardmäßig kennzeichnet **≈** eine PP-Schätzung anhand deiner Tastenanschläge. Mit **Visualizer → PP aus osu! stable lesen** greift OsuGlass lesend auf den Spielspeicher zu, um Treffer, Combo, Punktestand und Mods zu erfassen. Dafür ist die passende lokale `.osu`-Datei erforderlich. Ein Strich bedeutet, dass keine Daten verfügbar sind. Die beiden Modi haben getrennte lokale Bestwerte.

### Nach dem Spielen

![Animierte Ergebniskarte mit PP, Genauigkeit, höchster Combo und Fehlschlägen](media/end-de.gif)

Sobald OsuGlass einen abgeschlossenen Durchlauf erkennt, zeigt es vier Sekunden lang PP, Genauigkeit, höchste Combo und Fehlschläge an. Schätzungen anhand der Tastenanschläge sind gekennzeichnet.

## Replay analysieren

Wähle unter **Analyse** eine Markierung aus, um das Replay im Overlay zu öffnen. Filtere nach Timing, Aim oder Fehlschlägen. Mit **−2 s** siehst du, was unmittelbar vor dem Fehler passiert ist. Du kannst auch ein lokales `.osr`-Replay und die zugehörige `.osu`-Datei öffnen.

![Zeitleiste, Cursorbewegung und Markierungen für zu frühe, zu späte und verfehlte Treffer](media/review-de.gif)

Die Analyse umfasst Tablet-Fläche, Tapping, Aim, Reading, Stamina und Speed. Die Schwierigkeitskurve hilft dir, anspruchsvolle Passagen zu finden.

## Acht Designs

[![Deutsche Designauswahl mit aktiviertem Cyberpunk-Design](media/settings-de.png)](media/themes.gif)

[Alle acht Designs als Animation](media/themes.gif)　·　[Einstellungen für Leuchteffekte](media/glow-de.png)

Sakura · Cyberpunk · Midnight · Aurora · Blood Moon · Frost · Amethyst · Monochrome

**Eigene Palette** stellt deine vorherigen Farben wieder her. Unter **Visualizer** passt Adaptive Colors die Farben an das Hintergrundbild der Map an. Edge Glow lässt die Ränder im Takt aufleuchten und Shockwave erzeugt eine Lichtwelle an den schwierigsten Stellen. Unter **Leuchten** stellst du Combo Aura und die kurze Unschärfe beim Öffnen mit Umschalt + Tab ein. Combo Aura verstärkt das Leuchten bei jeweils 100 weiteren Combo-Punkten. Hier kannst du auch die Ergebniskarte ausblenden.

*Das Banner und die Vorschauen wurden mit dem Renderer der App und Beispieldaten erstellt. Das Banner zeigt den Visualizer.*

## Lokale Daten und Build

Einstellungen, Aufnahmen und lokale Bestwerte liegen neben der EXE-Datei. Wenn du ein Konto verknüpfst, behalte `account-rust.bin` für dich. Für die Menüunschärfe nutzt OsuGlass ein verkleinertes Bild des aktiven osu!-Fensters im Arbeitsspeicher. Es wird nicht auf der Festplatte gespeichert.

Installiere [Rust](https://rustup.rs/) unter Windows x64 und führe den folgenden Befehl im Stammverzeichnis des Repositorys aus.

```powershell
cargo build --release --locked --manifest-path rust/Cargo.toml
```

Die fertige Datei liegt unter `rust/target/release/osu-glass.exe`. Die Onlinefunktionen verwenden `curl.exe`.

OsuGlass ist ein unabhängiges Community-Projekt. [Lizenzen und Hinweise](licenses) · [osu-memory-reader](licenses/osu-memory-reader/NOTICE)
