# YouTube Account Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use subagent-driven-development or executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Haos's YouTube account (likes, liked music, watch later, playlists, subscriptions) and YouTube search inside Tapedeck, streamed through the existing episode player.

**Architecture:** yt-dlp (own onedir copy) with `--cookies-from-browser` lists collections as flat JSON lines and resolves a video to a googlevideo audio URL; episodes carry `url = "yt:<id>"`, which `player::open_media` resolves through a cached resolver and opens with `HttpFile`. The UI's 4th library segment becomes "YouTube" with an Account / Downloads switch.

**Tech Stack:** Rust 2024, Tauri 2, existing `HttpFile`, plain JS UI, `ui/i18n.js`.

**Spec:** `docs/superpowers/specs/2026-12-21-youtube-account-design.md`

## Global Constraints
- Episode id `yt|<video id>`, url `yt:<video id>`, `ShowKind::Youtube` (serde `"youtube"`). Downloads keep `dl|yt:<id>`. Do not change existing id formats.
- Long video = `duration_secs > 1200.0`: records progress, bookmarks, continue listening. Otherwise behaves like `ShowKind::Music` (no progress, queue moves on, prev/next change track).
- Audio format for resolving: `140/bestaudio[ext=m4a]/bestaudio[acodec^=mp4a]` (reuse `AUDIO_FORMAT`).
- Resolved URLs cached until 5 min before `expire=`; never persisted.
- Collection lists: pages of 100 (`--playlist-items a-b`), memory cache 30 min per (source, page).
- Live videos (`live_status` `is_live`/`is_upcoming`/`post_live`) are listed but not playable.
- Pref `yt_browser: String`, default `"auto"`; `"none"` = no cookies.
- Errors to UI are `Result<_, String>` in Russian; UI strings only in `ui/i18n.js`, all 10 languages; DOM via `textContent`.
- Unit tests offline; network checks only in `examples/youtube.rs`.
- No new crates.
- Work on branch `feat/youtube-account`. Commit only when Haos says so.

## Review Focus
- Cookies DB locked or browser not logged in: yt-dlp prints "Sign in" / login errors → UI must show the not-signed-in hint, not a raw stack. Test: `classify_error` in Task 3.
- URL expires during a long pause (> 6 h): resume must resolve again, not fail 3 times. Test: `resolver_forgets_on_error` in Task 4.
- Video removed / private inside a playlist (`availability` `private`, title `[Private video]`): skipped from the list. Test: `private_and_deleted_entries_are_dropped` in Task 3.
- Old settings files without `yt_browser` must still load. Test: `prefs_without_yt_browser_load` in Task 2.
- Old onefile copy present, no onedir copy: app still works with it. Test: `find_prefers_onedir_then_onefile` in Task 1.

---

### Task 1: Fast yt-dlp (onedir build)

**Files:**
- Modify: `src-tauri/src/youtube.rs`, `src-tauri/src/lib.rs` (`ytdlp_install`, `ytdlp_update`, `ytdlp_version` status)

**Interfaces:**
- Produces: `Tools { ytdlp: Option<PathBuf>, own: bool, slow: bool }` (`slow` = only the old onefile own copy exists); `pub fn install(bin_dir, on_progress) -> anyhow::Result<PathBuf>` now installs the onedir build; `pub fn run_cmd(tools: &Tools) -> anyhow::Result<Command>` (Command with PATH env and stdin null) used by later tasks.

- [ ] **Step 1: Tests** in `youtube.rs`: `find_prefers_onedir_then_onefile` (temp dir: only `yt-dlp` file → `own && slow`; add `yt-dlp_macos/yt-dlp_macos` → that path, `own && !slow`); `checksum_finds_zip_asset` (`checksum_for(sums, "yt-dlp_macos.zip")`).
- [ ] **Step 2:** `cargo test youtube` → FAIL.
- [ ] **Step 3: Implement.** Constants `ASSET = "yt-dlp_macos.zip"`, `OWN_DIR = "yt-dlp_macos"`, binary `OWN_DIR/yt-dlp_macos`. Install: download zip to `bin/yt-dlp_macos.zip.part`, verify SHA-256, `ditto -x -k` into `bin/yt-dlp_macos.new`, chmod binary 0755, run `--version` once (warm start, failure = error), swap into `bin/yt-dlp_macos` (remove old dir), remove zip and the old onefile `bin/yt-dlp`. Update: try `-U` on the onedir binary; if it fails with a message about the build type, return an error telling the UI to reinstall — instead, `ytdlp_update` calls `install` when the own copy is onedir and `latest` release version ≠ `--version`. Check by hand once which behaviour `-U` has on onedir and keep only the working path.
- [ ] **Step 4:** `cargo test youtube` → PASS; `cargo run --example download -- install /private/tmp/<scratch>/bin` then time `<bin>/yt-dlp_macos/yt-dlp_macos --version` → under 1 s on the second run.
- [ ] **Step 5:** Settings UI (`refreshSettingsTools`): when `tools.slow`, show `ytdlp_slow` hint and the install button labelled `ytdlp_reinstall`.

### Task 2: Browser cookies

**Files:**
- Create: `src-tauri/src/browsers.rs`
- Modify: `src-tauri/src/store.rs` (`Prefs.yt_browser`), `src-tauri/src/lib.rs` (command `yt_browsers`), `src-tauri/src/main.rs`/`lib.rs` mod list

**Interfaces:**
- Produces: `pub struct BrowserChoice { pub id: String /* yt-dlp spec */, pub label: String }`; `pub fn available(home: &Path) -> Vec<BrowserChoice>`; `pub fn resolve(pref: &str, home: &Path) -> Option<String>` (spec for `--cookies-from-browser`, `None` for "none" or nothing found); `pub fn default_profile(profiles_ini: &str) -> Option<String>` (relative or absolute path).
- Tauri command `yt_browsers() -> Vec<BrowserChoice>`.

- [ ] **Step 1: Tests:** `zen_default_profile_from_install_section` (ini with `[Install…] Default=Profiles/r811y5au.Default (release)` and a `[Profile1] Default=1` → the Install one wins); `profile_default_flag_when_no_install_section`; `absolute_profile_path_kept` (`IsRelative=0`); `auto_prefers_zen_then_firefox` (temp home with both ini files); `none_gives_no_cookies`; in `store.rs` `prefs_without_yt_browser_load` (old JSON → `"auto"`).
- [ ] **Step 2:** `cargo test browsers store` → FAIL.
- [ ] **Step 3: Implement.** Zen: `~/Library/Application Support/zen/profiles.ini` → spec `firefox:<abs profile dir>`, label "Zen". Firefox: `~/Library/Application Support/Firefox/profiles.ini` → `firefox:<dir>`. Chromium family listed only if `/Applications/<App>.app` exists: Chrome → `chrome`, Brave → `brave`, Edge → `edge`, Arc → `chrome:~/Library/Application Support/Arc/User Data` (label "Arc"), Vivaldi → `vivaldi`. Safari always listed (`safari`, needs Full Disk Access; label from i18n in UI by id). `resolve("auto")` = Zen, else Firefox, else `None`.
- [ ] **Step 4:** tests PASS.

### Task 3: Collections and search

**Files:**
- Create: `src-tauri/src/ytlist.rs`
- Modify: `src-tauri/src/shelf.rs` (`ShowKind::Youtube`; `episodes()` arm returns empty), `src-tauri/src/lib.rs` (commands, cache)

**Interfaces:**
- Consumes: `youtube::run_cmd`, `browsers::resolve`.
- Produces:
  - `#[serde(tag = "kind", content = "id", rename_all = "lowercase")] pub enum Source { Liked, LikedMusic, WatchLater, Playlists, Subscriptions, Playlist(String), Channel(String), Search(String) }` with `fn url(&self) -> String` (`LL`, `LM`, `WL` → `https://www.youtube.com/playlist?list=…`; `/feed/playlists`; `/feed/channels`; channel → `https://www.youtube.com/channel/<id>/videos`; search → `ytsearch<end>:<q>`).
  - `pub enum Item { Video(Episode), Folder { source: Source, title: String, subtitle: String, artwork: String } }` serialized for the UI (`Playlists` and `Subscriptions` give folders, others give videos).
  - `pub fn parse_line(line: &str, source: &Source) -> Option<Item>`; `pub fn list(tools, cookies: Option<&str>, source: &Source, page: u32) -> anyhow::Result<Vec<Item>>` (page 0 = items 1-100); `pub fn classify_error(stderr: &str) -> String`.
  - Commands: `yt_collection(source: Source, page: u32, refresh: bool) -> Result<Vec<Item>, String>` (async, cache 30 min in `AppState.yt_lists: Mutex<HashMap<(String,u32),(Instant,Vec<Item>)>>`); `yt_account() -> Result<AccountStatus { browser: Option<String>, signed_in: bool, message: Option<String> }, String>` (lists `LL` page item 1 only).
- Video → Episode: id `yt|<id>`, show_id `yt:<source key>`, show_title = channel, kind Youtube, url `yt:<id>`, artwork `https://i.ytimg.com/vi/<id>/mqdefault.jpg`, duration from JSON, `published: None`; library `annotate` applied before returning.

- [ ] **Step 1: Tests** (lines copied from real `--print "%(.{id,title,duration,channel,channel_id,live_status,availability,url,playlist_count})j"` output shapes): `video_line_becomes_episode`; `missing_duration_is_none`; `live_video_marked_unplayable` (Episode needs a flag: add `#[serde(default)] pub live: bool` to `Episode`); `private_and_deleted_entries_are_dropped` (`[Private video]`, `[Deleted video]`, `availability: "private"`); `playlist_line_becomes_folder` (`LL`/`WL` entries from `/feed/playlists` are skipped, they have their own keys); `channel_line_becomes_folder`; `search_url_has_page_end`; `classify_error` maps "Sign in to confirm"/"cookies"/"could not find firefox cookies database" → "Не вошёл в YouTube в браузере", otherwise the last ERROR line.
- [ ] **Step 2:** `cargo test ytlist` → FAIL.
- [ ] **Step 3: Implement** `ytlist.rs`; yt-dlp args: `--flat-playlist --no-warnings --playlist-items <a>-<b> --print <template> [--cookies-from-browser <spec>] -- <url>`; search uses `ytsearch<b>:` and keeps items `a..b`.
- [ ] **Step 4:** tests PASS; `cargo clippy --all-targets -- -D warnings` clean.

### Task 4: Streaming `yt:` URLs

**Files:**
- Modify: `src-tauri/src/youtube.rs` (resolver), `src-tauri/src/player.rs` (`open_media`, `file_hint`, `episode_thread`), `src-tauri/src/lib.rs` (configure resolver at start and on `set_prefs`; prefetch)

**Interfaces:**
- Produces: `pub struct Resolver` with `pub fn global() -> &'static Resolver`, `pub fn configure(&self, bin_dir: PathBuf, cookies: Option<String>)`, `pub fn url(&self, video_id: &str) -> anyhow::Result<String>` (cached), `pub fn prefetch(&self, video_id: &str)` (spawns a thread, ignores errors), `pub fn forget(&self, video_id: &str)`; `fn expires_at(url: &str) -> Option<u64>`.

- [ ] **Step 1: Tests:** `expire_param_parsed`; `cached_url_reused_until_margin` (resolver with an injected fetch closure counting calls; `now` injected); `resolver_forgets_on_error`; in `player.rs` `yt_hint_is_mp4`.
- [ ] **Step 2:** FAIL.
- [ ] **Step 3: Implement.** Resolver holds `Mutex<HashMap<String,(String,u64)>>` and a `fetch: Box<dyn Fn(&str)->anyhow::Result<String> + Send + Sync>` (real one runs `-f AUDIO_FORMAT -g --no-playlist [cookies] -- https://www.youtube.com/watch?v=<id>`, first stdout line). `open_media("yt:<id>")` → `HttpFile::open(&Resolver::global().url(id)?)`. `file_hint` returns `"mp4"` for `yt:`. In `episode_thread`, on `Err` for a `yt:` url call `forget` before retrying. `play_episode`/`advance_queue` for Youtube call `prefetch` of the next queue item.
- [ ] **Step 4:** tests PASS. Live: Task 7 example.

### Task 5: Queue and progress rules

**Files:**
- Modify: `src-tauri/src/lib.rs` (`track_progress`, `save_spot_now`, `advance_queue`, `step`), `src-tauri/src/shelf.rs`

**Interfaces:**
- Produces: `impl Episode { pub fn keeps_spot(&self) -> bool }` (false for Music; for Youtube only when `duration_secs > 1200.0`; true otherwise); `pub fn plays_as_track(&self) -> bool` (Music, or Youtube that does not keep its spot).
- Command `play_youtube(episode: Episode, queue: Vec<Episode>)`: drops live items from the queue, shuffles like `play_music` when `prefs.shuffle` and the episode is a track, resumes long ones from the library, then prefetches the next.

- [ ] **Step 1: Tests:** `short_youtube_is_a_track` (900 s → track, no spot); `long_youtube_keeps_spot` (1500 s); `unknown_duration_youtube_is_a_track`; `music_never_keeps_spot`.
- [ ] **Step 2:** FAIL.
- [ ] **Step 3:** Replace `kind == ShowKind::Music` checks in `track_progress`, `save_spot_now`, `step` with `keeps_spot()` / `plays_as_track()`; `advance_queue`: tracks move on (wrap with repeat), long YouTube moves on like a book when `autoplay_chapters`. `mark_done` only when `keeps_spot()`.
- [ ] **Step 4:** `cargo test` all PASS (111 + new).

### Task 6: UI

**Files:**
- Modify: `ui/index.html`, `ui/app.js`, `ui/style.css`, `ui/i18n.js`

**Interfaces:**
- Consumes: `yt_collection`, `yt_account`, `yt_browsers`, `play_youtube`, `yt_download`, `set_prefs`.

- [ ] **Step 1:** Segment button `data-seg="download"` label key `seg_youtube` ("YouTube" in all languages); inside `#lib-downloads` a `.seg` two-key switch `yt_account` / `yt_downloads` (state in `localStorage.yt-pane`), Downloads = today's content unchanged.
- [ ] **Step 2:** Account pane `#yt-account`: search input (Enter → `Search`), status line from `yt_account` (not signed in → `yt_signin_hint` with browser name and a key "Settings"), collections list (Liked, Liked music, Watch later, Playlists, Subscriptions), opening a collection shows a head with back key, title, refresh key, and the items; folders open their own source; "more" row asks the next page. Video rows reuse `episodeItem` plus a download mini-key that opens the existing target row (podcast / music / book) and calls `yt_download` with `https://www.youtube.com/watch?v=<id>`; live rows get class `live`, no click. Click → `play_youtube` with the visible videos as queue.
- [ ] **Step 3:** Settings: "YouTube account" row with a `<select>` filled from `yt_browsers` plus "auto" and "none", saved through `set_prefs`; status line from `yt_account` after change.
- [ ] **Step 4:** i18n keys in all 10 languages: `seg_youtube, yt_account, yt_downloads, yt_liked, yt_liked_music, yt_watch_later, yt_playlists, yt_subscriptions, yt_search, yt_more, yt_live, yt_signin_hint, yt_signed_in, yt_browser, yt_browser_auto, yt_browser_none, yt_safari_fda, ytdlp_slow, ytdlp_reinstall`.
- [ ] **Step 5:** Headless render check (Helium, mocked `__TAURI__`) for en, ru, ar: segment row fits 400 px, account pane, a collection, settings row.

### Task 7: Live check, docs, version

**Files:**
- Create: `src-tauri/examples/youtube.rs`
- Modify: `AGENTS.md`, `README.md`, `src-tauri/Cargo.toml`, `src-tauri/tauri.conf.json`

- [ ] **Step 1:** Example: `youtube -- list <liked|music|later|playlists|subs|search:q> [browser]` prints count and first 5 titles; `-- play <video id> 20` resolves, prints resolve time, plays 20 s via `PlayerHandle`.
- [ ] **Step 2:** Run it on Haos's Mac: lists non-empty with `auto`; resolve under 6 s; sound plays.
- [ ] **Step 3:** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` all clean; `make app` builds.
- [ ] **Step 4:** AGENTS.md (modules, commands, ids, gotchas: onedir yt-dlp, YT Music library unsupported, live = HLS), README feature line. Version: ask Haos (1.1.0 batch rule vs. 1.2.0).
