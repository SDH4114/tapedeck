# AGENTS.md: Tapedeck

## Purpose
A focus-oriented retro radio player for macOS, for Haos's own use first. It started as a menu-bar app; since v0.3 it is a window app, and since v1.0 a window app plus a permanent menu bar icon (Haos asked for an app like the player in Omarchy: simple UI, a good equalizer; retro look, cassette, orange background). Plan and phases live in the Claude Doc "Lo-fi плеер в меню-баре Mac: расширенная идея" (https://claude.ai/artifact/JkH43GY5pYyj3UQwjsrF3c). Haos chose Rust instead of the Swift stack that doc recommends.

## What it does (phases 1–2 + retro window)
- Menu bar icon always present while running: left click opens the window, menu has show / play-stop / quit (labels in the UI language), title shows the pomodoro (`● 24:13`, `○` break, `‖` paused), tooltip shows the track.
- Window open → Dock icon (`ActivationPolicy::Regular`); Cmd+W destroys the window and switches to `Accessory` (no Dock), playback continues; Cmd+Q quits. Size and position persist (`Settings.window`).
- One resizable window (default 440×780, min 400×700, max 620×1400, overlay title bar): cassette (reels spin while playing, station on the label), amber LCD (scrolling ICY title, station, 24-band spectrum), transport keys (prev / play-stop / next / favorite, volume), then four tabs: stations (moods, search, list), equalizer, focus (pomodoro, sleep timer), sounds (ambient mixer).
- Stations from Radio Browser by mood tag or name; favorites, volume, EQ, last station persisted. Prev/next step through the list on screen (also ← →).
- 10-band peaking EQ on the radio only (not ambient, not chime), preamp, presets, soft limiter.
- Media keys and Now Playing in Control Center via souvlaki.
- Pomodoro with auto-advancing phases, chime on each phase, radio ducked to 15% on breaks, time on the LCD, the tab and the Dock badge (`24:13`, `‖ 24:13` paused).
- UI in 10 languages (en, zh, hi, es, ar with RTL, fr, bn, pt, ru, id); system language by default, picker in the title bar.
- Sleep timer: linear 30 s fade of radio and ambient, then radio stops and the ambient switch turns off.
- Ambient mixer: rain, waves, wind, fire, pink, brown; procedural, per-sound slider plus master switch.

## Status
Active, v1.0.0. Phase 1 (radio), phase 2 (focus and ambient) and the retro window redesign are done. Verified by an agent: live playback, live spectrum and EQ switch (`smoke` example); window close → Accessory policy with the process alive, geometry saved and restored on relaunch (debug build with a temporary close hook, CGWindowList + NSRunningApplication probe); AppleEvent quit ends the bundled app; views as headless renders with a mocked API in several languages. Not checked by an agent: the menu bar icon on screen and its clicks, the real Cmd+W key, the window by eye, Dock badge, media keys, how the EQ and the procedural sounds sound. Translations other than ru/en were written by an agent and not reviewed by native speakers. Next phase: local folders and "Мой lo-fi" shelf, then podcasts and audiobooks.

## Stack
- Rust (edition 2024, toolchain 1.97 from Homebrew), Tauri 2.13 (`tray-icon`, `image-png`; the Tauri CLI rewrites this `features` list on build); objc2 0.6 / objc2-app-kit 0.3 / objc2-foundation 0.3 (macOS only, Dock badge)
- Audio: rodio 0.23 (uses symphonia 0.5 internally, `symphonia-aac` feature on), rtrb 0.3 ring buffer
- HTTP: ureq 3 (blocking); serde/serde_json; souvlaki 0.9 for media controls
- UI: plain HTML/CSS/JS in `ui/`, no npm deps and no bundler; `withGlobalTauri` gives `window.__TAURI__`
- Tauri CLI only through `npx @tauri-apps/cli@2` (not installed via cargo); `Makefile` wraps it

## Structure
- `src-tauri/src/lib.rs`: Tauri builder, commands, window events (geometry), `focus` and `spectrum` threads, Dock badge, wiring player events to UI, tray and media
- `src-tauri/src/window.rs`: `open` (create or show, Regular policy, saved geometry if `is_reachable`), `closed` (Accessory), `WindowGeometry`, size limits
- `src-tauri/src/tray.rs`: tray setup, `TrayMenu::set_language`, `tooltip`, `title`, `update`
- `src-tauri/src/main.rs`: entry, calls `tapedeck_lib::run()`
- `src-tauri/src/player.rs`: `PlayerHandle` (audio thread + per-station stream thread, owns `EqControls` and two `Tap`s), `RingSource` (EQ, smoothed radio gain, tap), `NoSeek`
- `src-tauri/src/eq.rs`: `BANDS_HZ`, `EqSettings` (persisted), `PRESETS`, `EqControls` (mutex + version), `Equalizer` (per-channel biquads, refreshes with `try_lock`)
- `src-tauri/src/analyzer.rs`: `Tap`/`TapWriter` (mono ring of the last 2048 samples, `try_lock`, never blocks audio), `Analyzer::frame()` → 24 bands 0..1 (Hann + FFT, −60 dB floor, falling bars)
- `src-tauri/src/ambient.rs`: `SOUNDS`, `AmbientControls` (shared gains), `AmbientMix` source, voices (`Rain`, `Waves`, `Wind`, `Fire`, pink, brown), `Chime`
- `src-tauri/src/dsp.rs`: `Rng` (xorshift), `Gain` (atomic f32), `Smoother`, `OnePole`, `Svf`, `Pink`, `Brown`, `Wander`, `Biquad` (RBJ peaking), `fft` (radix-2), `soft_clip`, `soft_limit`
- `src-tauri/src/focus.rs`: `Pomodoro`, `SleepTimer`, `FocusState` snapshot, `clock()`; constants `BREAK_RADIO_GAIN`, `SLEEP_FADE`
- `src-tauri/src/radio.rs`: `Station`, `MOODS`, Radio Browser search with server fallback, stream filters, `count_click`
- `src-tauri/src/icy.rs`: `IcyReader` strips ICY metadata blocks and reports `StreamTitle`
- `src-tauri/src/store.rs`: `Settings` saved to `<app_data_dir>/settings.json` (atomic write)
- `src-tauri/src/media.rs`: souvlaki wrapper, main thread only
- `src-tauri/examples/smoke.rs`: live check without UI (network and sound), prints the spectrum each second, switches EQ to bass halfway
- `src-tauri/examples/ambient.rs`: play sounds or the chime; `stats` prints loudness per sound and CPU cost
- `src-tauri/tauri.conf.json` (no windows declared, the window is built in code in `window.rs`; ad-hoc signing), `capabilities/default.json` (`core:default`, `core:window:allow-start-dragging` for `data-tauri-drag-region`), `icons/`
- `Makefile`: `app`, `install` (`INSTALL_DIR`, default /Applications), `open`, `dev`, `check`, `clean`
- `ui/index.html`, `ui/app.js`, `ui/style.css`, `ui/cassette.svg` (list placeholder), `ui/i18n.js` (`LANGS`, `STRINGS`, `t()`, `applyStaticStrings()`)
- `scripts/make_icons.py`: draws `icons/tray.png` (44×44 template) and `icons/source.png`, cream cassette on orange (stdlib only, ~7 s)

## Architecture
- UI calls Tauri commands: `moods`, `stations`, `search`, `play`, `stop`, `toggle`, `set_volume`, `player_state`, `settings`, `toggle_favorite`, `focus_state`, `focus_toggle`, `focus_skip`, `focus_reset`, `set_pomodoro`, `set_sleep`, `ambient_sounds`, `set_ambient_level`, `set_ambient_on`, `eq_info`, `set_eq`, `set_language`, `quit`. Events to UI: `player-state`, `focus-state`, `ambient-on`, `spectrum` (24 bytes 0..255).
- `PlayerHandle` sends `Cmd`s to the audio thread, which owns the `MixerDeviceSink` and creates one rodio `Player` per session.
- Each Play spawns a stream thread: HTTP with `Icy-MetaData: 1`, then `IcyReader`, `NoSeek`, rodio `Decoder`, samples pushed into the rtrb ring. `RingSource` in the player pops samples, or silence on underrun.
- State changes go through the `on_change` callback: emit `player-state` to the UI, update souvlaki via `run_on_main_thread`.
- Network commands are `async` + `spawn_blocking`; mood results are cached in memory for the session.
- The audio thread adds one always-running `AmbientMix` to the mixer at start and plays `Chime`s on `Cmd::Chime`. Ambient levels and master, and the radio gain, are `Gain` atomics read in the audio callback and smoothed per sample, so no commands are needed for them.
- A `focus` thread calls `AppState::tick` every 250 ms: advances pomodoro (chime), fires the sleep timer, recomputes gains via `apply_gains` (radio = duck × sleep fade, ambient master = on × sleep fade), emits `focus-state`, updates the tray and sets the Dock badge when the snapshot changes.
- A `spectrum` thread runs `Analyzer::frame()` about 30 times a second while the window exists and emits `spectrum` (skips repeated all-zero frames); with no window it does no FFT.
- The window is created at startup, on tray click/menu and on `RunEvent::Reopen` (Dock click), and destroyed when closed; audio keeps playing. `Moved`/`Resized` update `Settings.window` in memory only; `CloseRequested` and `RunEvent::Exit` write it to disk.
- `AppState.timers` (pomodoro + sleep) is runtime only; pomodoro durations, ambient levels and the switch, and `eq` persist in `Settings`.

## Commands
From the repo root: `make app` (bundle, ad-hoc signed), `make install` / `make open`, `make dev`, `make check`.
From `src-tauri/`:
- Run (dev): `cargo run`
- Bundle: `npx @tauri-apps/cli@2 build`, output in `target/release/bundle/macos/Tapedeck.app`
- Checks: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (64 tests; no internet or audio device, one test uses a local TCP server)
- Live: `cargo run --example smoke -- lofi 10`, `cargo run --example smoke -- "name:Nightwave Plaza" 10`
- Ambient: `cargo run --release --example ambient -- rain,fire 10`, `-- chime`, `-- stats` (all six sounds ≈ 1% of one core)
- Icons: `python3 scripts/make_icons.py`, then `npx @tauri-apps/cli@2 icon icons/source.png` and delete the non-macOS outputs

## Conventions
- UI strings live only in `ui/i18n.js` (all 10 languages share keys; English is the fallback). Moods, sounds and presets are translated by backend id (`mood_<id>`, `sound_<id>`, `preset_<id>`), backend labels are the fallback. Code, comments and README in English.
- Static text uses `data-i18n`, `data-i18n-title`, `data-i18n-placeholder`. Changing the language reloads the page.
- Use logical CSS (`margin-inline-*`) for anything in the panel; `.deck` and `.titlebar` are forced LTR.
- Unit tests sit in each module (`#[cfg(test)]`) and stay offline; network checks go in `examples/smoke.rs`.
- UI builds DOM with `textContent` (station names are untrusted), never `innerHTML` with data.
- Errors to the UI are `Result<_, String>` with Russian messages (not translated); the LCD shows a translated "Error" with the raw message under it.

## Decisions
- Tauri v2 over egui or a plain tray menu: the mood grid, covers and later skins are easier in HTML/CSS (Haos's choice).
- Decode on our own thread into a ring buffer, not inside the audio callback: slow network gives silence, not a stalled device.
- Live radio has no pause: stop drops the connection, play reconnects (no stale audio after a long pause). Up to 3 reconnects, reset after audio has played.
- Stream filters: no HLS, `lastcheckok == 1`, codecs MP3/AAC/OGG/FLAC, bitrate >= 64 or unknown, nothing with "opus" in name or URL (Radio Browser labels Opus as OGG; symphonia has no Opus decoder). The "lofi" tag also catches low-bitrate talk radio.
- Station URLs are never hardcoded; everything comes from Radio Browser (SomaFM terms for third-party apps are unclear).
- Spotify will only ever be a remote for the official app (Spotify policy); Apple Music needs MusicKit, which only Swift has, so that phase needs a Swift bridge.
- Bundle id `com.amikolabs.tapedeck`.
- Dock while the window is open, menu bar always (v1.0, Haos's request). Closing the window destroys the web view (memory: WebContent exits, ~20 MB left in the menu-bar era) and keeps playback; Dock click reopens. Each open reloads the page (state from commands; tab, mood and language from `localStorage`). With the window open the app measured ~32 MB footprint for the main process.
- EQ only on the radio: the ambient mix is already shaped and the chime should stay clean. Presets only set bands; preamp and on/off are separate.
- Spectrum taps both radio and ambient (post-EQ, pre-volume) and takes the louder value per band. Own FFT instead of rustfft: 40 lines, no dependency.
- Dock badge through objc2-app-kit (`NSDockTile.setBadgeLabel`), not Tauri's `set_badge_label`, which needs a window and the window may be closed.
- Fonts are macOS system fonts (Futura, Marker Felt, Menlo); nothing is downloaded.
- Release profile: `lto = true`, `codegen-units = 1`, `strip = true` (binary 16.4 → 9.7 MB). No `panic = "abort"`: a panic in a stream thread must not kill the app.
- Ambient sounds are synthesized, not samples: no licences, no assets, tiny cost. Each sound is trimmed to about −19.5 dBFS RMS at full level (check with `ambient -- stats` after changing a voice). A café sound was skipped: noise synthesis can't fake it convincingly.
- Ambient slider maps to gain as level² (even-feeling slider). Sounds at zero are skipped in the mix.
- During a break the radio keeps streaming at 15% instead of stopping (no reconnect when focus resumes).
- Pomodoro phases auto-advance; skipping a focus counts it as done; a long break resets the round counter.

## Gotchas
- `bundle.macOS.minimumSystemVersion` must stay `null`. Any value makes the Tauri CLI set `MACOSX_DEPLOYMENT_TARGET`, and with ld-27200 that produces corrupt proc-macro dylibs ("mis-aligned LINKEDIT string pool", `can't find crate for phf_macros/tauri_macros`). After such a failure, `rm -rf src-tauri/target/release`.
- Closing the window closes the last window, which makes Tauri request exit: `run` prevents `ExitRequested` with `code: None`; `app.exit(0)` and Cmd+Q still quit.
- A saved window spot is used only if at least 80 px of its top is on a connected screen; otherwise the window is centered.
- To test close/reopen without Accessibility: a debug-only temporary hook that calls `win.close()`, then a small Swift probe (CGWindowList + `NSRunningApplication.activationPolicy`). Back up `~/Library/Application Support/com.amikolabs.tapedeck/settings.json` first: debug builds use the same file.
- SVG elements have no `.hidden` property: use `toggleAttribute("hidden", …)` (the play/stop icons).
- `Media` is managed after `PlayerHandle::spawn`, so the callback uses `try_state::<Media>()`.
- The agent's terminal has no Screen Recording or Accessibility permission: `screencapture` and osascript UI scripting fail or hang. To check the UI, render `ui/` in headless Helium with a mocked `window.__TAURI__` (set `localStorage.lang` first to test a language); to check the real window exists, list windows with `CGWindowListCopyWindowInfo` from a small Swift script.
- `block v0.1.6` (through souvlaki) prints a future-incompat warning; harmless for now.
- Sync Tauri commands run on the main thread. Commands fired on every slider step (`set_volume`, `set_ambient_level`) are `async` (returning `Result`) so their settings writes stay off it.
- Streams use `timeout_per_read` (10 s), not a total timeout: a live stream never ends, but a server that goes silent must fail and reconnect instead of blocking the stream thread forever.
- Rust `Instant` on macOS does not advance while the Mac sleeps, so pomodoro and sleep timers pause with the lid closed.
- Lock order: never hold `timers` while taking `settings`; `AppState` methods lock one at a time.
