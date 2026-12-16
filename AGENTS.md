# AGENTS.md: Tapedeck

## Purpose
A focus-oriented audio player for the macOS menu bar, for Haos's own use first. Plan and phases live in the Claude Doc "Lo-fi плеер в меню-баре Mac: расширенная идея" (https://claude.ai/artifact/JkH43GY5pYyj3UQwjsrF3c). Haos chose Rust instead of the Swift stack that doc recommends.

## What it does (phases 1–2)
- Tray icon (cassette) opens a popover: now playing, volume, then three views: Радио (mood tabs, search, list), Фокус (pomodoro, sleep timer), Шумы (ambient mixer).
- Stations from Radio Browser by mood tag or name; favorites, volume, last station persisted.
- ICY track titles shown in the popover, tray tooltip, and optionally as the tray title.
- Media keys and Now Playing in Control Center via souvlaki.
- Pomodoro with auto-advancing phases, chime on each phase, radio ducked to 15% on breaks, timer in the tray title (`● 24:13`, `○` break, `‖` paused).
- Sleep timer: linear 30 s fade of radio and ambient, then radio stops and the ambient switch turns off.
- Ambient mixer: rain, waves, wind, fire, pink, brown; procedural, per-sound slider plus master switch.

## Status
Prototype, v0.2.0. Phase 1 (radio) and phase 2 (focus and ambient) are done. Live playback was verified from the CLI examples; the views were checked only as headless renders with a mocked API. The real popover on screen (positioning, hide on blur, media keys) and how the procedural sounds actually sound have not been checked by an agent. Next phase: local folders and "Мой lo-fi" shelf, then podcasts and audiobooks.

## Stack
- Rust (edition 2024, toolchain 1.97 from Homebrew), Tauri 2.13 (`tray-icon`, `image-png`), tauri-plugin-positioner 2.4
- Audio: rodio 0.23 (uses symphonia 0.5 internally, `symphonia-aac` feature on), rtrb 0.3 ring buffer
- HTTP: ureq 3 (blocking); serde/serde_json; souvlaki 0.9 for media controls
- UI: plain HTML/CSS/JS in `ui/`, no npm deps and no bundler; `withGlobalTauri` gives `window.__TAURI__`
- Tauri CLI only through `npx @tauri-apps/cli@2` (not installed via cargo); `Makefile` wraps it

## Structure
- `src-tauri/src/lib.rs`: Tauri builder, tray and menu, commands, wiring player events to UI, tray and media
- `src-tauri/src/main.rs`: entry, calls `tapedeck_lib::run()`
- `src-tauri/src/player.rs`: `PlayerHandle` (audio thread + per-station stream thread), `RingSource` (with smoothed radio gain), `NoSeek`
- `src-tauri/src/ambient.rs`: `SOUNDS`, `AmbientControls` (shared gains), `AmbientMix` source, voices (`Rain`, `Waves`, `Wind`, `Fire`, pink, brown), `Chime`
- `src-tauri/src/dsp.rs`: `Rng` (xorshift), `Gain` (atomic f32), `Smoother`, `OnePole`, `Svf`, `Pink`, `Brown`, `Wander`
- `src-tauri/src/focus.rs`: `Pomodoro`, `SleepTimer`, `FocusState` snapshot, `clock()`; constants `BREAK_RADIO_GAIN`, `SLEEP_FADE`
- `src-tauri/src/radio.rs`: `Station`, `MOODS`, Radio Browser search with server fallback, stream filters, `count_click`
- `src-tauri/src/icy.rs`: `IcyReader` strips ICY metadata blocks and reports `StreamTitle`
- `src-tauri/src/store.rs`: `Settings` saved to `<app_data_dir>/settings.json` (atomic write)
- `src-tauri/src/media.rs`: souvlaki wrapper, main thread only
- `src-tauri/examples/smoke.rs`: live check without UI (network and sound)
- `src-tauri/examples/ambient.rs`: play sounds or the chime; `stats` prints loudness per sound and CPU cost
- `src-tauri/tauri.conf.json` (no windows declared; ad-hoc signing), `src-tauri/Info.plist` (merged by Tauri: `LSUIElement`), `capabilities/default.json`, `icons/`
- `Makefile`: `app`, `install` (`INSTALL_DIR`, default /Applications), `open`, `dev`, `check`, `clean`
- `ui/index.html`, `ui/app.js`, `ui/style.css`, `ui/cassette.svg`
- `scripts/make_icons.py`: draws `icons/tray.png` and `icons/source.png` (stdlib only)

## Architecture
- UI calls Tauri commands: `moods`, `stations`, `search`, `play`, `stop`, `toggle`, `set_volume`, `player_state`, `settings`, `toggle_favorite`, `set_show_title`, `focus_state`, `focus_toggle`, `focus_skip`, `focus_reset`, `set_pomodoro`, `set_sleep`, `ambient_sounds`, `set_ambient_level`, `set_ambient_on`, `quit`. Events to UI: `player-state`, `focus-state`, `ambient-on`.
- `PlayerHandle` sends `Cmd`s to the audio thread, which owns the `MixerDeviceSink` and creates one rodio `Player` per session.
- Each Play spawns a stream thread: HTTP with `Icy-MetaData: 1`, then `IcyReader`, `NoSeek`, rodio `Decoder`, samples pushed into the rtrb ring. `RingSource` in the player pops samples, or silence on underrun.
- State changes go through the `on_change` callback: emit `player-state` to the UI, update the tray, update souvlaki via `run_on_main_thread`.
- Network commands are `async` + `spawn_blocking`; mood results are cached in memory for the session.
- The audio thread adds one always-running `AmbientMix` to the mixer at start and plays `Chime`s on `Cmd::Chime`. Ambient levels and master, and the radio gain, are `Gain` atomics read in the audio callback and smoothed per sample, so no commands are needed for them.
- A `focus` thread calls `AppState::tick` every 250 ms: advances pomodoro (chime), fires the sleep timer, recomputes gains via `apply_gains` (radio = duck × sleep fade, ambient master = on × sleep fade), emits `focus-state` and updates the tray when the snapshot changes.
- `AppState.timers` (pomodoro + sleep) is runtime only; pomodoro durations, ambient levels and the switch persist in `Settings`.

## Commands
From the repo root: `make app` (bundle, ad-hoc signed), `make install` / `make open`, `make dev`, `make check`.
From `src-tauri/`:
- Run (dev): `cargo run`; `TAPEDECK_SHOW=1 cargo run` opens the popover at launch (debug builds only)
- Bundle: `npx @tauri-apps/cli@2 build`, output in `target/release/bundle/macos/Tapedeck.app`
- Checks: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (44 tests; no internet or audio device, one test uses a local TCP server)
- Live: `cargo run --example smoke -- lofi 10`, `cargo run --example smoke -- "name:Nightwave Plaza" 10`
- Ambient: `cargo run --release --example ambient -- rain,fire 10`, `-- chime`, `-- stats` (all six sounds ≈ 1% of one core)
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
- The popover web view exists only while open: created on tray click (`open_popover`), destroyed on blur (`close_popover`). Measured footprint: ~83 MB before (web view always alive) vs ~20 MB closed now; WebContent exits at once, WebKit.GPU within about a minute, WebKit.Networking (~8 MB) stays after the first open. Cost: each open reloads the page (state comes back from commands; tab and mood from `localStorage`).
- Release profile: `lto = true`, `codegen-units = 1`, `strip = true` (binary 16.4 → 9.7 MB). No `panic = "abort"`: a panic in a stream thread must not kill the app.
- Ambient sounds are synthesized, not samples: no licences, no assets, tiny cost. Each sound is trimmed to about −19.5 dBFS RMS at full level (check with `ambient -- stats` after changing a voice). A café sound was skipped: noise synthesis can't fake it convincingly.
- Ambient slider maps to gain as level² (even-feeling slider). Sounds at zero are skipped in the mix.
- During a break the radio keeps streaming at 15% instead of stopping (no reconnect when focus resumes).
- Pomodoro phases auto-advance; skipping a focus counts it as done; a long break resets the round counter.

## Gotchas
- `bundle.macOS.minimumSystemVersion` must stay `null`. Any value makes the Tauri CLI set `MACOSX_DEPLOYMENT_TARGET`, and with ld-27200 that produces corrupt proc-macro dylibs ("mis-aligned LINKEDIT string pool", `can't find crate for phf_macros/tauri_macros`). After such a failure, `rm -rf src-tauri/target/release`.
- Closing the popover closes the last window, which makes Tauri request exit: `run` prevents `ExitRequested` with `code: None`; `app.exit(0)` (code `Some`) still quits.
- A tray click right after a blur-close is the click that caused the blur: `REOPEN_GUARD` (300 ms) stops it from reopening the popover. Positioning uses `Position::TrayCenter`, which needs a tray event first.
- `Media` is managed after `PlayerHandle::spawn`, so the callback uses `try_state::<Media>()`.
- The agent's terminal has no Screen Recording or Accessibility permission: `screencapture` and clicking the tray via osascript fail or hang. To check the UI, render `ui/` in headless Helium with a mocked `window.__TAURI__`.
- `block v0.1.6` (through souvlaki) prints a future-incompat warning; harmless for now.
- Sync Tauri commands run on the main thread. Commands fired on every slider step (`set_volume`, `set_ambient_level`) are `async` (returning `Result`) so their settings writes stay off it.
- Streams use `timeout_per_read` (10 s), not a total timeout: a live stream never ends, but a server that goes silent must fail and reconnect instead of blocking the stream thread forever.
- Rust `Instant` on macOS does not advance while the Mac sleeps, so pomodoro and sleep timers pause with the lid closed.
- Lock order: never hold `timers` while taking `settings` or calling `update_tray` (it takes both); `AppState` methods lock one at a time.
