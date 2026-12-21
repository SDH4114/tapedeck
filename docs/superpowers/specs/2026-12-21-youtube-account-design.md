# YouTube account in Tapedeck: design

Date: 2026-12-21. Status: approved by Haos ("шык делай").

## Intent
Haos wants his YouTube account inside Tapedeck: subscriptions, playlists, likes, YouTube Music playlists, plus search, all playable at once (streamed, no download first), with the same EQ, speed, bookmarks and resume as podcasts. Downloads stay as they are. SoundCloud, Spotify and Apple Music are out of scope for now.

## Goals
- Sign-in without passwords or OAuth: yt-dlp reads the YouTube cookies of a browser Haos is already logged into (default Zen).
- Lists: Liked videos (`LL`), Liked music (`LM`), Watch later (`WL`), my playlists (`/feed/playlists`, includes playlists made in YouTube Music), subscriptions (`/feed/channels`, each channel opens its newest videos), YouTube search.
- Click a video: streams through the existing episode path (Range requests), EQ, speed, trim, bookmarks, sleep timer.
- A playlist plays on as a queue (shuffle and repeat like music).
- Long videos (over 20 min) keep their spot like podcasts; short ones behave like music tracks (no saved spot).
- Every video row also has "download" (existing targets: podcast, music, book).

## Non-goals
- Video, comments, liking or subscribing from the app, Google OAuth / Data API.
- The YouTube Music "library" page and uploaded songs (yt-dlp: "YouTube Music is not directly supported", 404 on `music.youtube.com/library/playlists`). YT Music playlists still come through `/feed/playlists`, liked songs through `LM`.
- Live streams: they are HLS only, which Tapedeck does not play. Shown greyed out with a "live" mark, not playable.

## Anti-goals
- Waiting ~10 s after every click (see the yt-dlp build below).
- Storing googlevideo URLs: they expire (`expire=` about 6 h after issue).
- Any secret leaving the Mac or being written by the app: cookies stay in the browser, yt-dlp reads them each call.

## Findings (checked on Haos's Mac, 2026-12-21)
- `--cookies-from-browser "firefox:<Zen profile dir>"` works: LL, WL, LM, `/feed/playlists`, `/feed/channels` all list items (LL had 3577). Zen profiles are in `~/Library/Application Support/zen/profiles.ini` (default = `[Install…] Default=`).
- The current own yt-dlp (`yt-dlp_macos`, onefile) takes 7.5 s per start, every time. The onedir build `yt-dlp_macos.zip` (55 MB zip, 130 MB unpacked, in the same SHA2-256SUMS) takes 7.4 s on its first run, then 0.22 s.
- With the onedir build: `-f 140 -g` = about 4 s; `ytsearch20:` flat = 1.3 s.
- The googlevideo URL accepts Range (206) with `Accept-Ranges: bytes`, so `HttpFile` fits.
- Live recording: `-f 140` fails ("This live stream recording is not available").

## Approaches considered
1. **Browser cookies via yt-dlp (picked).** Zero setup if Haos is logged in in Zen; same tool the app already ships; covers YT Music playlists. Trade-off: depends on the browser profile; Safari needs Full Disk Access, Chromium browsers ask for the Keychain once.
2. In-app Google sign-in window, cookies taken from WKWebView. Google often blocks sign-in in embedded web views; high risk of dead time.
3. YouTube Data API with OAuth. Needs a Google Cloud project and an "unverified app" screen, has no audio, still needs yt-dlp to play. Only adds work.

## Design
### yt-dlp build
- Own copy switches to the onedir build: download `yt-dlp_macos.zip`, check SHA-256 from SHA2-256SUMS, `ditto -x -k` into `<app data>/bin/yt-dlp_macos/`, binary `<…>/yt-dlp_macos/yt-dlp_macos`. Run it once after install (`--version`) so the slow first start happens then, not on the first click.
- `Tools::find`: the onedir copy first, then the old onefile `bin/yt-dlp`, then PATH. If only the old onefile copy exists, the settings show "reinstall for faster start" and the install button installs the onedir build and removes the old file.
- Update: builder checks whether `-U` works on the onedir build; if it does not, "update" re-downloads the zip when the latest release tag is newer than `--version`.

### Account (cookies)
- New pref `yt_browser`: `"auto"` (default), `"none"`, or a yt-dlp spec like `firefox:<path>`, `chrome`, `safari`. Auto picks Zen's default profile, else Firefox's default profile, else none.
- Settings: a "YouTube account" row with a browser picker (found Zen/Firefox profiles, Chrome, Brave, Arc, Edge, Safari) and a status line ("signed in: N liked" / "not signed in: log into YouTube in <browser>").
- Without cookies, search and public channels still work; account lists show the not-signed-in hint.

### Lists
- One backend function per list type, all `--flat-playlist --print "%(.{id,title,duration,channel,channel_id,live_status,availability})j"` (and `playlist_count`/`url` for playlists and channels). Thumbnail built from the id (`https://i.ytimg.com/vi/<id>/mqdefault.jpg`), no thumbnail list kept.
- Pages of 100 (`--playlist-items a-b`), "more" at the bottom.
- Lists cached in memory for 30 min per URL; a refresh key re-fetches.

### Ids and playback
- Show ids: `yt:pl:<playlist id>`, `yt:ch:<channel id>`, `yt:search`. Episode ids: `yt|<video id>` (new; downloads keep `dl|yt:<id>`). New `ShowKind::Youtube`.
- Episode `url` is `yt:<video id>`. `open_media` resolves `yt:` URLs through a resolver: `-f 140/bestaudio[ext=m4a] -g`, cached by video id until 5 min before `expire=`. Reconnects and seeks reuse the cache; an expired or 403 URL is resolved again once.
- When a video starts from a list, the next item is resolved in the background, so "next" starts in about a second.
- Videos with `duration` > 20 min record progress, show in "continue listening", allow bookmarks. Shorter ones: queue moves on like music, no progress.
- LCD shows title and channel; Now Playing as for episodes.

### UI
- The 4th library segment "Downloads" becomes "YouTube" (the 400 px window fits only 4 segments). Inside it a two-key switch "Account / Downloads"; Downloads is today's pane unchanged.
- Account pane: search field (YouTube search on Enter), then the list of collections (Liked, Liked music, Watch later, Playlists, Subscriptions); a collection opens its items with a back key, as podcasts open episodes.
- Video row: title, channel · duration, play on click, small download key (opens the existing target choice), live ones greyed.
- All new strings in `ui/i18n.js` for all 10 languages; `tab`/`seg` strings short.

## Left to the builder
- Exact command names and Rust module split (suggested: `youtube.rs` grows a `account` part or a new `ytlist.rs`).
- Whether `-U` works on onedir.
- The browser list detection details (Chrome etc. only if their app exists in /Applications).

## Checks
- Offline unit tests: Zen/Firefox `profiles.ini` parsing, flat-playlist JSON line parsing (live, private, missing duration), `expire=` parsing and cache expiry, id formats, short/long rule.
- Live example `examples/youtube.rs`: list LL/WL/feed with cookies, search, resolve and play 20 s of one video.
- Not checkable by an agent: clicking in the real window.
