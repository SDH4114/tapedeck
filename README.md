# Tapedeck

A retro tape-deck player for macOS: internet radio, podcasts, audiobooks and your own music, written in Rust with Tauri v2.

A small window with an orange body, a cassette whose reels spin while music plays, and an amber LCD display with a live spectrum. Pick a mood (lo-fi, jazz, ambient, chillout, synthwave, classical, blues) or search for a station. While the app runs, a cassette icon sits in the menu bar. Cmd+W closes the window and the app leaves the Dock, but the music keeps playing; click the menu bar icon (or the Dock icon while it is there) to bring the window back. Cmd+Q quits completely. The window has one fixed size and comes back where you left it.

- Stations come from the open [Radio Browser](https://api.radio-browser.info) catalog, by mood tag or name search. Previous/next keys (on screen, arrow keys and the keyboard's media keys) step through the list on screen.
- Your own stations: "Mine" takes a direct stream link or an .m3u / .pls playlist; the link is checked before it is saved.
- Podcasts: search through the iTunes catalog, episodes from the show's RSS feed, subscriptions, OPML import and export.
- Audiobooks: free LibriVox recordings, found and listed through archive.org, and your own books: one M4B/MP3 file or a folder of chapter files. The next chapter starts by itself.
- Chapter marks inside files (M4B/MP4 and MP3 with ID3 chapters) are listed and jumped to; bookmarks; sleep timer "at the end of the chapter".
- Speed 0.75–3× for podcasts, books and music (not the radio) without the chipmunk voice (time stretching), set with a key on the deck; and an option that shortens long pauses.
- Music folders: MP3, AAC/ALAC, FLAC, WAV, AIFF, Ogg Vorbis with their tags; new files show up by themselves. Shuffle, repeat, and the Tapedeck folder (`~/Music/Tapedeck`, with `Music`, `Podcasts` and `Books` inside): tracks dropped into `Music` show up on their own shelf (with "Show in Finder" to share a file), and every file or folder in `Books` becomes a book.
- Every episode and chapter remembers where you stopped and resumes from there, also after a restart. The display gets a seek bar; previous/next skip back 15 s and forward 30 s (both adjustable).
- YouTube to audio: paste a link and the audio track is saved as M4A into `Podcasts`, `Music` or `Books` of the Tapedeck folder, as you choose. The app installs its own copy of [yt-dlp](https://github.com/yt-dlp/yt-dlp) in one click (the official build, checked against the release's SHA-256 list) and updates it from Settings; a yt-dlp already on the Mac works too. "Compact files" re-encodes inside the app to mono Ogg Vorbis, about a third of the size; ffmpeg is not needed.
- Your YouTube account in the library (the YouTube segment, Account): the mixes YouTube makes for you (My Mix too, and a key on every song that opens its mix), liked videos, liked music, watch later, your playlists (YouTube Music playlists too), subscriptions and YouTube search, streamed at once with the EQ, speed and bookmarks. Sign-in is the YouTube cookies of a browser you are already logged into (Zen or Firefox by default, Chrome, Brave, Edge, Arc, Safari in Settings); nothing is copied or stored, yt-dlp reads them on each call. Videos up to 20 minutes play on like music; longer ones keep their spot like podcasts. Live streams are listed but not playable. The first video takes about 10 s to start (yt-dlp plus a few seconds YouTube makes every new address wait); the next one in a list is prepared ahead.
- A YouTube download can go to podcasts (the downloads list, with resume and speed), music (moved into the Tapedeck folder, kept in stereo) or books; earlier downloads can be moved the same way.
- Updates: the app checks GitHub releases, shows what's new on a cassette-label plate and installs the new version in one click (the archive is checked against its SHA-256), then restarts.
- The menu bar can show the playing song next to the icon (a setting).
- Settings can be reset to defaults; favorites, your stations, music folders and the library stay.
- Retro button sounds (keys, switches, tabs), synthesized in the browser engine, no files; they can be turned off in Settings.
- The current track comes from ICY stream metadata and scrolls on the display.
- 10-band equalizer (31 Hz–16 kHz, ±12 dB) with preamp and presets; it changes the radio sound itself. A 24-band spectrum analyzer drives the display.
- Favorites, volume, EQ and last station are saved between launches.
- Media keys and the Now Playing widget in Control Center work.
- Pomodoro timer (25/5, long break every 4 rounds by default). The time shows on the display, next to the menu bar icon (`● 24:13`) and on the Dock icon badge. A soft chime marks each phase; the radio drops to 15% during breaks.
- Sleep timer (15–90 min): the last 30 seconds fade out, then radio and ambient sounds stop.
- Ambient mixer on top of the radio: rain, waves, wind, fireplace, white, pink and brown noise, each with its own slider. All sounds are synthesized in Rust, there are no audio files.
- Interface in 10 languages: English, Chinese, Hindi, Spanish, Arabic (right-to-left), French, Bengali, Portuguese, Russian, Indonesian. The system language is picked by default; Settings (the gear in the title bar) switches it.
- Audio is decoded in Rust (rodio + symphonia): MP3, AAC-LC, Ogg Vorbis, FLAC. HLS, Opus and HE-AAC streams are filtered out.

## Status

Version 1.3.0. The project is still in development, but the current build is stable for everyday use.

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

Episodes: search, play from a position, skip, pause and resume; and a YouTube audio download:

```sh
cargo run --example episode -- podcast "lex fridman" 600
cargo run --example episode -- book sherlock 1200
cargo run --example episode -- file ~/Music/Tapedeck/some.m4a 30
cargo run --example download -- install /tmp/yt/bin
cargo run --release --example download -- "https://www.youtube.com/watch?v=..." /tmp/yt compact /tmp/yt/bin
cargo run --example probe -- https://somafm.com/groovesalad.pls
cargo run --example update -- check
cargo run --example youtube -- list liked        # also music, later, playlists, mixes, subs, search:<q>, ch:<id>, pl:<id>
cargo run --example youtube -- play <video id> 20
```

Local files: chapter marks, tags, a folder scan, a local book, and playback speed:

```sh
cargo run --example local -- chapters ~/Books/book.m4b
cargo run --example local -- scan ~/Music
cargo run --example local -- book ~/Books/SomeBook
cargo run --release --example local -- speed ~/Books/book.m4b 1.5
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
  src/player.rs     audio thread, stream and episode threads, ring buffer, speed, pause trimming
  src/stretch.rs    time stretching (WSOLA) for playback speed
  src/chapters.rs   chapter marks in M4B/MP4 and MP3 files
  src/local.rs      music folders, tags, local audiobooks
  src/remote.rs     seekable remote file over HTTP Range requests
  src/shelf.rs      podcasts and audiobooks: search, feeds, library and positions
  src/youtube.rs    the app's own yt-dlp, YouTube audio downloads, compact Ogg Vorbis, stream address resolver
  src/ytlist.rs     YouTube account lists and search through yt-dlp
  src/browsers.rs   which browser's cookies yt-dlp reads
  src/eq.rs         10-band equalizer and presets
  src/analyzer.rs   audio taps and FFT spectrum
  src/ambient.rs    procedural ambient sounds, mix, chime
  src/dsp.rs        noise, filters, biquad, FFT, smoothing, shared gains
  src/focus.rs      pomodoro and sleep timer state machines
  src/update.rs     updates from GitHub releases
  src/radio.rs      Radio Browser client, moods, stream filters, checks of own station links
  src/icy.rs        ICY metadata reader
  src/store.rs      settings.json (favorites, volume, EQ, ambient, pomodoro, window, language, prefs)
                    library.json (subscriptions, positions, downloads, bookmarks), music.json (tag cache)
  src/media.rs      media keys, Now Playing
  examples/smoke.rs live playback, spectrum and EQ check
  examples/ambient.rs listen to ambient sounds, loudness and CPU stats
  examples/episode.rs live episode playback check
  examples/download.rs live YouTube audio download check, installs yt-dlp
  examples/youtube.rs  live YouTube account lists, search and streaming check
  examples/probe.rs    checks own station links
  examples/update.rs   checks GitHub releases, test-installs one
  examples/local.rs local files: chapters, tags, scan, books, speed
ui/                 window UI: plain HTML/CSS/JS, no bundler
  i18n.js           interface strings in 10 languages
  sfx.js            button sounds (Web Audio)
scripts/            icon generator
```

## License

[MIT](LICENSE)
