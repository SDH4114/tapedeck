# Tapedeck

A retro tape-deck internet radio player for macOS, written in Rust with Tauri v2.

A small window with an orange body, a cassette whose reels spin while music plays, and an amber LCD display with a live spectrum. Pick a mood (lo-fi, jazz, ambient, chillout, synthwave, classical) or search for a station. While the app runs, a cassette icon sits in the menu bar. Cmd+W closes the window and the app leaves the Dock, but the music keeps playing; click the menu bar icon (or the Dock icon while it is there) to bring the window back. Cmd+Q quits completely. The window can be resized and comes back where you left it.

- Stations come from the open [Radio Browser](https://api.radio-browser.info) catalog, by mood tag or name search. Previous/next keys step through the list on screen.
- The current track comes from ICY stream metadata and scrolls on the display.
- 10-band equalizer (31 Hz–16 kHz, ±12 dB) with preamp and presets; it changes the radio sound itself. A 24-band spectrum analyzer drives the display.
- Favorites, volume, EQ and last station are saved between launches.
- Media keys and the Now Playing widget in Control Center work.
- Pomodoro timer (25/5, long break every 4 rounds by default). The time shows on the display, next to the menu bar icon (`● 24:13`) and on the Dock icon badge. A soft chime marks each phase; the radio drops to 15% during breaks.
- Sleep timer (15–90 min): the last 30 seconds fade out, then radio and ambient sounds stop.
- Ambient mixer on top of the radio: rain, waves, wind, fireplace, pink and brown noise, each with its own slider. All sounds are synthesized in Rust, there are no audio files.
- Interface in 10 languages: English, Chinese, Hindi, Spanish, Arabic (right-to-left), French, Bengali, Portuguese, Russian, Indonesian. The system language is picked by default; the menu in the title bar switches it.
- Audio is decoded in Rust (rodio + symphonia): MP3, AAC-LC, Ogg Vorbis, FLAC. HLS, Opus and HE-AAC streams are filtered out.

## Status

Version 1.0.0. The project is still in development, but the current build is stable for everyday use.

## Download

Get `Tapedeck.zip` from the [latest release](https://github.com/SDH4114/tapedeck/releases/latest), unzip it and move `Tapedeck.app` to Applications. It needs macOS on Apple Silicon.

The app is ad-hoc signed, not notarized by Apple, so macOS blocks the first launch. Either open it once, then allow it in System Settings → Privacy & Security → "Open Anyway", or remove the quarantine flag in Terminal:

```sh
xattr -dr com.apple.quarantine /Applications/Tapedeck.app
```

## Requirements (to build from source)

- macOS on Apple Silicon (tested on macOS 27)
- Rust 1.85+ (edition 2024)
- Node.js, only to run the Tauri CLI through `npx`

## Build and install the app

```sh
make app       # build src-tauri/target/release/bundle/macos/Tapedeck.app
make install   # build and copy to /Applications (replaces an old copy)
make open      # install and launch
```

`make install INSTALL_DIR=~/Applications` installs somewhere else. The bundle is ad-hoc signed: it runs on this Mac, but it is not notarized for distribution.

## Run from source

```sh
make dev       # same as: cd src-tauri && cargo run
```

## Tests and checks

```sh
make check     # cargo fmt --check, clippy -D warnings, cargo test
```

Live check without the UI. It needs the network, plays sound, prints the spectrum every second and switches the EQ to the bass preset halfway:

```sh
cargo run --example smoke -- lofi 10
cargo run --example smoke -- "name:Nightwave Plaza" 10
```

Listen to the ambient sounds and the chime, or print their loudness and CPU cost:

```sh
cargo run --release --example ambient -- rain,fire 10
cargo run --release --example ambient -- chime
cargo run --release --example ambient -- stats
```

## Icons

`scripts/make_icons.py` draws the app icon (a cream cassette on orange) and the menu bar template icon with the Python standard library. To regenerate the bundle icons:

```sh
python3 scripts/make_icons.py
cd src-tauri && npx @tauri-apps/cli@2 icon icons/source.png
```

## Project structure

```
src-tauri/          Rust app (Tauri)
  src/lib.rs        Tauri setup, commands, Dock badge, focus and spectrum threads
  src/window.rs     main window, Dock visibility, saved size and position
  src/tray.rs       menu bar icon, its menu (10 languages), timer title
  src/player.rs     audio thread, stream thread, ring buffer
  src/eq.rs         10-band equalizer and presets
  src/analyzer.rs   audio taps and FFT spectrum
  src/ambient.rs    procedural ambient sounds, mix, chime
  src/dsp.rs        noise, filters, biquad, FFT, smoothing, shared gains
  src/focus.rs      pomodoro and sleep timer state machines
  src/radio.rs      Radio Browser client, moods, stream filters
  src/icy.rs        ICY metadata reader
  src/store.rs      settings.json (favorites, volume, EQ, ambient, pomodoro, window, language)
  src/media.rs      media keys, Now Playing
  examples/smoke.rs live playback, spectrum and EQ check
  examples/ambient.rs listen to ambient sounds, loudness and CPU stats
ui/                 window UI: plain HTML/CSS/JS, no bundler
  i18n.js           interface strings in 10 languages
scripts/            icon generator
```
