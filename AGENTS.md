# AGENTS.md: Tapedeck

## Purpose
A focus-oriented audio player for the macOS menu bar, for Haos's own use first. Plan and phases live in the Claude Doc "Lo-fi плеер в меню-баре Mac: расширенная идея" (https://claude.ai/artifact/JkH43GY5pYyj3UQwjsrF3c). Haos chose Rust instead of the Swift stack that doc recommends.

## What it does (phase 1: radio in the menu bar)
- Tray icon (cassette) opens a popover: now playing, volume, mood tabs, name search, station list.
- Stations from Radio Browser by mood tag or name; favorites, volume, last station persisted.
- ICY track titles shown in the popover, tray tooltip, and optionally as the tray title.
- Media keys and Now Playing in Control Center via souvlaki.

## Status
Prototype. Phase 1 works: live playback was verified from the CLI example, the release bundle builds and launches. The real popover on screen (positioning, hide on blur, media keys) has not been checked by an agent. Next phases: focus timer and ambient mixer, local folders, podcasts and audiobooks.

## Stack
- Rust (edition 2024, toolchain 1.97 from Homebrew), Tauri 2.13 (`tray-icon`, `image-png`), tauri-plugin-positioner 2.4
- Audio: rodio 0.23 (uses symphonia 0.5 internally, `symphonia-aac` feature on), rtrb 0.3 ring buffer
- HTTP: ureq 3 (blocking); serde/serde_json; souvlaki 0.9 for media controls
- UI: plain HTML/CSS/JS in `ui/`, no npm deps and no bundler; `withGlobalTauri` gives `window.__TAURI__`
- Tauri CLI only through `npx @tauri-apps/cli@2` (not installed via cargo)

## Structure
- `src-tauri/src/lib.rs`: Tauri builder, tray and menu, commands, wiring player events to UI, tray and media
- `src-tauri/src/main.rs`: entry, calls `tapedeck_lib::run()`
- `src-tauri/src/player.rs`: `PlayerHandle` (audio thread + per-station stream thread), `RingSource`, `NoSeek`
- `src-tauri/src/radio.rs`: `Station`, `MOODS`, Radio Browser search with server fallback, stream filters, `count_click`
- `src-tauri/src/icy.rs`: `IcyReader` strips ICY metadata blocks and reports `StreamTitle`
- `src-tauri/src/store.rs`: `Settings` saved to `<app_data_dir>/settings.json` (atomic write)
- `src-tauri/src/media.rs`: souvlaki wrapper, main thread only
- `src-tauri/examples/smoke.rs`: live check without UI (network and sound)
- `src-tauri/tauri.conf.json`, `capabilities/default.json`, `icons/`
- `ui/index.html`, `ui/app.js`, `ui/style.css`, `ui/cassette.svg`
- `scripts/make_icons.py`: draws `icons/tray.png` and `icons/source.png` (stdlib only)

## Architecture
- UI calls Tauri commands: `moods`, `stations`, `search`, `play`, `stop`, `toggle`, `set_volume`, `player_state`, `settings`, `toggle_favorite`, `set_show_title`, `quit`.
- `PlayerHandle` sends `Cmd`s to the audio thread, which owns the `MixerDeviceSink` and creates one rodio `Player` per session.
- Each Play spawns a stream thread: HTTP with `Icy-MetaData: 1`, then `IcyReader`, `NoSeek`, rodio `Decoder`, samples pushed into the rtrb ring. `RingSource` in the player pops samples, or silence on underrun.
- State changes go through the `on_change` callback: emit `player-state` to the UI, update the tray, update souvlaki via `run_on_main_thread`.
- Network commands are `async` + `spawn_blocking`; mood results are cached in memory for the session.

## Commands
Run from `src-tauri/`:
- Run (dev): `cargo run`; `TAPEDECK_SHOW=1 cargo run` opens the popover at launch (debug builds only)
- Bundle: `npx @tauri-apps/cli@2 build`, output in `target/release/bundle/macos/Tapedeck.app` (unsigned)
- Checks: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (17 tests, no network)
- Live: `cargo run --example smoke -- lofi 10`, `cargo run --example smoke -- "name:Nightwave Plaza" 10`
- Icons: `python3 scripts/make_icons.py`, then `npx @tauri-apps/cli@2 icon icons/source.png` and delete the non-macOS outputs

## Conventions
- UI strings in Russian; code, comments and README in English.
- Unit tests sit in each module (`#[cfg(test)]`) and stay offline; network checks go in `examples/smoke.rs`.
- UI builds DOM with `textContent` (station names are untrusted), never `innerHTML` with data.
- Errors to the UI are `Result<_, String>` with Russian messages.

## Decisions
- Tauri v2 over egui or a plain tray menu: the mood grid, covers and later skins are easier in HTML/CSS (Haos's choice).
- Decode on our own thread into a ring buffer, not inside the audio callback: slow network gives silence, not a stalled device.
- Live radio has no pause: stop drops the connection, play reconnects (no stale audio after a long pause). Up to 3 reconnects, reset after audio has played.
- Stream filters: no HLS, `lastcheckok == 1`, codecs MP3/AAC/OGG/FLAC, bitrate >= 64 or unknown, nothing with "opus" in name or URL (Radio Browser labels Opus as OGG; symphonia has no Opus decoder). The "lofi" tag also catches low-bitrate talk radio.
- Station URLs are never hardcoded; everything comes from Radio Browser (SomaFM terms for third-party apps are unclear).
- Spotify will only ever be a remote for the official app (Spotify policy); Apple Music needs MusicKit, which only Swift has, so that phase needs a Swift bridge.
- Bundle id `com.amikolabs.tapedeck`.

## Gotchas
- `bundle.macOS.minimumSystemVersion` must stay `null`. Any value makes the Tauri CLI set `MACOSX_DEPLOYMENT_TARGET`, and with ld-27200 that produces corrupt proc-macro dylibs ("mis-aligned LINKEDIT string pool", `can't find crate for phf_macros/tauri_macros`). After such a failure, `rm -rf src-tauri/target/release`.
- Window hides on `Focused(false)`; positioning uses `Position::TrayCenter`, which needs a tray event first.
- `Media` is managed after `PlayerHandle::spawn`, so the callback uses `try_state::<Media>()`.
- The agent's terminal has no Screen Recording or Accessibility permission: `screencapture` and clicking the tray via osascript fail or hang. To check the UI, render `ui/` in headless Helium with a mocked `window.__TAURI__`.
- `block v0.1.6` (through souvlaki) prints a future-incompat warning; harmless for now.
