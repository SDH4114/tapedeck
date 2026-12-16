# Tapedeck

Internet radio player for the macOS menu bar, written in Rust with Tauri v2.

Click the cassette icon in the menu bar, pick a mood (lo-fi, jazz, ambient, chillout, synthwave, classical), and the station keeps playing in the background.

- Stations come from the open [Radio Browser](https://api.radio-browser.info) catalog, by mood tag or name search.
- Shows the current track from ICY stream metadata, in the popover and optionally next to the menu bar icon.
- Favorites, volume and last station are saved between launches.
- Media keys and the Now Playing widget in Control Center work.
- Audio is decoded in Rust (rodio + symphonia): MP3, AAC-LC, Ogg Vorbis, FLAC. HLS, Opus and HE-AAC streams are filtered out.

## Requirements

- macOS on Apple Silicon (tested on macOS 27)
- Rust 1.85+ (edition 2024)
- Node.js, only to run the Tauri CLI through `npx`

## Run

```sh
cd src-tauri
cargo run
```

The app has no Dock icon. Look for the cassette in the menu bar.

To open the popover at launch without clicking the icon (debug builds only):

```sh
TAPEDECK_SHOW=1 cargo run
```

## Build the app bundle

```sh
cd src-tauri
npx @tauri-apps/cli@2 build
```

Result: `src-tauri/target/release/bundle/macos/Tapedeck.app`. The bundle is not signed or notarized.

## Tests and checks

```sh
cd src-tauri
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

Live check without the UI. It needs the network and plays sound:

```sh
cargo run --example smoke -- lofi 10
cargo run --example smoke -- "name:Nightwave Plaza" 10
```

## Icons

`scripts/make_icons.py` draws the tray and app icons with the Python standard library. To regenerate them:

```sh
python3 scripts/make_icons.py
cd src-tauri && npx @tauri-apps/cli@2 icon icons/source.png
```

## Project structure

```
src-tauri/          Rust app (Tauri)
  src/lib.rs        Tauri setup, tray, commands
  src/player.rs     audio thread, stream thread, ring buffer
  src/radio.rs      Radio Browser client, moods, stream filters
  src/icy.rs        ICY metadata reader
  src/store.rs      settings.json (favorites, volume)
  src/media.rs      media keys, Now Playing
  examples/smoke.rs live playback check
ui/                 popover UI: plain HTML/CSS/JS, no bundler
scripts/            icon generator
```
