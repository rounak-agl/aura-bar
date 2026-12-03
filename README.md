# Aura Bar

A music-reactive colour glow behind the GNOME top bar. It takes its colours
from the album art of whatever Spotify is playing, and moves with the music:

- **Equaliser** – the bar is a mirrored equaliser: bass glows in the centre,
  mids around it, hi-hats and vocals toward the edges.
- **Beat ripples** – each beat sends a ripple from the centre to both edges.
- **Bass bloom** – big kicks briefly stretch the glow below the bar.
- **Glow below the bar** – a soft spill of colour under the bar, so even a
  thin bar has presence.
- **Chorus lift** – when a song moves into a louder section (chorus, drop),
  colours get richer, effects stronger and the glow deeper, then ease back.
- **Lyric shimmer** – with the [spotify-lyrics] extension installed, each new
  lyric line sends a soft comet of light along the bar, left to right.
- **Song-change sweep** – a new track's colours wipe in across the bar.
- **Colour themes** – album art, your wallpaper, or Aurora, Sunset, Ocean, Mono.
- **Focus timer** – a Pomodoro timer: with no music the bar fills with colour
  as the session goes by; with music, progress runs along its bottom edge.
  A notification and a warm break colour when it's time to rest.

[spotify-lyrics]: https://extensions.gnome.org/

It is designed to sit in your peripheral vision while you work or study,
and to stay out of the way of other extensions: it draws on its own layer
*underneath* the panel and never touches the panel's contents.

## Safe by design

- **No flashing.** Every pixel is a blend of a "base" and a "peak" colour
  whose luminance differs by at most 0.075 (WCAG counts 0.10 as a flash).
  Effects that change opacity, like bass bloom, are rate-limited to under
  3 per second.
- **Readable text.** Colours are capped at a lightness that keeps white
  top-bar text above 4.5:1 contrast.
- **Muted reds**, which WCAG treats more strictly.
- Follows GNOME's *Reduce animation* setting (still colours only).

These rules live in the colour engine and are checked by its tests.

## How it works

```
Spotify ──audio──▶ pw-record ──▶ aura-helper (Rust) ──JSON frames, 30/s──▶ GNOME extension (GJS)
        ──MPRIS (D-Bus): playing? album art──▶        FFT, beats, bands,       smooths frames, draws
                                                       album palette (OKLab)    with a GLSL shader
```

- `helper/` – the Rust program that listens and decides the colours.
  - `audio.rs` captures Spotify's output with PipeWire and analyses it
    (FFT, spectral-flux beat detection, 8 frequency bands, major/minor).
  - `mpris.rs` reads play state and album art over D-Bus.
  - `palette.rs` picks colours from the album art (k-means in OKLab).
  - `engine.rs` turns music into colour frames and enforces the safety rules.
- `extension/` – the GNOME Shell extension: the shader layer, the top-bar
  menu and the settings schema.
- `dev/` – a headless nested GNOME Shell test that takes screenshots,
  with a fake helper that plays synthetic beats and a fake lyrics extension.

## Requirements

- GNOME Shell 46 (Ubuntu 24.04), PipeWire with `pw-record` and `pw-dump`
- Spotify desktop app
- Rust 1.92+ to build the helper

## Install

```bash
./install.sh
```

This builds the helper into `~/.local/bin/aura-helper`, compiles the
settings schema and links the extension into
`~/.local/share/gnome-shell/extensions/`. Then reload GNOME Shell
(X11: <kbd>Alt</kbd>+<kbd>F2</kbd>, `r`; Wayland: log out and back in) and run:

```bash
gnome-extensions enable aura-bar@rounak-agl.github.io
```

## Use

Click the Aura Bar icon in the top bar:

| Control | What it does |
|---|---|
| On / off | Off stops listening completely (no CPU use) |
| Mode ▸ | **Study** calm and slow · **Flow** balanced · **Vibe** lively |
| Colours ▸ | Album art · Wallpaper · Aurora · Sunset · Ocean · Mono |
| Focus timer ▸ | start/stop, focus length (5–90 min), break length (1–30 min) |
| Brightness | 30–100 % (100 % is the brightest that keeps text readable) |
| Beat reaction | 0–200 % strength of the equaliser and ripples |
| Glow below bar | 0–48 px soft spill under the bar |
| Effects ▸ | Beat ripples · Bass bloom · Chorus lift · Lyric shimmer (needs spotify-lyrics) |

Terminal preview without GNOME: `~/.local/bin/aura-helper --preview`

Replay scripted or recorded measurements through the colour engine (no Spotify
needed; prints the frames the extension would receive):

```bash
echo '{"loud": 0.8, "onset": true, "bands": [1,0.4,0,0,0,0,0.3,0.2]}' | aura-helper --replay --mode vibe
```

## Develop

```bash
cd helper && cargo test && cargo clippy   # engine safety tests
dev/nested-test.sh                        # invisible GNOME Shell + screenshots
dev/nested-test.sh --real                 # same, with the real helper and Spotify
```

Logs: `journalctl --user -f -o cat | grep -i aura`
