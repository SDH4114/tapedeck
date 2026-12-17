# AGENTS.md: Tapedeck

## Purpose
A focus-oriented retro player for macOS (radio, podcasts, audiobooks, own music), for Haos's own use first. It started as a menu-bar app; since v0.3 it is a window app, and since v1.0 a window app plus a permanent menu bar icon (Haos asked for an app like the player in Omarchy: simple UI, a good equalizer; retro look, cassette, orange background). Plan and phases live in the Claude Doc "Lo-fi плеер в меню-баре Mac: расширенная идея" (https://claude.ai/artifact/JkH43GY5pYyj3UQwjsrF3c). Haos chose Rust instead of the Swift stack that doc recommends.

## What it does (phases 1–4 of the plan, retro window)
- Menu bar icon always present while running: left click opens the window, menu has show / play-stop / quit (labels in the UI language), title shows the pomodoro (`● 24:13`, `○` break, `‖` paused), tooltip shows the track.
- Window open → Dock icon (`ActivationPolicy::Regular`); Cmd+W destroys the window and switches to `Accessory` (no Dock), playback continues; Cmd+Q quits. Position persists (`Settings.window`).
- One fixed-size window (440×820, not resizable, no zoom: Haos wanted the cassette always whole; overlay title bar): cassette (reels spin while playing, station or show on the label), amber LCD (scrolling ICY or episode title, station or show, 24-band spectrum, seek bar for episodes), transport keys (prev / play-stop-pause / next / favorite or subscribe, volume), then five tabs: stations (moods, search, list), library, EQ, focus (pomodoro, sleep timer), sounds (ambient mixer).
- Stations from Radio Browser by mood tag or name, plus the user's own stations ("Mine": a stream link or .m3u/.pls, checked by `radio::probe_stream` before saving, ids `custom:<hash>`, kept in `Settings.custom_stations`); favorites, volume, EQ, last station persisted. Prev/next step through the list on screen (also ← → and the media keys, which use the last list the UI sent via `set_station_list`, else favorites).
- Library tab, four segments: podcasts (iTunes Search + RSS, OPML import/export), books (LibriVox via archive.org, plus local books: one file or a folder of chapter files), music (folders + the "Tapedeck folder" shelf `~/Music/Tapedeck`, shuffle, repeat), downloads (YouTube via the app's own yt-dlp into `~/Music/Tapedeck/Podcasts`, which the music scan skips; optional in-app re-encode to mono Ogg Vorbis). Subscriptions, the spot in every episode and bookmarks persist in `library.json`; episodes resume where they stopped, finished books go on to the next chapter, music goes on through the queue. With a podcast/book loaded prev/next skip back/forward (15/30 s by default); with music they change track (prev restarts the track after 3 s).
- Chapter marks inside files (MP4/M4B `chpl` or QuickTime chapter track, MP3 ID3 `CHAP`) are read when an episode starts and shown with bookmarks in a collapsible "chapters and bookmarks" block of the library tab; the LCD shows the chapter. The 4th transport key is favorite (radio), bookmark (podcast/book) or shuffle (music).
- Playback speed 0.75–3× for every file (podcasts, books, downloads, music; not live radio) (a key on the deck next to the volume, always there: click faster, right-click slower; lit only while a podcast/book plays; also in settings), own WSOLA time stretch; "shorten long pauses" trims silence below −50 dBFS to 0.35 s. 
- Sleep timer has a "chapter" choice: pause at the next chapter mark (and seek to it), or at the end of the file without going on to the next chapter.
- Settings view (gear in the title bar): language, button sounds and their volume, skip lengths, next-chapter autoplay, speed, pause trimming, Tapedeck folder, compact downloads, yt-dlp status with install/update, reset (keeps favorites, own stations, music folders, library, window), about.
- Button sounds synthesized in the UI with Web Audio (`ui/sfx.js`), one delegated `pointerdown` listener picks the sound by control type.
- 10-band peaking EQ on the radio only (not ambient, not chime), preamp, presets, soft limiter.
- Media keys and Now Playing in Control Center via souvlaki.
- Pomodoro with auto-advancing phases, chime on each phase, radio ducked to 15% on breaks, time on the LCD, the tab and the Dock badge (`24:13`, `‖ 24:13` paused).
- UI in 10 languages (en, zh, hi, es, ar with RTL, fr, bn, pt, ru, id); system language by default, picker in Settings.
- Sleep timer: linear 30 s fade of radio and ambient, then radio stops and the ambient switch turns off.
- Ambient mixer: rain, waves, wind, fire, white, pink, brown; procedural, per-sound slider plus master switch.

## Status
Active, v1.1.0 (includes Blues stations and white noise, and replaces percussive rain with a continuous filtered wash; 111 offline tests pass, sound and real-window UI not auditioned for this change). This whole batch stays at 1.1.0 as Haos confirmed; it is the next release after 1.0.0; work in between was briefly numbered 1.2/1.3, Haos asked to call the whole batch 1.1.0. Phases 1–4 of the plan are done: radio, focus and ambient, local folders and the Tapedeck folder (phase 3), podcasts and audiobooks with OPML, speed, chapters, bookmarks and resume (phase 4). Also in 1.1: own stations, settings reset, built-in yt-dlp and in-app Vorbis compact (no ffmpeg), YouTube downloads filed as podcast/music/book, app updates from GitHub releases with a "what's new" plate, the song in the menu bar title (setting). Not done from the feature list: Audiobookshelf, Telegram sharing beyond "Show in Finder". Checked by an agent: tests (111); chapters from ffmpeg-made M4B/MP4/MP3; tag scan; local books; speed changes mid-play heard within ~1 s (`local switch`, MP3 and M4A); silence trimming; yt-dlp install + download + compact with a bare PATH; probe on real .pls/.m3u/stream/page links; the update install over a scratch bundle from the real v1.0.0 release (`update` example: checksum, ditto, bundle id, signature valid); episode playback, YouTube download; headless renders with a mocked API (en/ru/hi/ar/bn/fr); window close → Accessory, geometry restore, AppleEvent quit; the bundle starts. Not checked by an agent: anything clicked in the real window (dialogs, plate, move menu, zoom button), the relaunch after an update, a custom station playing in the app, the menu bar icon and its title on screen, Cmd+W, Dock badge, media keys, how sounds/EQ/stretched speech sound. Translations other than ru/en were written by an agent and not reviewed by native speakers. Next phase in the plan: 5 (Apple Music via a Swift bridge, Spotify remote).

## Stack
- Rust (edition 2024, toolchain 1.97 from Homebrew), Tauri 2.13 (`tray-icon`, `image-png`; the Tauri CLI rewrites this `features` list on build); objc2 0.6 / objc2-app-kit 0.3 / objc2-foundation 0.3 (macOS only, Dock badge)
- Audio: rodio 0.23 (uses symphonia 0.5 internally; `symphonia-aac`, `-alac`, `-aiff`, `-wav` on), symphonia 0.5 directly for tags (same crate, features unified), rtrb 0.3 ring buffer
- tauri-plugin-dialog 2 (native open/save panels, used only from Rust); vorbis-enc 0.1 (pure-Rust Ogg Vorbis encoder for compact downloads)
- HTTP: ureq 3 (blocking); serde/serde_json; souvlaki 0.9 for media controls
- UI: plain HTML/CSS/JS in `ui/`, no npm deps and no bundler; `withGlobalTauri` gives `window.__TAURI__`
- Tauri CLI only through `npx @tauri-apps/cli@2` (not installed via cargo); `Makefile` wraps it

## Structure
- `src-tauri/src/lib.rs`: Tauri builder, commands, window events (geometry), `focus` and `spectrum` threads, Dock badge, wiring player events to UI, tray and media
- `src-tauri/src/window.rs`: `open` (create or show, Regular policy, saved geometry if `is_reachable`), `closed` (Accessory), `WindowGeometry`, size limits
- `src-tauri/src/tray.rs`: tray setup, `TrayMenu::set_language`, `tooltip`, `now_playing`, `title` (pomodoro clock and, with `Prefs.tray_track`, "♪ song" like the LCD, 32 chars max), `update`
- `src-tauri/src/main.rs`: entry, calls `tapedeck_lib::run()`
- `src-tauri/src/player.rs`: `PlayerHandle` (audio thread + per-station stream thread or per-episode thread, owns `EqControls` and two `Tap`s), `RingSource` (EQ, smoothed radio gain, tap), `NoSeek`; episodes: `open_media` (http(s) or path), `play_episode_once` (decoder seek, position = decoded − queued samples)
- `src-tauri/src/update.rs`: GitHub releases (`latest`, `by_tag`, `is_newer`), `install` (download `Tapedeck.zip`, SHA-256 from the asset `digest` or the notes, `ditto -x -k`, bundle id check, swap the bundle with the old one kept beside it until the copy succeeds), `relaunch` (waits for this pid, then `open`)
- `src-tauri/src/stretch.rs`: `Stretch` (WSOLA: 40 ms Hann frames, ±10 ms alignment by cross-correlation), `MIN_SPEED`/`MAX_SPEED`
- `src-tauri/src/chapters.rs`: `Chapter`, `read` (ID3v2.3/2.4 `CHAP`, MP4 `udta/chpl`, QuickTime text track via `tref/chap` + stts/stsz/stsc/stco), `around`
- `src-tauri/src/local.rs`: `Track`, `MusicIndex` (`music.json`), `walk`, `rescan` (tags only for new/changed files), `read_tags` (symphonia probe), `natural_cmp`, `track_episode`, `book_show`/`book_episodes` (local books, id `local:<hash>`), `short_hash` (FNV-1a)
- `src-tauri/src/remote.rs`: `HttpFile` (Read + Seek over Range requests, short forward hops read through, cache of final URLs after redirects)
- `src-tauri/src/shelf.rs`: `Show`, `Episode`, `ShowKind` (podcast, book, download, music), `Library` (subscriptions, `Progress` per episode id, downloads, `Bookmark`s), iTunes and archive.org search, RSS parser (quick-xml), archive.org chapters, OPML (`parse_opml`, `to_opml`, `feed_show` with id `pod:feed:<hash>`), `parse_channel`
- `src-tauri/src/youtube.rs`: `Tools::find(bin_dir)` (own copy in `<app data>/bin/yt-dlp` first, else PATH, Homebrew dirs, ~/.local/bin), `install` (official `yt-dlp_macos` + SHA2-256SUMS check), `update` (`-U`, own copy only), `download` (progress callback), `compress` (rodio decode → mono → `vorbis-enc` Ogg)
- `src-tauri/src/eq.rs`: `BANDS_HZ`, `EqSettings` (persisted), `PRESETS`, `EqControls` (mutex + version), `Equalizer` (per-channel biquads, refreshes with `try_lock`)
- `src-tauri/src/analyzer.rs`: `Tap`/`TapWriter` (mono ring of the last 2048 samples, `try_lock`, never blocks audio), `Analyzer::frame()` → 24 bands 0..1 (Hann + FFT, −60 dB floor, falling bars)
- `src-tauri/src/ambient.rs`: `SOUNDS`, `AmbientControls` (shared gains), `AmbientMix` source, voices (`Rain`, `Waves`, `Wind`, `Fire`, pink, brown), `Chime`
- `src-tauri/src/dsp.rs`: `Rng` (xorshift), `Gain` (atomic f32), `Smoother`, `OnePole`, `Svf`, `Pink`, `Brown`, `Wander`, `Biquad` (RBJ peaking), `fft` (radix-2), `soft_clip`, `soft_limit`
- `src-tauri/src/focus.rs`: `Pomodoro`, `SleepTimer`, `FocusState` snapshot, `clock()`; constants `BREAK_RADIO_GAIN`, `SLEEP_FADE`
- `src-tauri/src/radio.rs`: `Station`, `MOODS`, Radio Browser search with server fallback, stream filters, `count_click`
- `src-tauri/src/icy.rs`: `IcyReader` strips ICY metadata blocks and reports `StreamTitle`
- `src-tauri/src/store.rs`: `Settings` (with `Prefs`) saved to `<app_data_dir>/settings.json` (atomic write, pretty); `Library` in `library.json` (compact)
- `src-tauri/src/media.rs`: souvlaki wrapper, main thread only
- `src-tauri/examples/smoke.rs`: live check without UI (network and sound), prints the spectrum each second, switches EQ to bass halfway
- `src-tauri/examples/ambient.rs`: play sounds or the chime; `stats` prints loudness per sound and CPU cost
- `src-tauri/examples/episode.rs`, `download.rs`: live checks of episode playback and the YouTube download
- `src-tauri/examples/update.rs`: `check` (latest app and yt-dlp releases), `install <some.app>` (installs the latest release over a scratch bundle)
- `src-tauri/examples/probe.rs`: checks own station links (stream, .m3u, .pls)
- `src-tauri/examples/local.rs`: chapters, tags, scan, local book, playback speed of a local file
- `src-tauri/tauri.conf.json` (no windows declared, the window is built in code in `window.rs`; ad-hoc signing), `capabilities/default.json` (`core:default`, `core:window:allow-start-dragging` for `data-tauri-drag-region`), `icons/`
- `Makefile`: `app`, `install` (`INSTALL_DIR`, default /Applications), `open`, `dev`, `check`, `clean`
- `ui/index.html`, `ui/app.js`, `ui/style.css`, `ui/cassette.svg` (list placeholder), `ui/i18n.js` (`LANGS`, `STRINGS`, `t()`, `applyStaticStrings()`), `ui/sfx.js` (button sounds)
- `scripts/make_icons.py`: draws `icons/tray.png` (44×44 template) and `icons/source.png`, cream cassette on orange (stdlib only, ~7 s)

## Architecture
- UI calls Tauri commands: `moods`, `stations`, `search`, `play`, `stop`, `toggle`, `set_volume`, `player_state`, `settings`, `toggle_favorite`, `focus_state`, `focus_toggle`, `focus_skip`, `focus_reset`, `set_pomodoro`, `set_sleep`, `ambient_sounds`, `set_ambient_level`, `set_ambient_on`, `eq_info`, `set_eq`, `set_language`, `step`, `set_station_list`, `seek`, `podcast_search`, `book_search`, `show_episodes`, `library`, `toggle_subscribe`, `play_episode`, `mark_played`, `download_status`, `yt_download`, `delete_download`, `reveal_downloads`, `open_link`, `app_info`, `set_prefs`, `set_sleep_chapter`, `set_speed`, `play_at`, `music_library`, `rescan_music`, `add_music_folder`, `remove_music_folder`, `open_my_lofi`, `reveal_file`, `play_music`, `add_local_book`, `import_opml`, `export_opml`, `add_bookmark`, `remove_bookmark`, `bookmarks`, `ytdlp_install`, `ytdlp_update`, `ytdlp_version`, `add_custom_station`, `remove_custom_station`, `reset_settings`, `check_update`, `release_notes`, `install_update`, `move_download`, `quit`. `yt_download` takes a `target` (podcast, music, book). Events to UI: `player-state`, `focus-state`, `ambient-on`, `spectrum` (24 bytes 0..255), `download-progress`, `music-changed`, `update-progress`.
- Episode thread: decoder → frames → optional silence trim → `Stretch` when speed ≠ 1 (bypassed at 1) → ring. Position = file samples consumed − queued output × speed. Speed and trim are atomics in `Shared`, read per frame, so changes apply mid-playback. A `chapters` thread reads the marks once per new episode (seeks reuse them).
- Music: `play_music` sets `AppState.queue` (shuffled with the chosen track first when shuffle is on); on `ended` `advance_queue` plays the next (wraps with repeat); music never records progress. A `music` thread rescans every 15 s or at once when `music_dirty` is set, and emits `music-changed`. Music folders live in `Settings.music_folders`; "My lo-fi" is `Prefs.my_lofi_dir` (default `<download dir>/My lo-fi`), always scanned and split off by path in `music_view`.
- Chapter sleep: `AppState.sleep_chapter`; `tick` pauses at the next chapter mark and seeks to it; `track_progress` on `ended` clears it and skips autoplay. Setting a minute timer clears it and vice versa.
- `PlayerState` holds either a `station` or an `episode` (plus `position_secs`, `duration_secs`, `ended`). Episodes: pause and seek end the session and start a new one at the position (one ranged request); `Stop` on an episode means pause. An episode that ends more than 10 s before its known length counts as a failure and reconnects from the position.
- The focus thread also calls `AppState::track_progress`: saves the episode spot to `library.json` every 5 s of playback and on pause; on `ended` marks it done and, for books with autoplay on, plays the next item of `AppState.queue` (the list the episode was started from). `RunEvent::Exit` saves the exact spot.
- Media keys: `media.rs` forwards every souvlaki event to `on_media_event` in `lib.rs` (toggle, next/previous via `AppState::step`, seek, set position). Metadata is sent only when it changes (souvlaki fetches the cover on every metadata call).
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
- Checks: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (111 tests; no internet or audio device, tests for streams and `HttpFile` use local TCP servers)
- Live: `cargo run --example smoke -- lofi 10`, `cargo run --example smoke -- "name:Nightwave Plaza" 10`
- Episodes: `cargo run --example episode -- podcast "lex fridman" 600` (also `book sherlock 1200`, `file <path> 30`); updates: `cargo run --example update -- check`; YouTube: `cargo run --example download -- install <bin dir>`, then `-- <url> <dir> [compact] [bin dir]`; own stations: `cargo run --example probe -- <url>...`
- Local: `cargo run --example local -- chapters|tags|scan|book <path>`, `cargo run --release --example local -- speed <file> 1.5 [trim] [secs]`, `-- switch <file> 1,2,0.75,3 [secs]` (speed changed mid-play)
- Ambient: `cargo run --release --example ambient -- rain,fire 10`, `-- chime`, `-- stats` (prints loudness and CPU cost for all sounds)
- Icons: `python3 scripts/make_icons.py`, then `npx @tauri-apps/cli@2 icon icons/source.png` and delete the non-macOS outputs

## Conventions
- UI strings live only in `ui/i18n.js` (all 10 languages share keys; English is the fallback). Moods, sounds and presets are translated by backend id (`mood_<id>`, `sound_<id>`, `preset_<id>`), backend labels are the fallback. Code, comments and README in English.
- Static text uses `data-i18n`, `data-i18n-title`, `data-i18n-placeholder`. Changing the language reloads the page.
- Use logical CSS (`margin-inline-*`) for anything in the panel; `.deck` and `.titlebar` are forced LTR.
- Unit tests sit in each module (`#[cfg(test)]`) and stay offline (local TCP servers for HTTP); network checks go in `examples/`.
- Panel controls share one "deck key" look (`.chips button`, `.moods button`, `.controls button`, `.seg button`, `.btn`, `.mini-key`): brown rim, 3 px ledge, pressed and amber when active. Checkboxes are `input.toggle` slide switches, numbers are `.stepper` (− LCD +).
- Flex/grid children that hold text get `min-width: 0` and grids use `minmax(0, 1fr)`: otherwise a long station name widens the view past the panel (fixed in 1.1).
- UI builds DOM with `textContent` (station names are untrusted), never `innerHTML` with data.
- Errors to the UI are `Result<_, String>` with Russian messages (not translated); the LCD shows a translated "Error" with the raw message under it.
- Episode ids are `<show id>|<guid or url>` (`pod:<itunes id>`, `pod:feed:<hash>` from OPML, `book:<archive id>`, `local:<hash>|<file>`, `dl|yt:<video id>`, `music|<path>`, `mylofi|<path>`); positions and bookmarks in `library.json` are keyed by them, so do not change the format.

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
- Ambient sounds are synthesized, not samples: no licences, no assets, tiny cost. Sounds are balanced near −19.5 dBFS RMS at full level (check with `ambient -- stats` after changing a voice). A café sound was skipped: noise synthesis can't fake it convincingly. Rain was made softer again in 1.1 (Haos: the drops sounded like gunfire): a continuous wash through two low-pass filters (1.5/1.8 kHz), with no discrete drops (Haos still heard those as gunfire). Tests keep energy above 4 kHz under 5% and the loudest 20 ms under 1.3× the median RMS across three seeds. White noise uses unfiltered independent random samples; an FFT test checks its flat spectrum.
- Ambient slider maps to gain as level² (even-feeling slider). Sounds at zero are skipped in the mix.
- During a break the radio keeps streaming at 15% instead of stopping (no reconnect when focus resumes).
- Pomodoro phases auto-advance; skipping a focus counts it as done; a long break resets the round counter.
- Episodes stream with Range requests instead of being downloaded first: playback starts in about a second (after the host's redirects) and resume/seek are cheap. MP3 seeking is coarse (by bitrate): exact seeking would read the file from the start.
- LibriVox through archive.org: LibriVox's own API only matches titles from their first word; archive.org has full-text search and lists the chapter MP3s with lengths.
- YouTube: Haos asked for it explicitly (the plan doc advised against YouTube in a public app). Format 140 (AAC-LC 128k, no re-encode). Haos did not want to depend on tools the user must install (1.1): the app downloads the official standalone yt-dlp itself and checks its SHA-256; writing an own YouTube extractor was rejected (YouTube changes weekly, yt-dlp ships fixes; an own one would break within weeks). ffmpeg is gone: "compact" decodes with rodio and encodes mono Ogg Vorbis q0 with the pure-Rust `vorbis-enc` (BSD-3), about 1/3 of the M4A. Not Opus or HE-AAC: symphonia decodes neither.
- One Tapedeck folder laid out by kind (1.1, Haos's idea): `~/Music/Tapedeck/{Music,Podcasts,Books}`. The whole folder but `Podcasts` and `Books` is the music shelf; `Podcasts` holds the downloads list; every file or folder in `Books` is a book on the shelf (`AppState::sync_books`, run by the music watcher; a book whose file is gone leaves). A YouTube download goes to the folder of its target. `migrate_folders` makes the three folders at every start and once (`Settings.folders_v2`) moves the beta's `YouTube/` into `Podcasts` (fixing paths in `library.json`; books keep their id) and loose tracks in the root into `Music`. The pref keeps its old name `my_lofi_dir` so old settings files still load.
- Button sounds in Web Audio, not Rust: they must react instantly to the click and need no backend round trip; they are not part of the spectrum or the EQ.
- Settings hide the cassette while open, so the panel gets the room.
- MIT license (Haos's choice, 1.1.0).
- Own WSOLA time stretch instead of a crate (rubberband/soundtouch are C++): 150 lines, tuned for speech; at 1× it is bypassed, so music and normal speed stay bit-exact.
- Folder watching by polling (walk every 15 s, tags only for changed files) instead of the `notify` crate: no extra dependency, and a walk of a few thousand files takes milliseconds.
- Chapter marks parsed by hand from MP4 boxes and ID3 frames: symphonia 0.5 does not expose chapters.
- Native file dialogs through tauri-plugin-dialog from Rust only (no JS permissions needed); paths come back to Rust, never as file contents through the web view.
- Local books are shows with `feed` = path; a folder book lists files in natural order ("2" before "10").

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
- Lock order: never hold `timers` while taking `settings`; `AppState` methods lock one at a time (also `library`, `saved`, `queue`).
- Some podcast hosts take 5–7 s for the first request (redirect chains, e.g. blubrry); `remote.rs` caches the final URL so seeks and resumes go straight there.
- yt-dlp: `--print` implies `--quiet`; `--progress` is needed to get the `PROG` lines. Apps started from Finder don't have the shell PATH, hence `Tools::find`.
- Releases must attach `Tapedeck.zip` (the zipped .app, `ditto -c -k --keepParent`), and the tag must be `v<version>`: the in-app updater looks for exactly that asset name and reads its GitHub `digest`. A release without it gets only a "release page" button.
- Speed: the ring holds 4 s of already stretched audio. A speed change flushes it (`RingSource.flush`, frame-aligned) and the decoder seeks to the heard spot; without that the new speed was heard only after the buffer drained (Haos: "sometimes works, sometimes not"). `RingSource` also emits silence a whole frame at a time, so an underrun never swaps channels.
- The update plate state lives in `localStorage`: `seen-version` (what's new once after an update), `skip-version`, `update-later` (24 h). GitHub's API allows 60 unauthenticated requests an hour; releases are cached 6 h in `AppState.releases`.
- yt-dlp without a JS runtime (deno) prints a warning and may miss formats; format 140 still came through in tests. `search_path()` adds Homebrew and `~/.deno/bin` so a deno there is found.
- `dsp::Gain` clamps to 0..1; the speed uses `dsp::SharedF32` (a `Gain` there silently capped every speed at 1×).
- Sync Tauri commands run on the main thread; the dialog commands are `async` because `blocking_pick_*` must not block it.
- The library segments must fit 4 in a 400 px window: `seg_books` is short ("Books", "Книги"); the sleep chips are 6 equal columns plus an auto-width "chapter" chip.
- The tab labels must fit 5 tabs in a 400 px window: keep `tab_*` strings short (es/pt "Fonoteca", fr "Biblio", ru "Полка", EQ tab is "EQ" everywhere).
