# Tapedeck

Internet radio player for the macOS menu bar, written in Rust with Tauri v2.

Click the cassette icon in the menu bar, pick a mood (lo-fi, jazz, ambient, chillout, synthwave, classical), and the station keeps playing in the background.

- Stations come from the open [Radio Browser](https://api.radio-browser.info) catalog, by mood tag or name search.
- Shows the current track from ICY stream metadata, in the popover and optionally next to the menu bar icon.
- Favorites, volume and last station are saved between launches.
- Media keys and the Now Playing widget in Control Center work.
- Pomodoro timer (25/5, long break every 4 rounds by default) shown in the menu bar as `● 24:13`. A soft chime marks each phase; the radio drops to 15% during breaks.
- Sleep timer (15–90 min): the last 30 seconds fade out, then radio and ambient sounds stop.
- Ambient mixer on top of the radio: rain, waves, wind, fireplace, pink and brown noise, each with its own slider. All sounds are synthesized in Rust, there are no audio files.
- Light on memory: about 20 MB while the popover is closed. The popover's web view is created on open and destroyed on close.
- Audio is decoded in Rust (rodio + symphonia): MP3, AAC-LC, Ogg Vorbis, FLAC. HLS, Opus and HE-AAC streams are filtered out.

## Requirements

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

The app has no Dock icon. Look for the cassette in the menu bar.

To open the popover at launch without clicking the icon (debug builds only):

```sh
TAPEDECK_SHOW=1 cargo run
```

## Tests and checks

```sh
make check     # cargo fmt --check, clippy -D warnings, cargo test
```

Live check without the UI. It needs the network and plays sound:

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
  src/ambient.rs    procedural ambient sounds, mix, chime
  src/dsp.rs        noise, filters, smoothing, shared gains
  src/focus.rs      pomodoro and sleep timer state machines
  src/radio.rs      Radio Browser client, moods, stream filters
  src/icy.rs        ICY metadata reader
  src/store.rs      settings.json (favorites, volume, ambient, pomodoro)
  src/media.rs      media keys, Now Playing
  examples/smoke.rs live playback check
  examples/ambient.rs listen to ambient sounds, loudness and CPU stats
ui/                 popover UI: plain HTML/CSS/JS, no bundler
scripts/            icon generator
```
