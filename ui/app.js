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
  prev: $("prev"),
  play: $("play"),
  iconPlay: $("icon-play"),
  iconStop: $("icon-stop"),
  next: $("next"),
  fav: $("fav"),
  volume: $("volume"),
  moods: $("moods"),
  search: $("search"),
  list: $("list"),
  empty: $("empty"),
};

const FAVORITES = "favorites";
const emptyFavorites = () => t("empty_favorites");

let player = { status: "stopped", station: null, title: null, error: null, volume: 0.7 };
let favorites = [];
let lastStation = null;
let currentMood = null;
let shownStations = [];
let requestId = 0;

function isFavorite(station) {
  return !!station && favorites.some((s) => s.id === station.id);
}

function shorten(text, max) {
  return text.length > max ? text.slice(0, max - 1).trimEnd() + "…" : text;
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

function renderNow() {
  const st = player.station || lastStation;
  const active = player.status === "playing" || player.status === "connecting";
  const live = player.station && player.status !== "stopped";

  ui.lcd.classList.toggle("error", player.status === "error");
  ui.cassette.classList.toggle("playing", player.status === "playing");

  if (live && player.status === "connecting") {
    setMarquee(t("connecting"));
  } else if (live && player.status === "error") {
    setMarquee(t("error"));
  } else if (live) {
    setMarquee(player.title || player.station.name);
  } else {
    setMarquee(st ? t("stopped") : t("no_signal"));
  }
  // Backend errors are not translated: show them as detail under "Error".
  const failed = live && player.status === "error" && player.error;
  ui.station.textContent = failed ? player.error : st ? st.name : t("pick_station");
  ui.station.title = ui.station.textContent;
  ui.tags.textContent = st
    ? [st.codec, st.bitrate ? `${st.bitrate}K` : "", st.country].filter(Boolean).join(" ")
    : "";
  ui.label.textContent = st ? shorten(st.name, 26) : t("label_empty");

  // SVG elements have no .hidden property: set the attribute itself.
  ui.iconPlay.toggleAttribute("hidden", active);
  ui.iconStop.toggleAttribute("hidden", !active);
  ui.play.disabled = !st;
  ui.play.classList.toggle("down", active);
  ui.fav.disabled = !st;
  ui.fav.classList.toggle("on", isFavorite(st));
  ui.prev.disabled = ui.next.disabled = shownStations.length === 0;

  for (const li of ui.list.children) {
    li.classList.toggle("current", !!player.station && li.dataset.id === player.station.id && active);
  }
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

function renderList(stations, emptyText) {
  shownStations = stations;
  ui.list.replaceChildren();
  ui.empty.hidden = stations.length > 0;
  ui.empty.textContent = emptyText;
  for (const s of stations) {
    const li = document.createElement("li");
    li.dataset.id = s.id;

    let img;
    if (s.favicon && s.favicon.startsWith("http")) {
      img = Object.assign(document.createElement("img"), { alt: "", src: s.favicon });
      img.onerror = () => img.replaceWith(Object.assign(document.createElement("span"), { className: "noimg" }));
    } else {
      img = Object.assign(document.createElement("span"), { className: "noimg" });
    }

    const name = Object.assign(document.createElement("span"), { className: "name", textContent: s.name, title: s.tags });
    const info = Object.assign(document.createElement("span"), {
      className: "info",
      textContent: [s.codec, s.bitrate ? `${s.bitrate}k` : ""].filter(Boolean).join(" "),
    });
    li.append(img, name, info);
    li.addEventListener("click", () => playStation(s));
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
  if (id === FAVORITES) {
    renderList(favorites, emptyFavorites());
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

async function playStation(station) {
  lastStation = station;
  await invoke("play", { station });
}

// Next or previous station in the list on screen, wrapping around.
function stepStation(delta) {
  if (!shownStations.length) return;
  const current = player.station || lastStation;
  const i = current ? shownStations.findIndex((s) => s.id === current.id) : -1;
  const next = i < 0 ? (delta > 0 ? 0 : shownStations.length - 1) : (i + delta + shownStations.length) % shownStations.length;
  playStation(shownStations[next]);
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
    const band = Object.assign(document.createElement("div"), { className: i === 0 ? "band pre" : "band" });
    const db = Object.assign(document.createElement("span"), { className: "db" });
    const input = Object.assign(document.createElement("input"), {
      type: "range",
      min: -eq.max_db,
      max: eq.max_db,
      step: 0.5,
    });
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
    const hz = Object.assign(document.createElement("span"), { className: "hz", textContent: label });
    band.append(db, input, hz);
    container.append(band);
  });
  for (const p of eq.presets) {
    const b = Object.assign(document.createElement("button"), { textContent: t(`preset_${p.id}`, {}, p.label) });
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
  cfg: {
    focus_min: $("cfg-focus"),
    short_break_min: $("cfg-short"),
    long_break_min: $("cfg-long"),
    long_break_every: $("cfg-every"),
  },
  sleepLeft: $("sleep-left"),
  sleepChips: $("sleep-chips"),
};

let focus = null;
let sleepChoice = 0;

function clock(secs) {
  const h = Math.floor(secs / 3600);
  const m = String(Math.floor(secs / 60) % 60).padStart(2, "0");
  const s = String(secs % 60).padStart(2, "0");
  return h ? `${h}:${m}:${s}` : `${m}:${s}`;
}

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
      ...Array.from({ length: state.config.long_break_every }, (_, i) => {
        const dot = document.createElement("span");
        dot.classList.toggle("on", i < state.done);
        return dot;
      }),
    );
  }

  // Don't overwrite a number the user is typing.
  for (const [key, input] of Object.entries(focusUi.cfg)) {
    if (document.activeElement !== input) input.value = state.config[key];
  }

  const left = state.sleep_remaining_secs;
  if (left == null) sleepChoice = 0;
  focusUi.sleepLeft.textContent = left == null ? "" : t("sleep_in", { t: clock(left) });
  for (const b of focusUi.sleepChips.children) b.classList.toggle("active", Number(b.dataset.min) === sleepChoice);
}

function setupFocus() {
  for (const min of SLEEP_CHOICES) {
    const b = Object.assign(document.createElement("button"), {
      textContent: min ? String(min) : t("off"),
      title: min ? t("sleep_after", { n: min }) : t("no_sleep"),
    });
    b.dataset.min = min;
    b.addEventListener("click", async () => {
      sleepChoice = min;
      renderFocus(await invoke("set_sleep", { minutes: min }));
    });
    focusUi.sleepChips.append(b);
  }
  focusUi.toggle.addEventListener("click", async () => renderFocus(await invoke("focus_toggle")));
  focusUi.skip.addEventListener("click", async () => renderFocus(await invoke("focus_skip")));
  focusUi.reset.addEventListener("click", async () => renderFocus(await invoke("focus_reset")));
  for (const input of Object.values(focusUi.cfg)) {
    input.addEventListener("change", async () => {
      const config = Object.fromEntries(
        Object.entries(focusUi.cfg).map(([k, el]) => [k, Math.max(1, Math.round(Number(el.value) || 1))]),
      );
      renderFocus(await invoke("set_pomodoro", { config }));
    });
  }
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
    const label = document.createElement("label");
    const name = Object.assign(document.createElement("span"), { textContent: t(`sound_${sound.id}`, {}, sound.label) });
    const slider = Object.assign(document.createElement("input"), { type: "range", min: 0, max: 100 });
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
    label.append(name, slider);
    ambientUi.sliders.append(label);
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

// ---- views ----

// The window is rebuilt after it is closed; this keeps the tab the user left.
function showView(name) {
  localStorage.setItem("view", name);
  for (const b of $("tabs").children) b.classList.toggle("active", b.dataset.view === name);
  for (const v of ["radio", "eq", "focus", "ambient"]) $(`view-${v}`).hidden = v !== name;
}

// Changing the language reloads the page: all state comes back from the backend.
function setupLanguage() {
  const select = $("lang");
  for (const l of LANGS) select.append(Object.assign(document.createElement("option"), { value: l.id, textContent: l.name }));
  select.value = lang;
  // The tray menu is drawn by the backend; tell it the language too.
  invoke("set_language", { lang }).catch(() => {});
  select.addEventListener("change", () => {
    localStorage.setItem("lang", select.value);
    location.reload();
  });
  applyStaticStrings();
}

async function init() {
  setupLanguage();
  const moods = await invoke("moods");
  for (const m of [{ id: FAVORITES, label: t("favorites") }, ...moods]) {
    const b = Object.assign(document.createElement("button"), { textContent: t(`mood_${m.id}`, {}, m.label) });
    b.dataset.id = m.id;
    b.addEventListener("click", () => showMood(m.id));
    ui.moods.append(b);
  }

  const settings = await invoke("settings");
  favorites = settings.favorites;
  lastStation = settings.last_station;
  ui.volume.value = Math.round(settings.volume * 100);

  for (const b of $("tabs").children) b.addEventListener("click", () => showView(b.dataset.view));
  setupFocus();
  renderFocus(await invoke("focus_state"));
  await listen("focus-state", (event) => renderFocus(event.payload));
  await setupAmbient(settings);
  await setupEq();

  player = await invoke("player_state");
  await listen("player-state", (event) => {
    player = event.payload;
    if (player.station) lastStation = player.station;
    renderNow();
  });
  await listen("spectrum", (event) => drawSpectrum(event.payload));
  drawSpectrum(new Array(24).fill(0));

  ui.play.addEventListener("click", () => invoke("toggle"));
  ui.prev.addEventListener("click", () => stepStation(-1));
  ui.next.addEventListener("click", () => stepStation(1));
  ui.volume.addEventListener("input", () => invoke("set_volume", { volume: ui.volume.value / 100 }));
  ui.fav.addEventListener("click", async () => {
    const st = player.station || lastStation;
    if (!st) return;
    favorites = await invoke("toggle_favorite", { station: st });
    if (currentMood === FAVORITES) renderList(favorites, emptyFavorites());
    renderNow();
  });
  ui.search.addEventListener("input", onSearchInput);
  document.addEventListener("keydown", (e) => {
    // Inputs and buttons handle their own keys.
    if (["INPUT", "BUTTON"].includes(document.activeElement.tagName)) return;
    if (e.key === " ") {
      e.preventDefault();
      invoke("toggle");
    } else if (e.key === "ArrowRight") {
      stepStation(1);
    } else if (e.key === "ArrowLeft") {
      stepStation(-1);
    }
  });

  showView(localStorage.getItem("view") || "radio");
  const savedMood = localStorage.getItem("mood");
  const known = savedMood === FAVORITES || moods.some((m) => m.id === savedMood);
  showMood(known ? savedMood : favorites.length ? FAVORITES : moods[0].id);
}

init().catch((e) => {
  ui.track.textContent = t("startup_error");
  ui.station.textContent = String(e);
});
