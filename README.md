# OsuGlass

**English** · [Русский](README.ru.md) · [Deutsch](README.de.md)

![OsuGlass product illustration](github-preview.png)

**A lightweight, customizable glass-style overlay for osu! stable on Windows.**

[Download OsuGlass v0.2.39 for Windows](OsuGlassRust-0.2.39.exe) · [Source code](rust)

## Features

| Feature | What it does |
|---|---|
| Gaming overlay | Show or hide the side panels with Shift+Tab. |
| Gameplay analytics | Review aim, tapping, reading, tablet area, speed and stamina across recorded sessions. |
| Replay review | Inspect local replays, timing and estimated miss markers. |
| Beatmap discovery | Search by title, genre and star rating; view map duration and import local .osz files. |
| Live widgets | Audio visualizer, key overlay with hold trails and per-key counts, and PP counter using tosu. |
| Personalization | Configure opacity, color, glow, layout and on-screen preview. |
| Languages | English by default, Russian and German available in Settings → General. |

![Concept illustration of the OsuGlass settings and widgets](interface-preview.png)

*The images are interface illustrations. The application uses native Windows overlay windows.*

## Getting started

1. Download `OsuGlassRust-0.2.39.exe` and place it in a writable folder.
2. Launch osu! stable, then run OsuGlass.
3. Press **Shift+Tab** to show the overlay. Open the gear icon to change its settings.
4. For live PP, launch [tosu](https://github.com/tosuapp/tosu/releases) with its local API on port 24050.

The language selection is saved automatically. Settings and recording sessions stay beside the executable.

OsuGlass uses separate overlay windows. Windowed and borderless modes are the intended configurations; exclusive fullscreen support depends on Windows and your graphics configuration.

## Build from source

Requires Windows x64 and [Rust](https://rustup.rs/).

```powershell
cargo build --release --locked --manifest-path rust/Cargo.toml
```

The executable is produced at `rust/target/release/osu-glass.exe`.

OsuGlass is an independent community project and is not affiliated with the osu! developers.
