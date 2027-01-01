const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const $ = (id) => document.getElementById(id);

const ui = {
  cassette: $("cassette"),
  label: $("label-text"),
  lcd: $("lcd"),
  marquee: $("marquee"),
  track: $("track"),
  station: $("station"),
  tags: $("lcd-tags"),
  lcdClock: $("lcd-clock"),
  spectrum: $("spectrum"),
  seek: $("seek"),
  seekBar: $("seek-bar"),
  seekFill: $("seek-fill"),
  pos: $("pos"),
  dur: $("dur"),
  speed: $("speed"),
  transport: document.querySelector(".transport"),
  prev: $("prev"),
  prevN: $("prev-n"),
  play: $("play"),
  iconPlay: $("icon-play"),
  iconStop: $("icon-stop"),
  iconPause: $("icon-pause"),
  next: $("next"),
  nextN: $("next-n"),
  fav: $("fav"),
  iconHeart: $("icon-heart"),
  iconBookmark: $("icon-bookmark"),
  iconShuffle: $("icon-shuffle"),
  volume: $("volume"),
  moods: $("moods"),
  search: $("search"),
  list: $("list"),
  empty: $("empty"),
};

const FAVORITES = "favorites";
// The user's own stations, added by stream link.
const CUSTOM = "custom";
let customStations = [];
const emptyFavorites = () => t("empty_favorites");

let player = { status: "stopped", station: null, title: null, error: null, volume: 0.7, episode: null };
let favorites = [];
let lastStation = null;
let currentMood = null;
let shownStations = [];
let requestId = 0;
let prefs = null;
let speedChoices = [1];

function isFavorite(station) {
  return !!station && favorites.some((s) => s.id === station.id);
}

function shorten(text, max) {
  return text.length > max ? text.slice(0, max - 1).trimEnd() + "…" : text;
}

/// Seconds as mm:ss or h:mm:ss.
function clock(secs) {
  secs = Math.max(0, Math.floor(secs));
  const h = Math.floor(secs / 3600);
  const m = Math.floor(secs / 60) % 60;
  const s = String(secs % 60).padStart(2, "0");
  return h ? `${h}:${String(m).padStart(2, "0")}:${s}` : `${String(m).padStart(2, "0")}:${s}`;
}

function el(tag, props = {}, ...children) {
  const node = Object.assign(document.createElement(tag), props);
  node.append(...children.filter((c) => c != null));
  return node;
}

/// Picture from the web, or the cassette placeholder if there is none or it fails.
function art(url) {
  if (url && url.startsWith("http")) {
    const img = el("img", { alt: "", src: url, loading: "lazy" });
    img.onerror = () => img.replaceWith(el("span", { className: "noimg" }));
    return img;
  }
  return el("span", { className: "noimg" });
}

function svgIcon(path) {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  const p = document.createElementNS(ns, "path");
  p.setAttribute("d", path);
  svg.append(p);
  return svg;
}

// ---- display ----

function setMarquee(text) {
  if (ui.track.textContent === text) return;
  ui.track.textContent = text;
  ui.marquee.classList.remove("scroll");
  // Measure after layout: scroll only text that does not fit.
  requestAnimationFrame(() => {
    if (ui.track.scrollWidth > ui.marquee.clientWidth) {
      ui.marquee.style.setProperty("--marquee-time", `${Math.max(8, text.length * 0.28)}s`);
      ui.marquee.classList.add("scroll");
    }
  });
}

let seeking = null; // fraction 0..1 while the seek bar is being dragged

function renderSeek() {
  const ep = player.episode;
  ui.seek.hidden = !ep;
  if (!ep) return;
  const dur = player.duration_secs || ep.duration_secs || 0;
  const pos = seeking != null && dur ? seeking * dur : player.position_secs || 0;
  ui.pos.textContent = clock(pos);
  ui.dur.textContent = dur ? clock(dur) : "--:--";
  const pct = dur ? Math.min(100, (pos / dur) * 100) : 0;
  ui.seekFill.style.width = `${pct}%`;
  // The same episode in an open list follows along.
  const bar = document.querySelector(`li[data-ep="${CSS.escape(ep.id)}"] .ep-bar div`);
  if (bar && dur) bar.style.width = `${pct}%`;
}

/// Index of the chapter the position is in, or -1.
function currentChapter() {
  const list = player.chapters || [];
  let i = -1;
  for (let k = 0; k < list.length; k++) if (list[k].start_secs <= (player.position_secs || 0) + 0.25) i = k;
  return i;
}

/// Mirrors `Episode::plays_as_track`: music, and YouTube videos up to 20 minutes.
function isTrack(ep) {
  return !!ep && (ep.kind === "music" || (ep.kind === "youtube" && !(ep.duration_secs > 1200)));
}

function renderNow() {
  const ep = player.episode;
  const music = isTrack(ep);
  const spoken = !!ep && !music;
  const st = ep ? null : player.station || lastStation;
  const active = player.status === "playing" || player.status === "connecting";

  ui.lcd.classList.toggle("error", player.status === "error");
  ui.cassette.classList.toggle("playing", player.status === "playing");
  // Skip amounts on the keys for podcasts and books; tracks and stations step.
  ui.transport.classList.toggle("episode", spoken);

  if (ep) {
    const ch = currentChapter();
    const chapter = ch >= 0 ? player.chapters[ch] : null;
    if (player.status === "connecting") setMarquee(t("connecting"));
    else if (player.status === "error") setMarquee(t("error"));
    else setMarquee(ep.title);
    ui.station.textContent =
      player.status === "error" && player.error ? player.error : chapter && chapter.title !== ep.title ? chapter.title : ep.show_title || ep.title;
    ui.tags.textContent = [
      chapter ? t("chapter_n", { i: ch + 1, n: player.chapters.length }) : t(`kind_${ep.kind}`),
      player.status === "paused" ? t("paused") : "",
    ]
      .filter(Boolean)
      .join(" · ");
    ui.label.textContent = shorten(ep.show_title || ep.title, 26);
  } else {
    const live = player.station && player.status !== "stopped";
    if (live && player.status === "connecting") setMarquee(t("connecting"));
    else if (live && player.status === "error") setMarquee(t("error"));
    else if (live) setMarquee(player.title || player.station.name);
    else setMarquee(st ? t("stopped") : t("no_signal"));
    // Backend errors are not translated: show them as detail under "Error".
    const failed = live && player.status === "error" && player.error;
    ui.station.textContent = failed ? player.error : st ? st.name : t("pick_station");
    ui.tags.textContent = st ? [st.codec, st.bitrate ? `${st.bitrate}K` : "", st.country].filter(Boolean).join(" ") : "";
    ui.label.textContent = st ? shorten(st.name, 26) : t("label_empty");
  }
  ui.station.title = ui.station.textContent;

  // SVG elements have no .hidden property: set the attribute itself.
  ui.iconPlay.toggleAttribute("hidden", active);
  ui.iconStop.toggleAttribute("hidden", !active || !!ep);
  ui.iconPause.toggleAttribute("hidden", !active || !ep);
  ui.play.disabled = !ep && !st;
  ui.play.classList.toggle("down", active);

  // The fourth key: favorite station, bookmark in a podcast or book, shuffle for music.
  ui.iconHeart.toggleAttribute("hidden", !!ep);
  ui.iconBookmark.toggleAttribute("hidden", !spoken);
  ui.iconShuffle.toggleAttribute("hidden", !music);
  if (music) {
    ui.fav.disabled = false;
    ui.fav.classList.toggle("on", prefs.shuffle);
    ui.fav.title = t("shuffle");
    ui.prev.disabled = ui.next.disabled = false;
    ui.prev.title = t("prev_track");
    ui.next.title = t("next_track");
  } else if (ep) {
    ui.fav.disabled = false;
    ui.fav.classList.toggle("on", false);
    ui.fav.title = t("add_bookmark");
    ui.prev.disabled = ui.next.disabled = false;
    ui.prev.title = t("skip_back", { n: prefs.skip_back_secs });
    ui.next.title = t("skip_fwd", { n: prefs.skip_forward_secs });
  } else {
    ui.fav.disabled = !st;
    ui.fav.classList.toggle("on", isFavorite(st));
    ui.fav.title = t("fav");
    ui.prev.disabled = ui.next.disabled = shownStations.length === 0 && favorites.length === 0;
    ui.prev.title = t("prev");
    ui.next.title = t("next");
  }
  ui.prevN.textContent = `−${prefs.skip_back_secs}`;
  ui.nextN.textContent = `+${prefs.skip_forward_secs}`;

  for (const li of ui.list.children) {
    li.classList.toggle("current", !!player.station && li.dataset.id === player.station.id && active);
  }
  for (const li of document.querySelectorAll("li[data-ep]")) {
    li.classList.toggle("current", !!ep && li.dataset.ep === ep.id);
  }
  // Always on the deck: it sets the speed of every file (podcasts, books,
  // music) even while the radio plays, which stays at 1×; lit only for a file.
  const speed = player.speed || prefs.speed || 1;
  ui.speed.textContent = `${speed}×`;
  ui.speed.classList.toggle("on", !!ep && speed !== 1);
  const chapterChip = focusUi.sleepChips.querySelector('[data-min="chapter"]');
  if (chapterChip) chapterChip.disabled = !spoken;
  renderSeek();
  renderNowExtra();
}

// ---- chapters and bookmarks of what plays ----

const extra = { episode: null, chapters: null, bookmarks: [], req: 0 };

async function loadBookmarks(id) {
  const req = ++extra.req;
  const list = await invoke("bookmarks", { episodeId: id });
  if (req === extra.req) {
    extra.bookmarks = list;
    extra.chapters = null; // rebuild
    renderNowExtra();
  }
}

function markItem(label, secs, onClick, onDelete) {
  const li = el(
    "li",
    {},
    el("span", { className: "at", textContent: clock(secs) }),
    el("span", { className: "name", textContent: label, title: label }),
  );
  li.addEventListener("click", onClick);
  if (onDelete) {
    const del = el("button", { className: "mini-key danger", title: t("delete") });
    del.append(svgIcon("M6 6l12 12M18 6L6 18"));
    del.addEventListener("click", (e) => {
      e.stopPropagation();
      onDelete();
    });
    li.append(del);
  }
  return li;
}

function renderNowExtra() {
  const box = $("now-extra");
  const ep = player.episode && !isTrack(player.episode) ? player.episode : null;
  if (!ep) {
    box.hidden = true;
    extra.episode = null;
    return;
  }
  if (extra.episode !== ep.id) {
    extra.episode = ep.id;
    extra.bookmarks = [];
    extra.chapters = null;
    loadBookmarks(ep.id);
  }
  const chapters = player.chapters || [];
  const key = JSON.stringify([chapters.length, extra.bookmarks.map((b) => b.position_secs)]);
  if (extra.chapters !== key) {
    extra.chapters = key;
    const chapterTitle = (secs) => {
      let name = "";
      for (const c of chapters) if (c.start_secs <= secs + 0.25) name = c.title;
      return name;
    };
    $("now-chapters").replaceChildren(
      ...(chapters.length ? [el("li", { className: "head", textContent: t("chapters") })] : []),
      ...chapters.map((c) => markItem(c.title, c.start_secs, () => invoke("play_at", { position: c.start_secs }))),
    );
    $("now-bookmarks").replaceChildren(
      el("li", { className: "head", textContent: t("bookmarks") }),
      ...(extra.bookmarks.length
        ? extra.bookmarks.map((b) =>
            markItem(
              chapterTitle(b.position_secs) || ep.title,
              b.position_secs,
              () => invoke("play_at", { position: b.position_secs }),
              async () => {
                extra.bookmarks = await invoke("remove_bookmark", { episodeId: ep.id, position: b.position_secs });
                renderNowExtra();
              },
            ),
          )
        : [el("li", { className: "hint", textContent: t("no_bookmarks") })]),
    );
    const counts = [chapters.length ? String(chapters.length) : "", extra.bookmarks.length ? `★${extra.bookmarks.length}` : ""];
    $("now-count").textContent = counts.filter(Boolean).map((c) => ` · ${c}`).join("");
  }
  box.hidden = false;
  const ch = currentChapter();
  [...$("now-chapters").querySelectorAll("li:not(.head)")].forEach((li, i) => li.classList.toggle("current", i === ch));
}

function setupSeek() {
  const fraction = (e) => {
    const r = ui.seekBar.getBoundingClientRect();
    return Math.min(1, Math.max(0, (e.clientX - r.left) / r.width));
  };
  ui.seekBar.addEventListener("pointerdown", (e) => {
    if (!player.episode) return;
    ui.seekBar.setPointerCapture(e.pointerId);
    seeking = fraction(e);
    renderSeek();
  });
  ui.seekBar.addEventListener("pointermove", (e) => {
    if (seeking == null) return;
    seeking = fraction(e);
    renderSeek();
    sfx.play("tick");
  });
  ui.seekBar.addEventListener("pointerup", () => {
    if (seeking == null) return;
    const dur = player.duration_secs || player.episode?.duration_secs;
    if (dur) invoke("seek", { position: seeking * dur });
    seeking = null;
    sfx.play("select");
  });
}

// ---- spectrum ----

const ctx = ui.spectrum.getContext("2d");
let peaks = [];

function drawSpectrum(bars) {
  const { width: w, height: h } = ui.spectrum;
  const n = bars.length;
  const gap = 6;
  const bw = (w - gap * (n - 1)) / n;
  const segment = 8;
  if (peaks.length !== n) peaks = new Array(n).fill(0);
  ctx.clearRect(0, 0, w, h);
  for (let i = 0; i < n; i++) {
    const v = bars[i] / 255;
    const x = i * (bw + gap);
    const top = Math.round((v * h) / segment) * segment;
    // LED-style segments, dim background column first.
    for (let y = h; y > 0; y -= segment) {
      const lit = h - y < top;
      ctx.fillStyle = lit ? (h - y > h * 0.75 ? "#ff7a59" : "#ffb347") : "rgba(255,179,71,0.08)";
      ctx.fillRect(x, y - segment + 2, bw, segment - 2);
    }
    peaks[i] = Math.max(peaks[i] - 0.012, v);
    if (peaks[i] > 0.02) {
      ctx.fillStyle = "#ffe2b0";
      ctx.fillRect(x, h - peaks[i] * h - 2, bw, 3);
    }
  }
}

// ---- stations ----

function renderList(stations, emptyText, onRemove = null) {
  shownStations = stations;
  // Media keys step through this list too, also with the window closed.
  if (stations.length) invoke("set_station_list", { stations });
  ui.list.replaceChildren();
  ui.empty.hidden = stations.length > 0;
  ui.empty.textContent = emptyText;
  for (const s of stations) {
    const li = el(
      "li",
      {},
      art(s.favicon),
      el("span", { className: "name", textContent: s.name, title: s.name }),
      el("span", { className: "info", textContent: [s.codec, s.bitrate ? `${s.bitrate}k` : ""].filter(Boolean).join(" ") }),
    );
    li.dataset.id = s.id;
    li.addEventListener("click", () => playStation(s));
    if (onRemove) {
      const del = el("button", { className: "mini-key danger remove", title: t("custom_remove") });
      del.append(svgIcon("M6 6l12 12M18 6L6 18"));
      del.addEventListener("click", (e) => {
        e.stopPropagation();
        onRemove(s);
      });
      li.append(del);
    }
    ui.list.append(li);
  }
  renderNow();
}

function setActiveMood(id) {
  currentMood = id;
  for (const b of ui.moods.children) b.classList.toggle("active", b.dataset.id === id);
}

async function showMood(id) {
  setActiveMood(id);
  localStorage.setItem("mood", id);
  ui.search.value = "";
  const custom = id === CUSTOM;
  $("custom-form").hidden = !custom;
  ui.search.hidden = custom;
  if (id === FAVORITES) {
    renderList(favorites, emptyFavorites());
    return;
  }
  if (custom) {
    renderCustom();
    return;
  }
  const req = ++requestId;
  renderList([], t("loading"));
  try {
    const stations = await invoke("stations", { mood: id });
    if (req === requestId) renderList(stations, t("no_stations"));
  } catch (e) {
    if (req === requestId) renderList([], String(e));
  }
}

let searchTimer = null;
function onSearchInput() {
  clearTimeout(searchTimer);
  const q = ui.search.value.trim();
  if (!q) {
    showMood(currentMood || FAVORITES);
    return;
  }
  searchTimer = setTimeout(async () => {
    setActiveMood(null);
    const req = ++requestId;
    renderList([], t("searching"));
    try {
      const stations = await invoke("search", { query: q });
      if (req === requestId) renderList(stations, t("nothing_found"));
    } catch (e) {
      if (req === requestId) renderList([], String(e));
    }
  }, 350);
}

function renderCustom() {
  renderList(customStations, t("custom_empty"), async (s) => {
    customStations = await invoke("remove_custom_station", { id: s.id });
    favorites = favorites.filter((f) => f.id !== s.id);
    sfx.play("stop");
    renderCustom();
  });
}

function setupCustom() {
  const form = $("custom-form");
  const status = $("custom-status");
  form.addEventListener("submit", async (e) => {
    e.preventDefault();
    const url = $("custom-url").value.trim();
    if (!url) return;
    const add = $("custom-add");
    add.disabled = true;
    status.hidden = false;
    status.classList.remove("error");
    status.textContent = t("custom_adding");
    try {
      const name = $("custom-name").value.trim();
      customStations = await invoke("add_custom_station", { name, url });
      const added = customStations[customStations.length - 1];
      $("custom-name").value = "";
      $("custom-url").value = "";
      status.textContent = t("custom_added", { t: name || added?.name || url });
      sfx.play("ding");
      if (currentMood === CUSTOM) renderCustom();
    } catch (err) {
      status.textContent = String(err);
      status.classList.add("error");
      sfx.play("error");
    }
    add.disabled = false;
  });
}

async function playStation(station) {
  lastStation = station;
  await invoke("play", { station });
}

// Previous/next: the backend steps through stations or skips in an episode.
function step(delta) {
  invoke("step", { delta });
}

// ---- library: podcasts, audiobooks, downloads ----

const lib = {
  seg: "podcast",
  data: { shows: [], continue: [], downloads: [] },
  show: null,
  results: null,
  searchTimer: null,
  req: 0,
};

function knownShow(id) {
  return lib.data.shows.find((s) => s.id === id) || (lib.show && lib.show.id === id ? lib.show : null);
}

function isSubscribed(show) {
  return lib.data.shows.some((s) => s.id === show.id);
}

async function refreshLibrary() {
  lib.data = await invoke("library");
  if (lib.seg === "music") renderMusic();
  else if (lib.seg === "download") {
    renderDownloads();
    if (yta.pane === "account" && !yta.stack.length) renderYtList();
  } else if (!lib.show) renderBrowse();
  renderNow();
}

function episodeMeta(ep) {
  const parts = [];
  if (ep.published) parts.push(ep.published);
  if (ep.duration_secs) parts.push(clock(ep.duration_secs));
  if (ep.done) parts.push(t("played"));
  else if (ep.position_secs > 5) parts.push(t("resume_at", { t: clock(ep.position_secs) }));
  return parts.join(" · ");
}

/// A row under a list item with the places something can go; a second press closes it.
function toggleTargetRow(li, targets, onPick) {
  const open = li.nextElementSibling?.classList.contains("move-row");
  document.querySelectorAll(".move-row").forEach((r) => r.remove());
  if (open) return;
  const row = el("li", { className: "move-row" });
  for (const [target, key] of targets) {
    const b = el("button", { className: "btn small", textContent: t(key) });
    b.addEventListener("click", (ev) => {
      ev.stopPropagation();
      onPick(target);
    });
    row.append(b);
  }
  row.addEventListener("click", (ev) => ev.stopPropagation());
  li.after(row);
}

function episodeItem(
  ep,
  queue,
  { withArt = false, withShow = false, onDelete = null, onMove = null, onDownload = null, onMix = null, onPlay = null, disabled = false } = {},
) {
  const pct = ep.done ? 100 : ep.duration_secs ? Math.min(100, (ep.position_secs / ep.duration_secs) * 100) : 0;
  const main = el(
    "div",
    { className: "ep-main" },
    el("span", { className: "name", textContent: ep.title, title: ep.title }),
    el("span", { className: "meta", textContent: [withShow ? ep.show_title : "", episodeMeta(ep)].filter(Boolean).join(" · ") }),
    el("div", { className: "ep-bar" }, el("div", { style: `width:${pct}%` })),
  );
  const li = el("li", { className: ep.done ? "done" : "" }, withArt ? art(ep.artwork) : null, main);
  li.dataset.ep = ep.id;
  if (onMove) {
    const move = el("button", { className: "mini-key", title: t("move_to") });
    move.append(svgIcon("M4 7h6l2 2h8v9H4zM12 13h6M15 10l3 3-3 3"));
    move.addEventListener("click", (e) => {
      e.stopPropagation();
      toggleTargetRow(li, [["music", "move_music"], ["book", "move_book"]], (target) => onMove(ep, target));
    });
    li.append(move);
  }
  if (onMix) {
    const mix = el("button", { className: "mini-key", title: t("yt_mix") });
    mix.append(svgIcon("M4 7h9M4 12h9M4 17h5M17 17V6l4 2M17 17a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0"));
    mix.addEventListener("click", (e) => {
      e.stopPropagation();
      onMix(ep);
    });
    li.append(mix);
  }
  if (onDownload) {
    const dl = el("button", { className: "mini-key", title: t("yt_download") });
    dl.append(svgIcon("M12 4v10M7 10l5 5 5-5M5 19h14"));
    dl.addEventListener("click", (e) => {
      e.stopPropagation();
      toggleTargetRow(
        li,
        [["podcast", "seg_podcasts"], ["music", "seg_music"], ["book", "seg_books"]],
        (target) => onDownload(ep, target),
      );
    });
    li.append(dl);
  }
  if (onDelete) {
    const del = el("button", { className: "mini-key danger", title: t("delete") });
    del.append(svgIcon("M5 7h14M10 7V4h4v3M7 7l1 13h8l1-13"));
    // Two presses: the first arms the button, the second deletes.
    let armed = null;
    del.addEventListener("click", (e) => {
      e.stopPropagation();
      if (armed) {
        clearTimeout(armed);
        onDelete(ep);
        return;
      }
      del.classList.add("armed");
      del.title = t("delete_confirm");
      armed = setTimeout(() => {
        armed = null;
        del.classList.remove("armed");
        del.title = t("delete");
      }, 3000);
    });
    li.append(del);
  }
  if (disabled) {
    li.classList.add("off");
    return li;
  }
  li.addEventListener("click", () => (onPlay ? onPlay(ep) : invoke("play_episode", { episode: ep, queue })));
  return li;
}

function showItem(show) {
  const li = el(
    "li",
    {},
    art(show.artwork),
    el(
      "div",
      { className: "ep-main" },
      el("span", { className: "name", textContent: show.title, title: show.title }),
      el("span", { className: "meta", textContent: show.author }),
    ),
  );
  li.addEventListener("click", () => openShow(show));
  return li;
}

function section(title, items, emptyText) {
  const box = el("div", { className: "section" }, el("h4", { textContent: title }));
  if (items.length) box.append(el("ul", { className: "list episodes" }, ...items));
  else box.append(el("div", { className: "hint pad", textContent: emptyText }));
  return box;
}

function renderBrowse() {
  const list = $("lib-list");
  $("lib-search").placeholder = t(lib.seg === "book" ? "search_books" : "search_podcasts");
  if (lib.results) {
    list.replaceChildren(
      lib.results.length
        ? el("ul", { className: "list episodes" }, ...lib.results.map(showItem))
        : el("div", { className: "empty", textContent: lib.results.error || t("nothing_found") }),
    );
    return;
  }
  const started = lib.data.continue.filter((e) => e.kind === lib.seg);
  const shows = lib.data.shows.filter((s) => s.kind === lib.seg);
  const parts = [];
  if (started.length) {
    parts.push(section(t("continue"), started.map((e) => episodeItem(e, [e], { withArt: true, withShow: true })), ""));
  }
  parts.push(
    section(t(lib.seg === "book" ? "my_books" : "my_podcasts"), shows.map(showItem), t(lib.seg === "book" ? "no_books" : "no_subscriptions")),
  );
  parts.push(lib.seg === "book" ? bookActions() : opmlActions());
  list.replaceChildren(...parts);
  renderNow();
}

function actionRow(hint, ...buttons) {
  const status = el("div", { className: "hint pad action-status" });
  const row = el("div", { className: "actions" }, ...buttons.map(([label, fn]) => {
    const b = el("button", { className: "btn small", textContent: label });
    b.addEventListener("click", async () => {
      b.disabled = true;
      status.classList.remove("error");
      try {
        const text = await fn();
        if (text) {
          status.textContent = text;
          sfx.play("ding");
        }
      } catch (e) {
        status.textContent = String(e);
        status.classList.add("error");
        sfx.play("error");
      }
      b.disabled = false;
    });
    return b;
  }));
  return el("div", { className: "section" }, hint ? el("div", { className: "hint pad", textContent: hint }) : null, row, status);
}

/// Your own audiobooks: one file with chapter marks, or a folder of files.
function bookActions() {
  const add = (folder) => async () => {
    const show = await invoke("add_local_book", { folder });
    if (!show) return "";
    await refreshLibrary();
    openShow(show);
    return "";
  };
  return actionRow(t("add_book_hint"), [t("add_book_file"), add(false)], [t("add_book_folder"), add(true)]);
}

function opmlActions() {
  return actionRow(
    "",
    [
      t("opml_import"),
      async () => {
        const r = await invoke("import_opml");
        if (!r) return "";
        await refreshLibrary();
        return t("opml_done", { added: r.added, found: r.found });
      },
    ],
    [
      t("opml_export"),
      async () => {
        const path = await invoke("export_opml");
        return path ? t("opml_saved", { t: path }) : "";
      },
    ],
  );
}

// ---- music folders and "My lo-fi" ----

const TRACK_LIMIT = 400;
const music = { view: { folders: [], my_lofi_dir: "", my_lofi: [], tracks: [] }, filter: "" };

async function refreshMusic(rescan = false) {
  music.view = await invoke(rescan ? "rescan_music" : "music_library");
  if (lib.seg === "music") renderMusic();
}

function trackMeta(ep) {
  return [ep.show_title, ep.duration_secs ? clock(ep.duration_secs) : ""].filter(Boolean).join(" · ");
}

function trackItem(ep, queue, { reveal = false } = {}) {
  const li = el(
    "li",
    {},
    el(
      "div",
      { className: "ep-main" },
      el("span", { className: "name", textContent: ep.title, title: ep.url }),
      el("span", { className: "meta", textContent: trackMeta(ep) }),
    ),
  );
  li.dataset.ep = ep.id;
  if (reveal) {
    const b = el("button", { className: "mini-key", title: t("reveal") });
    b.append(svgIcon("M3 6h7l2 2h9v11H3zM12 11v5M9.5 13.5 12 16l2.5-2.5"));
    b.addEventListener("click", (e) => {
      e.stopPropagation();
      invoke("reveal_file", { path: ep.url });
    });
    li.append(b);
  }
  li.addEventListener("click", () => invoke("play_music", { episode: ep, queue }));
  return li;
}

function renderMusic() {
  const v = music.view;
  const q = music.filter.toLowerCase();
  const match = (ep) => !q || `${ep.title} ${ep.show_title} ${ep.url}`.toLowerCase().includes(q);
  const lofi = v.my_lofi.filter(match);
  const tracks = v.tracks.filter(match);
  $("music-shuffle").classList.toggle("on", prefs.shuffle);
  $("music-repeat").classList.toggle("on", prefs.repeat);

  const lofiBox = section(t("my_lofi"), lofi.map((ep) => trackItem(ep, lofi, { reveal: true })), t("my_lofi_hint"));
  const open = el("button", { className: "btn small", textContent: t("open_folder") });
  open.addEventListener("click", () => invoke("open_my_lofi"));
  lofiBox.querySelector("h4").append(open);

  const folders = section(
    t("music_folders"),
    v.folders.map((f) => {
      const del = el("button", { className: "mini-key danger", title: t("remove_folder") });
      del.append(svgIcon("M6 6l12 12M18 6L6 18"));
      del.addEventListener("click", async (e) => {
        e.stopPropagation();
        music.view = await invoke("remove_music_folder", { path: f });
        renderMusic();
      });
      return el("li", { className: "folder" }, el("span", { className: "name path", textContent: `\u200e${f}\u200e`, title: f }), del);
    }),
    t("no_folders"),
  );

  const shown = tracks.slice(0, TRACK_LIMIT);
  const all = section(t("all_tracks", { n: tracks.length }), shown.map((ep) => trackItem(ep, tracks)), q ? t("nothing_found") : "");
  if (tracks.length > TRACK_LIMIT) all.append(el("div", { className: "hint pad", textContent: t("more_tracks", { n: tracks.length - TRACK_LIMIT }) }));
  $("music-list").replaceChildren(lofiBox, folders, all);
  renderNow();
}

function setupMusic() {
  $("music-filter").addEventListener("input", (e) => {
    music.filter = e.target.value.trim();
    renderMusic();
  });
  $("music-add").addEventListener("click", async () => {
    music.view = await invoke("add_music_folder");
    renderMusic();
  });
  $("music-shuffle").addEventListener("click", () => {
    prefs.shuffle = !prefs.shuffle;
    sendPrefs();
  });
  $("music-repeat").addEventListener("click", () => {
    prefs.repeat = !prefs.repeat;
    sendPrefs();
  });
  // Also sent when the Books folder changed.
  listen("music-changed", () => {
    refreshMusic();
    refreshLibrary();
  });
}

function onLibrarySearch() {
  clearTimeout(lib.searchTimer);
  const q = $("lib-search").value.trim();
  if (!q) {
    lib.results = null;
    renderBrowse();
    return;
  }
  lib.searchTimer = setTimeout(async () => {
    const req = ++lib.req;
    $("lib-list").replaceChildren(el("div", { className: "empty", textContent: t("searching") }));
    let found;
    try {
      found = await invoke(lib.seg === "book" ? "book_search" : "podcast_search", { query: q });
    } catch (e) {
      found = Object.assign([], { error: String(e) });
    }
    if (req !== lib.req) return;
    lib.results = found;
    renderBrowse();
  }, 450);
}

function renderShowHead() {
  const show = lib.show;
  $("show-title").textContent = show.title;
  $("show-title").title = show.title;
  $("show-author").textContent = show.author;
  $("show-art").replaceChildren(art(show.artwork));
  const sub = isSubscribed(show);
  const btn = $("show-sub");
  btn.textContent = t(show.kind === "book" ? (sub ? "saved" : "save_book") : sub ? "subscribed" : "subscribe");
  btn.classList.toggle("on", sub);
}

async function openShow(show) {
  lib.show = show;
  $("lib-browse").hidden = true;
  $("lib-show").hidden = false;
  renderShowHead();
  const list = $("episodes");
  const empty = $("episodes-empty");
  list.replaceChildren();
  empty.hidden = false;
  empty.textContent = t("loading");
  const req = ++lib.req;
  try {
    const episodes = await invoke("show_episodes", { show, refresh: false });
    if (req !== lib.req) return;
    // Books play in order; the next chapter comes from this queue.
    list.replaceChildren(...episodes.map((ep) => episodeItem(ep, episodes)));
    empty.hidden = episodes.length > 0;
    empty.textContent = t("no_episodes");
    renderNow();
  } catch (e) {
    if (req === lib.req) empty.textContent = String(e);
  }
}

function closeShow() {
  lib.show = null;
  ++lib.req;
  $("lib-show").hidden = true;
  $("lib-browse").hidden = false;
  refreshLibrary();
}

// ---- downloads ----

let tools = null;
/// Starts a YouTube download into the chosen place; set up by `setupDownloads`.
let startDownload = null;

function renderDownloads() {
  const items = lib.data.downloads;
  $("downloads").replaceChildren(
    ...items.map((ep) =>
      episodeItem(ep, items, {
        withArt: true,
        withShow: true,
        onDelete: async (e) => {
          lib.data.downloads = await invoke("delete_download", { id: e.id });
          sfx.play("stop");
          renderDownloads();
        },
        onMove: async (e, target) => {
          const status = $("yt-status");
          status.hidden = false;
          try {
            lib.data.downloads = await invoke("move_download", { id: e.id, target });
            status.classList.remove("error");
            status.textContent = t(target === "music" ? "moved_music" : "moved_book", { t: e.title });
            sfx.play("ding");
            await refreshLibrary();
            if (target === "music") refreshMusic(true);
          } catch (err) {
            status.textContent = String(err);
            status.classList.add("error");
            sfx.play("error");
          }
          renderDownloads();
        },
      }),
    ),
  );
  $("downloads-empty").hidden = items.length > 0;
  renderNow();
}

async function refreshTools() {
  tools = await invoke("download_status");
  const ok = !!tools.tools.ytdlp;
  $("yt-go").disabled = !ok || tools.busy;
  $("yt-hint").textContent = t("yt_hint", { dir: tools.dir });
  $("yt-install").hidden = ok;
  if (!ok) {
    const status = $("yt-status");
    status.hidden = false;
    status.textContent = t("yt_missing");
    status.classList.add("error");
  }
  return tools;
}

/// Fetches the app's own yt-dlp; progress comes as `download-progress` events.
async function installYtdlp() {
  const status = $("yt-status");
  $("yt-install").disabled = true;
  $("ytdlp-btn").disabled = true;
  try {
    const v = await invoke("ytdlp_install");
    status.hidden = false;
    status.classList.remove("error");
    status.textContent = t("ytdlp_own", { v });
    sfx.play("ding");
  } catch (e) {
    status.hidden = false;
    status.textContent = String(e);
    status.classList.add("error");
    sfx.play("error");
  }
  $("yt-meter").hidden = true;
  $("yt-install").disabled = false;
  $("ytdlp-btn").disabled = false;
  await refreshSettingsTools();
}

let dlTarget = localStorage.getItem("dl-target") || "podcast";

function renderTarget() {
  for (const b of $("yt-target").querySelectorAll("button")) b.classList.toggle("active", b.dataset.target === dlTarget);
}

function setupDownloads() {
  for (const b of $("yt-target").querySelectorAll("button")) {
    b.addEventListener("click", () => {
      dlTarget = b.dataset.target;
      localStorage.setItem("dl-target", dlTarget);
      renderTarget();
    });
  }
  renderTarget();
  const go = $("yt-go");
  const url = $("yt-url");
  const status = $("yt-status");
  const meter = $("yt-meter");
  const fill = $("yt-meter-fill");
  listen("download-progress", (event) => {
    const { stage, progress } = event.payload;
    const n = Math.round(progress * 100);
    meter.hidden = false;
    fill.style.width = `${n}%`;
    status.hidden = false;
    status.classList.remove("error");
    const key = { compress: "yt_compressing", install: "ytdlp_installing" }[stage] || "yt_downloading";
    status.textContent = t(key, { n });
    if (stage === "install") $("tool-ytdlp").textContent = t("ytdlp_installing", { n });
  });
  startDownload = (link, target) => {
    url.value = link;
    dlTarget = target;
    localStorage.setItem("dl-target", dlTarget);
    renderTarget();
    showYtPane("downloads");
    start();
  };
  const start = async () => {
    const link = url.value.trim();
    if (!link || go.disabled) return;
    go.disabled = true;
    status.hidden = false;
    status.classList.remove("error");
    status.textContent = t("yt_downloading", { n: 0 });
    meter.hidden = false;
    fill.style.width = "0%";
    try {
      const ep = await invoke("yt_download", { url: link, target: dlTarget });
      url.value = "";
      const done = { music: "moved_music", book: "moved_book" }[dlTarget] || "yt_done";
      status.textContent = t(done, { t: ep.title });
      sfx.play("ding");
      await refreshLibrary();
      if (dlTarget === "music") refreshMusic(true);
    } catch (e) {
      status.textContent = String(e);
      status.classList.add("error");
      sfx.play("error");
    }
    meter.hidden = true;
    go.disabled = !tools?.tools.ytdlp;
  };
  go.addEventListener("click", start);
  url.addEventListener("keydown", (e) => {
    if (e.key === "Enter") start();
  });
  $("open-folder").addEventListener("click", () => invoke("reveal_downloads"));
  $("yt-install").addEventListener("click", installYtdlp);
}

// ---- YouTube account ----

const YT_COLLECTIONS = [
  ["mixes", "yt_mixes"],
  ["liked", "yt_liked"],
  ["liked_music", "yt_liked_music"],
  ["watch_later", "yt_watch_later"],
  ["playlists", "yt_playlists"],
  ["subscriptions", "yt_subscriptions"],
];
/// Rows on screen whose sound is prepared before any click.
const YT_READY_ROWS = 6;
/// A pointer resting this long on a row prepares that video.
const YT_HOVER_MS = 120;

const yta = {
  pane: localStorage.getItem("yt-pane") === "downloads" ? "downloads" : "account",
  /// Opened lists, the last one on screen: { source, title, sub, items, more, error, loading }.
  stack: [],
  account: null,
  preloaded: false,
  req: 0,
};

function showYtPane(pane) {
  yta.pane = pane;
  localStorage.setItem("yt-pane", pane);
  $("yt-account").hidden = pane !== "account";
  $("yt-dl").hidden = pane !== "downloads";
  if (pane === "account") {
    renderYtList();
    if (!yta.account) checkYtAccount();
  } else renderDownloads();
}

/// The account known from last time is shown at once and checked behind it.
async function checkYtAccount(onChange) {
  const ask = async (refresh) => {
    yta.account = await invoke("yt_account", { refresh }).catch((e) => ({
      browser: null,
      signed_in: false,
      message: String(e),
      fresh: true,
    }));
    renderYtSignin();
    onChange?.(yta.account);
  };
  await ask(false);
  if (!yta.account.fresh) await ask(true);
  if (yta.account.signed_in) preloadYtLists();
}

/// Reads the account's lists one by one, so their keys open at once.
async function preloadYtLists() {
  if (yta.preloaded) return;
  yta.preloaded = true;
  const top = [];
  for (const [kind] of YT_COLLECTIONS) {
    const args = { source: { kind }, page: 0 };
    let got = await invoke("yt_collection", { ...args, refresh: false }).catch(() => null);
    if (got && !got.fresh) got = await invoke("yt_collection", { ...args, refresh: true }).catch(() => got);
    if (got) top.push(...playable(got.items).slice(0, 2));
  }
  // The first click after opening a list; an open list prepares its own rows.
  if (!yta.stack.length) prefetchYt(top);
}

/// Prepares the videos on screen, from the top row down.
function prefetchVisible() {
  const top = yta.stack.at(-1);
  if (!top || yta.pane !== "account") return;
  const box = $("yta-list").getBoundingClientRect();
  if (!box.height) return;
  const seen = new Set();
  for (const li of $("yta-list").querySelectorAll("li[data-ep]")) {
    const r = li.getBoundingClientRect();
    if (r.top >= box.bottom) break;
    if (r.bottom > box.top) seen.add(li.dataset.ep);
  }
  prefetchYt(playable(top.items).filter((e) => seen.has(e.id)).slice(0, YT_READY_ROWS));
}

function prefetchYt(episodes) {
  const ids = episodes.map((e) => e.url.slice(3));
  if (ids.length) invoke("yt_prefetch", { ids });
}

function ytAccountText(a) {
  if (!a) return "…";
  if (a.signed_in) return t("yt_signed_in", { b: a.browser });
  if (!a.browser) return t("yt_no_browser");
  return [t("yt_signin_hint", { b: a.browser }), a.message].filter(Boolean).join(" · ");
}

function renderYtSignin() {
  const a = yta.account;
  $("yta-signin").hidden = !a || a.signed_in;
  $("yta-signin-text").textContent = ytAccountText(a);
}

function folderRow(title, sub, artwork, onOpen) {
  const li = el(
    "li",
    { className: "yt-folder" },
    art(artwork || ""),
    el(
      "div",
      { className: "ep-main" },
      el("span", { className: "name", textContent: title, title }),
      sub ? el("span", { className: "meta", textContent: sub }) : null,
    ),
  );
  li.addEventListener("click", onOpen);
  return li;
}

function openYtSource(source, title, sub = "", { fresh = false } = {}) {
  const entry = { source, title, sub, items: [], page: 0, more: false, error: null, loading: true };
  if (fresh) yta.stack = [entry];
  else yta.stack.push(entry);
  renderYtList();
  loadYtPage(entry, false);
}

async function loadYtPage(entry, refresh) {
  if (refresh) {
    entry.items = [];
    entry.page = 0;
  }
  const page = entry.page;
  entry.loading = true;
  entry.error = null;
  renderYtList();
  const req = ++yta.req;
  try {
    const got = await invoke("yt_collection", { source: entry.source, page, refresh });
    entry.items = entry.items.concat(got.items);
    entry.page = page + 1;
    entry.more = got.more;
    if (page === 0) {
      if (!got.fresh) updateYtList(entry);
    }
  } catch (e) {
    entry.error = String(e);
    entry.more = false;
  }
  entry.loading = false;
  if (req === yta.req || yta.stack.at(-1) === entry) renderYtList();
  if (page === 0) prefetchVisible();
}

/// A list shown from an earlier read: reads it again and shows what changed.
async function updateYtList(entry) {
  const got = await invoke("yt_collection", { source: entry.source, page: 0, refresh: true }).catch(() => null);
  // "More" or refresh was pressed meanwhile: the list on screen stays.
  if (!got || entry.page !== 1 || entry.loading) return;
  if (JSON.stringify(got.items) === JSON.stringify(entry.items)) return;
  entry.items = got.items;
  entry.more = got.more;
  if (yta.stack.at(-1) === entry) {
    renderYtList();
    prefetchVisible();
  }
}

function playable(items) {
  return items.filter((i) => i.type === "video" && !i.live).map((i) => i.episode);
}

function ytVideoRow(item, queue) {
  const row = episodeItem(item.episode, queue, {
    withArt: true,
    withShow: true,
    disabled: item.live,
    onPlay: (ep) => invoke("play_youtube", { episode: ep, queue }),
    // YouTube's endless list of songs like this one.
    onMix: !item.live && isTrack(item.episode)
      ? (ep) => openYtSource({ kind: "playlist", id: `RD${ep.url.slice(3)}` }, ep.title, t("yt_mix"))
      : null,
    onDownload: (ep, target) => startDownload?.(`https://www.youtube.com/watch?v=${ep.url.slice(3)}`, target),
  });
  if (!item.live) {
    let resting = null;
    row.addEventListener("pointerenter", () => {
      resting = setTimeout(() => prefetchYt([item.episode]), YT_HOVER_MS);
    });
    row.addEventListener("pointerleave", () => clearTimeout(resting));
  }
  return row;
}

function renderYtList() {
  const list = $("yta-list");
  const top = yta.stack.at(-1);
  $("yta-head").hidden = !top;
  $("yta-cols").hidden = !!top;
  if (!top) {
    // Long videos started earlier; the collections are the keys above.
    const started = lib.data.continue.filter((e) => e.kind === "youtube");
    list.replaceChildren(
      started.length ? section(t("continue"), started.map((e) => episodeItem(e, [e], { withArt: true, withShow: true })), "") : "",
    );
    renderNow();
    return;
  }
  $("yta-title").textContent = top.title;
  $("yta-sub").textContent = top.sub;
  const queue = playable(top.items);
  const ul = el(
    "ul",
    { className: "list episodes" },
    ...top.items.map((item) =>
      item.type === "video" ? ytVideoRow(item, queue) : folderRow(item.title, item.subtitle, item.artwork, () => openYtSource(item.source, item.title, item.subtitle)),
    ),
  );
  const parts = [ul];
  if (top.loading) parts.push(el("div", { className: "empty", textContent: t("loading") }));
  else if (top.error) parts.push(el("div", { className: "empty error", textContent: top.error }));
  else if (!top.items.length) parts.push(el("div", { className: "empty", textContent: t("nothing_found") }));
  else if (top.more) {
    const more = el("button", { className: "btn small more", textContent: t("yt_more") });
    more.addEventListener("click", () => loadYtPage(top, false));
    parts.push(more);
  }
  list.replaceChildren(...parts);
  renderNow();
}

function setupYoutube() {
  for (const [kind, key] of YT_COLLECTIONS) {
    const b = el("button", { textContent: t(key), title: t(key) });
    b.addEventListener("click", () => openYtSource({ kind }, t(key)));
    $("yta-cols").append(b);
  }
  // The last key: saved videos. Back returns to the list a download came from.
  const saved = el("button", { textContent: t("yt_downloads"), title: t("yt_downloads") });
  saved.addEventListener("click", () => showYtPane("downloads"));
  $("yta-cols").append(saved);
  $("yt-dl-back").addEventListener("click", () => showYtPane("account"));
  $("yta-search").addEventListener("keydown", (e) => {
    const q = e.target.value.trim();
    if (e.key !== "Enter" || !q) return;
    openYtSource({ kind: "search", id: q }, `“${q}”`, t("yt_search"), { fresh: true });
  });
  $("yta-back").addEventListener("click", () => {
    yta.stack.pop();
    ++yta.req;
    renderYtList();
  });
  let settled = null;
  $("yta-list").addEventListener("scroll", () => {
    clearTimeout(settled);
    settled = setTimeout(prefetchVisible, 250);
  });
  $("yta-refresh").addEventListener("click", () => {
    const top = yta.stack.at(-1);
    if (top && !top.loading) loadYtPage(top, true);
  });
  $("yta-settings").addEventListener("click", () => showView("settings"));
}

async function setupYtBrowserPicker() {
  const select = $("pref-yt-browser");
  const found = await invoke("yt_browsers").catch(() => []);
  const options = [
    ["auto", t("yt_browser_auto")],
    ...found.map((b) => [b.id, b.label]),
    ["none", t("yt_browser_none")],
  ];
  if (!options.some(([id]) => id === prefs.yt_browser)) options.push([prefs.yt_browser, prefs.yt_browser]);
  select.replaceChildren(...options.map(([value, textContent]) => el("option", { value, textContent })));
  select.value = prefs.yt_browser;
  select.addEventListener("change", async () => {
    prefs.yt_browser = select.value;
    await sendPrefs();
    yta.account = null;
    yta.preloaded = false;
    yta.stack = [];
    refreshYtAccountStatus();
  });
}

async function refreshYtAccountStatus() {
  const status = $("yt-account-status");
  status.textContent = "…";
  await checkYtAccount((a) => {
    const safari = prefs.yt_browser === "safari" && !a.signed_in;
    status.textContent = safari ? `${ytAccountText(a)} · ${t("yt_safari_fda")}` : ytAccountText(a);
    status.classList.toggle("missing", !a.signed_in);
  });
  if (lib.seg === "download" && yta.pane === "account") renderYtList();
}

function showSeg(seg) {
  lib.seg = seg;
  localStorage.setItem("lib-seg", seg);
  for (const b of $("lib-seg").children) b.classList.toggle("active", b.dataset.seg === seg);
  const downloads = seg === "download";
  $("lib-downloads").hidden = !downloads;
  $("lib-music").hidden = seg !== "music";
  if (seg === "music") {
    $("lib-browse").hidden = $("lib-show").hidden = true;
    refreshMusic(true);
    return;
  }
  if (downloads) {
    $("lib-browse").hidden = $("lib-show").hidden = true;
    refreshTools();
    showYtPane(yta.pane);
  } else if (lib.show && lib.show.kind === seg) {
    $("lib-browse").hidden = true;
    $("lib-show").hidden = false;
  } else {
    lib.show = null;
    $("lib-show").hidden = true;
    $("lib-browse").hidden = false;
    $("lib-search").value = "";
    lib.results = null;
  }
  refreshLibrary();
}

function setupLibrary() {
  for (const b of $("lib-seg").children) b.addEventListener("click", () => showSeg(b.dataset.seg));
  $("lib-search").addEventListener("input", onLibrarySearch);
  $("show-back").addEventListener("click", closeShow);
  $("show-sub").addEventListener("click", async () => {
    if (!lib.show) return;
    lib.data.shows = await invoke("toggle_subscribe", { show: lib.show });
    if (isSubscribed(lib.show)) sfx.play("ding");
    renderShowHead();
    renderNow();
  });
  setupDownloads();
  setupYoutube();
  setupMusic();
}

// ---- equalizer ----

let eq = null;

function bandLabel(hz) {
  return hz >= 1000 ? `${hz / 1000}K` : String(hz);
}

function dbLabel(db) {
  return (db > 0 ? "+" : "") + (Number.isInteger(db) ? db : db.toFixed(1));
}

function renderEq() {
  $("eq-on").checked = eq.settings.enabled;
  $("eq-sliders").classList.toggle("off", !eq.settings.enabled);
  const values = [eq.settings.preamp_db, ...eq.settings.bands_db];
  [...$("eq-sliders").children].forEach((band, i) => {
    const input = band.querySelector("input");
    if (document.activeElement !== input) input.value = values[i];
    band.querySelector(".db").textContent = dbLabel(values[i]);
  });
  for (const b of $("eq-presets").children) {
    const p = eq.presets.find((x) => x.id === b.dataset.id);
    b.classList.toggle("active", p.bands_db.every((v, i) => v === eq.settings.bands_db[i]));
  }
}

function sendEq() {
  invoke("set_eq", { settings: eq.settings });
  renderEq();
}

async function setupEq() {
  eq = await invoke("eq_info");
  const container = $("eq-sliders");
  const labels = ["PRE", ...eq.bands_hz.map(bandLabel)];
  labels.forEach((label, i) => {
    const band = el("div", { className: i === 0 ? "band pre" : "band" });
    const db = el("span", { className: "db" });
    const input = el("input", { type: "range", min: -eq.max_db, max: eq.max_db, step: 0.5 });
    input.addEventListener("input", () => {
      const v = Number(input.value);
      if (i === 0) eq.settings.preamp_db = v;
      else eq.settings.bands_db[i - 1] = v;
      sendEq();
    });
    // Double click puts a band back to 0 dB.
    input.addEventListener("dblclick", () => {
      input.value = 0;
      input.dispatchEvent(new Event("input"));
    });
    band.append(db, input, el("span", { className: "hz", textContent: label }));
    container.append(band);
  });
  for (const p of eq.presets) {
    const b = el("button", { textContent: t(`preset_${p.id}`, {}, p.label) });
    b.dataset.id = p.id;
    b.addEventListener("click", () => {
      eq.settings.bands_db = [...p.bands_db];
      sendEq();
    });
    $("eq-presets").append(b);
  }
  $("eq-on").addEventListener("change", () => {
    eq.settings.enabled = $("eq-on").checked;
    sendEq();
  });
  renderEq();
}

// ---- focus: pomodoro and sleep timer ----

const SLEEP_CHOICES = [0, 15, 30, 45, 60, 90];

const focusUi = {
  badge: $("focus-badge"),
  phase: $("phase"),
  clock: $("clock"),
  rounds: $("rounds"),
  toggle: $("focus-toggle"),
  skip: $("focus-skip"),
  reset: $("focus-reset"),
  steppers: [...document.querySelectorAll("#view-focus .stepper")],
  sleepLeft: $("sleep-left"),
  sleepChips: $("sleep-chips"),
};

let focus = null;
let sleepChoice = 0;
let configTimer = null;
let editingUntil = 0;

function renderFocus(state) {
  const prev = focus;
  focus = state;
  const idle = state.phase === "idle";
  const isBreak = state.phase === "short_break" || state.phase === "long_break";
  const time = clock(state.remaining_secs);

  focusUi.phase.textContent = t(`phase_${state.phase}`) + (!idle && !state.running ? ` · ${t("paused")}` : "");
  focusUi.phase.classList.toggle("focus", state.phase === "focus");
  focusUi.phase.classList.toggle("break", isBreak);
  focusUi.clock.textContent = time;
  focusUi.clock.classList.toggle("paused", !idle && !state.running);
  focusUi.toggle.textContent = t(idle ? "start" : state.running ? "pause" : "resume");
  focusUi.skip.disabled = idle;
  focusUi.badge.hidden = idle;
  focusUi.badge.textContent = idle ? "" : time;
  ui.lcdClock.hidden = idle;
  ui.lcdClock.textContent = idle ? "" : (isBreak ? "☕ " : "● ") + time;

  if (!prev || prev.done !== state.done || prev.config.long_break_every !== state.config.long_break_every) {
    focusUi.rounds.replaceChildren(
      ...Array.from({ length: state.config.long_break_every }, (_, i) => el("span", { className: i < state.done ? "on" : "" })),
    );
  }

  // Don't overwrite numbers the user is still clicking through.
  if (performance.now() > editingUntil) {
    for (const s of focusUi.steppers) s.querySelector("output").value = state.config[s.dataset.key];
  }

  const left = state.sleep_remaining_secs;
  if (state.sleep_chapter) sleepChoice = "chapter";
  else if (left == null) sleepChoice = 0;
  focusUi.sleepLeft.textContent = state.sleep_chapter ? t("sleep_at_chapter") : left == null ? "" : t("sleep_in", { t: clock(left) });
  for (const b of focusUi.sleepChips.children) b.classList.toggle("active", String(b.dataset.min) === String(sleepChoice));
}

function sendPomodoro() {
  clearTimeout(configTimer);
  configTimer = setTimeout(async () => {
    const config = Object.fromEntries(focusUi.steppers.map((s) => [s.dataset.key, Number(s.querySelector("output").value)]));
    renderFocus(await invoke("set_pomodoro", { config }));
  }, 400);
}

/// − value + with press-and-hold repeat, styled like the deck's keys and LCD.
function buildStepper(box) {
  const min = Number(box.dataset.min);
  const max = Number(box.dataset.max);
  const out = el("output", { className: "lcd-value" });
  const change = (d) => {
    const v = Math.min(max, Math.max(min, Number(out.value) + d));
    if (v === Number(out.value)) return;
    out.value = v;
    editingUntil = performance.now() + 1500;
    sfx.play("tick");
    sendPomodoro();
  };
  const key = (label, d) => {
    const b = el("button", { className: "step", textContent: label });
    let hold = null;
    let repeat = null;
    const stopHold = () => {
      clearTimeout(hold);
      clearInterval(repeat);
    };
    b.addEventListener("pointerdown", () => {
      change(d);
      hold = setTimeout(() => (repeat = setInterval(() => change(d), 70)), 400);
    });
    for (const ev of ["pointerup", "pointerleave", "pointercancel"]) b.addEventListener(ev, stopHold);
    return b;
  };
  box.append(key("−", -1), out, key("+", 1));
}

function setupFocus() {
  for (const min of SLEEP_CHOICES) {
    const b = el("button", { textContent: min ? String(min) : t("off"), title: min ? t("sleep_after", { n: min }) : t("no_sleep") });
    b.dataset.min = min;
    b.addEventListener("click", async () => {
      sleepChoice = min;
      renderFocus(await invoke("set_sleep", { minutes: min }));
    });
    focusUi.sleepChips.append(b);
  }
  const chapter = el("button", { textContent: t("sleep_chapter"), title: t("sleep_chapter_title") });
  chapter.dataset.min = "chapter";
  chapter.addEventListener("click", async () => {
    try {
      sleepChoice = "chapter";
      renderFocus(await invoke("set_sleep_chapter", { on: true }));
    } catch (e) {
      sleepChoice = 0;
      sfx.play("error");
    }
  });
  focusUi.sleepChips.append(chapter);
  focusUi.toggle.addEventListener("click", async () => renderFocus(await invoke("focus_toggle")));
  focusUi.skip.addEventListener("click", async () => renderFocus(await invoke("focus_skip")));
  focusUi.reset.addEventListener("click", async () => renderFocus(await invoke("focus_reset")));
  focusUi.steppers.forEach(buildStepper);
}

// ---- ambient mixer ----

const ambientUi = { on: $("ambient-on"), sliders: $("ambient-sliders"), dot: $("ambient-dot") };

function renderAmbientState() {
  const anyLevel = [...ambientUi.sliders.querySelectorAll("input")].some((i) => Number(i.value) > 0);
  ambientUi.sliders.classList.toggle("off", !ambientUi.on.checked);
  ambientUi.dot.hidden = !(ambientUi.on.checked && anyLevel);
}

async function setupAmbient(settings) {
  const sounds = await invoke("ambient_sounds");
  for (const sound of sounds) {
    const slider = el("input", { type: "range", min: 0, max: 100 });
    slider.value = Math.round((settings.ambient_levels[sound.id] || 0) * 100);
    slider.addEventListener("input", () => {
      // Moving a slider while the mix is off means "I want to hear this".
      if (!ambientUi.on.checked && Number(slider.value) > 0) {
        ambientUi.on.checked = true;
        invoke("set_ambient_on", { on: true });
      }
      invoke("set_ambient_level", { id: sound.id, level: slider.value / 100 });
      renderAmbientState();
    });
    ambientUi.sliders.append(el("label", {}, el("span", { textContent: t(`sound_${sound.id}`, {}, sound.label) }), slider));
  }
  ambientUi.on.checked = settings.ambient_on;
  await listen("ambient-on", (event) => {
    ambientUi.on.checked = event.payload;
    renderAmbientState();
  });
  ambientUi.on.addEventListener("change", () => {
    invoke("set_ambient_on", { on: ambientUi.on.checked });
    renderAmbientState();
  });
  renderAmbientState();
}

// ---- settings ----

async function sendPrefs() {
  prefs = await invoke("set_prefs", { prefs });
  sfx.configure(prefs.ui_sounds, prefs.ui_sounds_volume);
  renderSettings();
  $("music-shuffle").classList.toggle("on", prefs.shuffle);
  $("music-repeat").classList.toggle("on", prefs.repeat);
  renderNow();
}

function renderSettings() {
  $("pref-sounds").checked = prefs.ui_sounds;
  $("pref-sounds-volume").value = Math.round(prefs.ui_sounds_volume * 100);
  $("pref-sounds-volume").disabled = !prefs.ui_sounds;
  $("pref-autoplay").checked = prefs.autoplay_chapters;
  $("pref-tray-track").checked = prefs.tray_track;
  $("pref-compact").checked = prefs.compact_downloads;
  $("pref-speed").value = String(prefs.speed);
  $("pref-trim").checked = prefs.trim_silence;
  for (const b of $("pref-back").children) b.classList.toggle("active", Number(b.dataset.n) === prefs.skip_back_secs);
  for (const b of $("pref-fwd").children) b.classList.toggle("active", Number(b.dataset.n) === prefs.skip_forward_secs);
}

function setupSettings(info) {
  // The language picker lives here now; changing it reloads the page.
  const select = $("lang");
  for (const l of LANGS) select.append(el("option", { value: l.id, textContent: l.name }));
  select.value = lang;
  select.addEventListener("change", () => {
    localStorage.setItem("lang", select.value);
    location.reload();
  });

  for (const [id, key] of [
    ["pref-back", "skip_back_secs"],
    ["pref-fwd", "skip_forward_secs"],
  ]) {
    for (const n of info.skip_choices) {
      const b = el("button", { textContent: t("seconds", { n }) });
      b.dataset.n = n;
      b.addEventListener("click", () => {
        prefs[key] = n;
        sendPrefs();
      });
      $(id).append(b);
    }
  }
  $("pref-sounds").addEventListener("change", (e) => {
    prefs.ui_sounds = e.target.checked;
    sendPrefs();
  });
  let volTimer = null;
  $("pref-sounds-volume").addEventListener("input", (e) => {
    prefs.ui_sounds_volume = e.target.value / 100;
    sfx.configure(prefs.ui_sounds, prefs.ui_sounds_volume);
    clearTimeout(volTimer);
    volTimer = setTimeout(sendPrefs, 300);
  });
  $("pref-tray-track").addEventListener("change", (e) => {
    prefs.tray_track = e.target.checked;
    sendPrefs();
  });
  $("pref-autoplay").addEventListener("change", (e) => {
    prefs.autoplay_chapters = e.target.checked;
    sendPrefs();
  });
  $("pref-compact").addEventListener("change", (e) => {
    prefs.compact_downloads = e.target.checked;
    sendPrefs();
  });
  for (const v of info.speed_choices) $("pref-speed").append(el("option", { value: String(v), textContent: `${v}×` }));
  $("pref-speed").addEventListener("change", async (e) => {
    prefs = await invoke("set_speed", { speed: Number(e.target.value) });
    renderSettings();
  });
  $("pref-trim").addEventListener("change", (e) => {
    prefs.trim_silence = e.target.checked;
    sendPrefs();
  });
  $("pref-lofi-open").addEventListener("click", () => invoke("open_my_lofi"));
  $("ytdlp-btn").addEventListener("click", onYtdlpButton);
  setupYtBrowserPicker();
  setupUpdates(info);
  setupReset();
  $("about").textContent = t("about_text", { v: info.version });
  $("source-link").addEventListener("click", () => invoke("open_link", { url: "https://github.com/SDH4114/tapedeck" }));
  renderSettings();
}

async function refreshSettingsTools() {
  const s = await refreshTools();
  // The left-to-right marks keep the leading "/" in place in the right-aligned box.
  $("pref-folder").textContent = `\u200e${s.dir}\u200e`;
  $("pref-folder").title = s.dir;
  const m = await invoke("music_library");
  $("pref-lofi").textContent = `\u200e${m.my_lofi_dir}\u200e`;
  $("pref-lofi").title = m.my_lofi_dir;
  const tool = $("tool-ytdlp");
  const btn = $("ytdlp-btn");
  const path = s.tools.ytdlp;
  tool.classList.toggle("missing", !path);
  tool.title = path || "";
  if (!path) {
    tool.textContent = t("ytdlp_none");
    btn.textContent = t("ytdlp_install");
    btn.dataset.action = "install";
    btn.hidden = false;
    return;
  }
  // The button only shows when there is something to do: a yt-dlp the user
  // installed is theirs to update, the app's own copy only when a newer one is out.
  btn.hidden = true;
  tool.textContent = t("found");
  const info = await invoke("ytdlp_version").catch(() => null);
  if (!info?.version) return;
  tool.textContent = t(s.tools.own ? "ytdlp_own" : "ytdlp_system", { v: info.version });
  if (s.tools.own && info.newer) {
    btn.textContent = t("ytdlp_update_to", { v: info.latest });
    btn.dataset.action = "update";
    btn.hidden = false;
  } else if (s.tools.slow) {
    // The old single-file copy takes seconds to start on every call.
    tool.title = t("ytdlp_slow");
    btn.textContent = t("ytdlp_reinstall");
    btn.dataset.action = "install";
    btn.hidden = false;
  }
}

async function onYtdlpButton() {
  const btn = $("ytdlp-btn");
  if (btn.dataset.action !== "update") return installYtdlp();
  const tool = $("tool-ytdlp");
  btn.disabled = true;
  tool.textContent = "…";
  try {
    const v = await invoke("ytdlp_update");
    tool.textContent = t("ytdlp_own", { v });
    btn.hidden = true;
    sfx.play("ding");
  } catch (e) {
    tool.textContent = String(e);
    tool.classList.add("missing");
    sfx.play("error");
  }
  btn.disabled = false;
}

/// Two presses: the first arms the button, the second resets.
function setupReset() {
  const btn = $("reset-btn");
  let armed = null;
  btn.addEventListener("click", async () => {
    if (!armed) {
      btn.classList.add("armed");
      btn.textContent = t("reset_confirm");
      armed = setTimeout(() => {
        armed = null;
        btn.classList.remove("armed");
        btn.textContent = t("reset");
      }, 4000);
      return;
    }
    clearTimeout(armed);
    await invoke("reset_settings");
    // Language, tab and other view choices live in the page; start clean.
    localStorage.clear();
    location.reload();
  });
}

// ---- updates and the "what's new" plate ----

/// Release notes (Markdown from GitHub) as plain DOM: headings, lists, lines.
/// Install instructions and checksums are for the web page, not for the plate.
function notesNodes(md) {
  const out = [];
  let list = null;
  let fence = false;
  const clean = (s) =>
    s
      .replace(/\[([^\]]+)\]\([^)]*\)/g, "$1")
      .replace(/[*_`]+/g, "")
      .trim();
  for (const raw of (md || "").split("\n")) {
    const line = raw.trim();
    if (line.startsWith("```")) {
      fence = !fence;
      continue;
    }
    if (fence) continue;
    const heading = line.match(/^#{1,6}\s+(.*)/);
    if (heading && /install|sha-?256|установ/i.test(heading[1])) break;
    if (/^sha-?256/i.test(line)) continue;
    if (heading) {
      list = null;
      out.push(el("h4", { textContent: clean(heading[1]) }));
    } else if (/^[-*+]\s+/.test(line)) {
      if (!list) out.push((list = el("ul")));
      list.append(el("li", { textContent: clean(line.replace(/^[-*+]\s+/, "")) }));
    } else if (line) {
      list = null;
      out.push(el("p", { textContent: clean(line) }));
    } else {
      list = null;
    }
  }
  return out;
}

function closePlate() {
  $("plate").hidden = true;
}

/// keys: [{ label, primary, onClick }]
function showPlate({ title, sub, notes, keys }) {
  $("plate-title").textContent = title;
  $("plate-sub").textContent = sub || "";
  $("plate-notes").replaceChildren(...notesNodes(notes));
  $("plate-notes").hidden = !notes;
  $("plate-status").hidden = true;
  $("plate-meter").hidden = true;
  $("plate-keys").replaceChildren(
    ...keys.map((k) => {
      const b = el("button", { className: k.primary ? "btn primary" : "btn", textContent: k.label });
      b.addEventListener("click", k.onClick);
      return b;
    }),
  );
  $("plate").hidden = false;
}

async function installUpdate() {
  const status = $("plate-status");
  for (const b of $("plate-keys").children) b.disabled = true;
  status.hidden = false;
  status.classList.remove("error");
  status.textContent = t("update_installing", { n: 0 });
  $("plate-meter").hidden = false;
  try {
    // On success the app restarts into the new version.
    await invoke("install_update");
  } catch (e) {
    status.textContent = String(e);
    status.classList.add("error");
    $("plate-meter").hidden = true;
    sfx.play("error");
    for (const b of $("plate-keys").children) b.disabled = false;
  }
}

const LATER_MS = 24 * 3600 * 1000;

/// "Later": not again for a day (the window is rebuilt each time it opens).
function later(version) {
  localStorage.setItem("update-later", JSON.stringify({ v: version, at: Date.now() }));
  closePlate();
}

function postponed(version) {
  try {
    const l = JSON.parse(localStorage.getItem("update-later") || "null");
    return l?.v === version && Date.now() - l.at < LATER_MS;
  } catch {
    return false;
  }
}

function offerUpdate(info) {
  const r = info.latest;
  const keys = info.can_install
    ? [
        { label: t("update_install"), primary: true, onClick: installUpdate },
        { label: t("update_later"), onClick: () => later(r.version) },
      ]
    : [
        { label: t("update_page"), primary: true, onClick: () => invoke("open_link", { url: r.page }) },
        { label: t("update_later"), onClick: () => later(r.version) },
      ];
  keys.push({
    label: t("update_skip"),
    onClick: () => {
      localStorage.setItem("skip-version", r.version);
      closePlate();
    },
  });
  showPlate({ title: t("update_available", { v: r.version }), sub: t("update_from", { v: info.current }), notes: r.notes, keys });
}

function renderUpdateStatus(info) {
  const status = $("update-status");
  if (!info) return;
  status.textContent = info.newer ? t("update_available", { v: info.latest.version }) : t("update_latest", { v: info.current });
}

async function checkUpdates(force) {
  const status = $("update-status");
  if (force) status.textContent = t("update_checking");
  try {
    const info = await invoke("check_update", { force });
    renderUpdateStatus(info);
    const v = info.latest?.version;
    const skipped = localStorage.getItem("skip-version") === v || postponed(v);
    if (info.newer && (force || !skipped)) offerUpdate(info);
    return info;
  } catch (e) {
    if (force) status.textContent = String(e);
    return null;
  }
}

/// After an update: the notes of the version now running, once.
async function showWhatsNew(version) {
  const seen = localStorage.getItem("seen-version");
  localStorage.setItem("seen-version", version);
  if (!seen || seen === version) return false;
  try {
    const r = await invoke("release_notes", { version });
    showPlate({
      title: t("whats_new", { v: version }),
      sub: `${seen} → ${version}`,
      notes: r.notes,
      keys: [{ label: t("update_ok"), primary: true, onClick: closePlate }],
    });
    return true;
  } catch {
    return false;
  }
}

function setupUpdates(info) {
  listen("update-progress", (event) => {
    const n = Math.round(event.payload * 100);
    $("plate-meter-fill").style.width = `${n}%`;
    $("plate-status").textContent = t(n >= 100 ? "update_restarting" : "update_installing", { n });
  });
  $("update-check").addEventListener("click", () => checkUpdates(true));
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && !$("plate").hidden) closePlate();
  });
  // Startup: what's new after an update, else a quiet check for a newer one.
  showWhatsNew(info.version).then((shown) => {
    if (!shown) checkUpdates(false);
  });
}

// ---- views ----

const VIEWS = ["radio", "library", "eq", "focus", "ambient", "settings"];
let lastTab = "radio";

// The window is rebuilt after it is closed; this keeps the tab the user left.
function showView(name) {
  if (name !== "settings") {
    lastTab = name;
    localStorage.setItem("view", name);
  }
  for (const b of $("tabs").children) b.classList.toggle("active", b.dataset.view === name);
  $("settings-btn").classList.toggle("down", name === "settings");
  // Settings need the room more than the cassette does.
  document.body.classList.toggle("settings-open", name === "settings");
  for (const v of VIEWS) $(`view-${v}`).hidden = v !== name;
  if (name === "library") refreshLibrary();
  if (name === "settings") {
    refreshSettingsTools();
    refreshYtAccountStatus();
  }
}

// ---- sounds: one listener for every control ----

function setupSounds() {
  document.addEventListener(
    "pointerdown",
    (e) => {
      const target = e.target.closest("button, li, select");
      if (!target || target.disabled) return;
      if (target.id === "play") {
        const active = player.status === "playing" || player.status === "connecting";
        sfx.play(active ? "stop" : "play");
      } else if (target.id === "settings-btn" || target.id === "show-back") sfx.play("open");
      else if (target.classList.contains("key")) sfx.play("key");
      else if (target.closest(".tabs")) sfx.play("tab");
      else if (target.classList.contains("step")) return; // the stepper ticks itself
      else if (target.closest(".chips, .moods, .seg")) sfx.play("chip");
      else if (target.tagName === "LI") sfx.play("select");
      else sfx.play("button");
    },
    true,
  );
  document.addEventListener("change", (e) => {
    if (e.target.classList?.contains("toggle")) sfx.play("toggle");
  });
  document.addEventListener("input", (e) => {
    if (e.target.type === "range") sfx.play("tick");
  });
}

async function init() {
  applyStaticStrings();
  // The tray menu is drawn by the backend; tell it the language too.
  invoke("set_language", { lang }).catch(() => {});

  const [moods, settings, info] = await Promise.all([invoke("moods"), invoke("settings"), invoke("app_info")]);
  prefs = settings.prefs;
  speedChoices = info.speed_choices;
  sfx.configure(prefs.ui_sounds, prefs.ui_sounds_volume);
  setupSounds();

  for (const m of [{ id: FAVORITES, label: t("favorites") }, { id: CUSTOM, label: t("mood_custom") }, ...moods]) {
    const label = t(`mood_${m.id}`, {}, m.label);
    const b = el("button", { textContent: label, title: label });
    b.dataset.id = m.id;
    b.addEventListener("click", () => showMood(m.id));
    ui.moods.append(b);
  }

  favorites = settings.favorites;
  customStations = settings.custom_stations || [];
  setupCustom();
  lastStation = settings.last_station;
  ui.volume.value = Math.round(settings.volume * 100);

  for (const b of $("tabs").children) b.addEventListener("click", () => showView(b.dataset.view));
  $("settings-btn").addEventListener("click", () => showView($("view-settings").hidden ? "settings" : lastTab));
  setupFocus();
  renderFocus(await invoke("focus_state"));
  await listen("focus-state", (event) => renderFocus(event.payload));
  await setupAmbient(settings);
  await setupEq();
  setupLibrary();
  setupSettings(info);
  setupSeek();

  player = await invoke("player_state");
  let lastStatus = player.status;
  await listen("player-state", (event) => {
    player = event.payload;
    if (player.station) lastStation = player.station;
    if (player.status === "error" && lastStatus !== "error") sfx.play("error");
    // A paused or finished episode changes "continue listening".
    if (player.episode && player.status !== lastStatus && !$("view-library").hidden) refreshLibrary();
    lastStatus = player.status;
    renderNow();
  });
  await listen("spectrum", (event) => drawSpectrum(event.payload));
  drawSpectrum(new Array(24).fill(0));

  ui.play.addEventListener("click", () => invoke("toggle"));
  // Click: faster, right click: slower (both go round).
  const stepSpeed = async (dir) => {
    const n = speedChoices.length;
    const i = speedChoices.indexOf(player.speed || prefs.speed || 1);
    prefs = await invoke("set_speed", { speed: speedChoices[(Math.max(i, 0) + dir + n) % n] });
    renderSettings();
    renderNow();
  };
  ui.speed.addEventListener("click", () => stepSpeed(1));
  ui.speed.addEventListener("contextmenu", (e) => {
    e.preventDefault();
    stepSpeed(-1);
  });
  $("now-extra").open = localStorage.getItem("now-extra") === "open";
  $("now-extra").addEventListener("toggle", () => localStorage.setItem("now-extra", $("now-extra").open ? "open" : ""));
  ui.prev.addEventListener("click", () => step(-1));
  ui.next.addEventListener("click", () => step(1));
  ui.volume.addEventListener("input", () => invoke("set_volume", { volume: ui.volume.value / 100 }));
  ui.fav.addEventListener("click", async () => {
    if (isTrack(player.episode)) {
      prefs.shuffle = !prefs.shuffle;
      sendPrefs();
      return;
    }
    if (player.episode) {
      extra.bookmarks = await invoke("add_bookmark");
      extra.chapters = null;
      sfx.play("ding");
      $("now-extra").open = true;
      renderNowExtra();
      return;
    }
    const st = player.station || lastStation;
    if (!st) return;
    favorites = await invoke("toggle_favorite", { station: st });
    if (isFavorite(st)) sfx.play("ding");
    if (currentMood === FAVORITES) renderList(favorites, emptyFavorites());
    renderNow();
  });
  ui.search.addEventListener("input", onSearchInput);
  document.addEventListener("keydown", (e) => {
    // Inputs and buttons handle their own keys.
    if (["INPUT", "BUTTON", "SELECT"].includes(document.activeElement.tagName)) return;
    if (e.key === " ") {
      e.preventDefault();
      invoke("toggle");
    } else if (e.key === "ArrowRight") {
      step(1);
    } else if (e.key === "ArrowLeft") {
      step(-1);
    }
  });

  lib.data = await invoke("library");
  const savedSeg = localStorage.getItem("lib-seg");
  showSeg(["podcast", "book", "music", "download"].includes(savedSeg) ? savedSeg : "podcast");
  const savedView = localStorage.getItem("view");
  showView(VIEWS.includes(savedView) && savedView !== "settings" ? savedView : "radio");
  const savedMood = localStorage.getItem("mood");
  const known = savedMood === FAVORITES || savedMood === CUSTOM || moods.some((m) => m.id === savedMood);
  showMood(known ? savedMood : favorites.length ? FAVORITES : moods[0].id);
}

init().catch((e) => {
  ui.track.textContent = t("startup_error");
  ui.station.textContent = String(e);
});
