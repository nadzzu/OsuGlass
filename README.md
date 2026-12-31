<p align="center"><strong>English</strong>　·　<a href="README.ru.md">Русский</a>　·　<a href="README.de.md">Deutsch</a></p>

![OsuGlass 0.2.66 for osu! stable on Windows x64. The audio visualizer switches between bars and Liquid Wave.](media/banner.gif)

# OsuGlass

**Find a beatmap, play it and review the jumps you missed.** OsuGlass is a Windows overlay for osu! stable. Press **Shift + Tab** to toggle the side panels. During play, the panels tuck away and the widgets let clicks pass through to the game.

**[Download the Windows x64 app](OsuGlassRust-0.2.66.exe?raw=1)**　·　[SHA-256](SHA256SUMS.txt)　·　[Source](rust)　·　[Theme gallery](media/themes.gif)

## First play

1. Save `OsuGlassRust-0.2.66.exe` in a folder you can write to. Start osu! stable and run OsuGlass.
2. Hover over **Maps** to search by title, star rating, genre, status or length. Preview a track and adjust its volume. Downloads use the hinai mirror and its partners. OsuGlass checks the archive and sends it to osu! stable for import. Availability varies by map.
3. Open the gear and choose **General → Language** or **General → Theme**. In **Keys**, set the two keys you use in osu!.
4. Play a beatmap. With automatic recording enabled, open **Analytics** afterwards to review the session.

Windowed or borderless mode works best. Exclusive fullscreen can hide the overlay.

## During play

| Live PP | Key presses |
| :---: | :---: |
| ![Rolling PP digits, an accuracy tint and a progress outline](media/pp.gif) | ![Two key counters with animated hold trails and release sparks](media/keys.gif) |
| The outline tracks judged objects. Gold means current PP has passed a previous local best on this difficulty. | Trail length shows hold time. Set trail color, thickness, direction and speed separately. |

By default, **≈** marks PP estimated from taps. **Visualizer → Use osu! stable data for PP** enables read-only access to game memory for hit counts, combo, score and mods. It needs a matching local `.osu` file. A dash means no reading is available. OsuGlass keeps local bests for the two modes separately.

### At the finish

![Animated finish card showing PP, accuracy, max combo and misses](media/end-en.gif)

The four-second card shows PP, accuracy, max combo and misses when OsuGlass detects a completed play. Tap-based results are marked as estimates.

## Review a play

Choose a marker in **Analytics** to open the replay inside the overlay. Filter by timing, aim or misses. Press **−2 s** to see how you approached the mistake. You can also load a local `.osr` replay and its `.osu` beatmap.

![Replay timeline, cursor path and early, late and missed hit markers](media/review-en.gif)

Review tablet area, tapping, aim, reading, stamina and speed. The difficulty graph helps you find the hardest sections.

## Eight themes

[![Theme picker in English with Cyberpunk selected](media/settings-en.png)](media/themes.gif)

[See all eight themes in motion](media/themes.gif)　·　[Glow settings](media/glow-en.png)

Sakura · Cyberpunk · Midnight · Aurora · Blood Moon · Frost · Amethyst · Monochrome

**Custom palette** restores your previous colors. In **Visualizer**, Adaptive Colors samples the local map background, Edge Glow follows the beat and Shockwave highlights the strongest peaks. In **Glow**, adjust Combo Aura, which brightens the widgets every 100 combo, and the brief Shift + Tab blur. You can also hide the finish card here.

*The banner and previews use the app’s renderer with simulated input and sample scores. The banner is a showcase of the visualizer.*

## Local data and build

Settings, session data and local records are stored beside the executable. If you connect an account, keep `account-rust.bin` private. Menu blur uses a reduced frame of the active osu! window in memory and does not save it to disk.

To build on Windows x64, install [Rust](https://rustup.rs/) and run this command from the repository root.

```powershell
cargo build --release --locked --manifest-path rust/Cargo.toml
```

The build produces `rust/target/release/osu-glass.exe`. The online features use `curl.exe`.

OsuGlass is an independent community project. [Third-party notices](licenses) · [osu-memory-reader](licenses/osu-memory-reader/NOTICE)
