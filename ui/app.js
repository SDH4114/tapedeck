const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const $ = (id) => document.getElementById(id);

const ui = {
  now: $("now"),
  coverImg: $("cover-img"),
  track: $("track"),
  station: $("station"),
  fav: $("fav"),
  play: $("play"),
  playIcon: $("play-icon"),
  volume: $("volume"),
  moods: $("moods"),
  search: $("search"),
  list: $("list"),
  empty: $("empty"),
  showTitle: $("show-title"),
  quit: $("quit"),
};

const FAVORITES = "favorites";

let player = { status: "stopped", station: null, title: null, error: null, volume: 0.7 };
let favorites = [];
let lastStation = null;
let currentView = null;
let requestId = 0;

function isFavorite(station) {
  return !!station && favorites.some((s) => s.id === station.id);
}

function setCover(img, url) {
  if (url && url.startsWith("http")) {
    img.hidden = false;
    img.src = url;
    img.onerror = () => {
      img.hidden = true;
    };
  } else {
    img.hidden = true;
    img.removeAttribute("src");
  }
}

function renderNow() {
  const st = player.station || lastStation;
  const active = player.status === "playing" || player.status === "connecting";
  ui.now.classList.toggle("connecting", player.status === "connecting");
  ui.now.classList.toggle("error", player.status === "error");

  if (player.station && player.status !== "stopped") {
    ui.track.textContent = player.title || player.station.name;
    ui.station.textContent =
      player.status === "error" ? player.error || "Ошибка" : player.title ? player.station.name : "Радио";
  } else if (st) {
    ui.track.textContent = st.name;
    ui.station.textContent = "Остановлено";
  } else {
    ui.track.textContent = "Ничего не играет";
    ui.station.textContent = "Выбери настроение ниже";
  }

  setCover(ui.coverImg, st && st.favicon);
  ui.playIcon.textContent = active ? "■" : "▶";
  ui.play.disabled = !st;
  ui.fav.hidden = !st;
  ui.fav.textContent = isFavorite(st) ? "♥" : "♡";
  ui.fav.classList.toggle("on", isFavorite(st));

  for (const li of ui.list.children) {
    li.classList.toggle("current", !!player.station && li.dataset.id === player.station.id && active);
  }
}

function renderList(stations, emptyText) {
  ui.list.replaceChildren();
  ui.empty.hidden = stations.length > 0;
  ui.empty.textContent = emptyText;
  for (const s of stations) {
    const li = document.createElement("li");
    li.dataset.id = s.id;

    const img = document.createElement("img");
    img.alt = "";
    if (s.favicon && s.favicon.startsWith("http")) {
      img.src = s.favicon;
      img.onerror = () => img.replaceWith(Object.assign(document.createElement("span"), { className: "noimg" }));
    } else {
      img.className = "noimg";
    }

    const name = document.createElement("span");
    name.className = "name";
    name.textContent = s.name;
    name.title = s.tags;

    const info = document.createElement("span");
    info.className = "info";
    info.textContent = [s.codec, s.bitrate ? `${s.bitrate}k` : "", s.country].filter(Boolean).join(" · ");

    li.append(img, name, info);
    li.addEventListener("click", () => playStation(s));
    ui.list.append(li);
  }
  renderNow();
}

function setActiveTab(id) {
  currentView = id;
  for (const b of ui.moods.children) b.classList.toggle("active", b.dataset.id === id);
}

async function showMood(id) {
  setActiveTab(id);
  localStorage.setItem("mood", id);
  ui.search.value = "";
  if (id === FAVORITES) {
    renderList(favorites, "Пока пусто. Нажми ♡ у играющей станции.");
    return;
  }
  const req = ++requestId;
  renderList([], "Загружаю станции…");
  try {
    const stations = await invoke("stations", { mood: id });
    if (req === requestId) renderList(stations, "Станций не нашлось");
  } catch (e) {
    if (req === requestId) renderList([], String(e));
  }
}

let searchTimer = null;
function onSearchInput() {
  clearTimeout(searchTimer);
  const q = ui.search.value.trim();
  if (!q) {
    if (currentView === null) showMood(FAVORITES);
    else showMood(currentView);
    return;
  }
  searchTimer = setTimeout(async () => {
    setActiveTab(null);
    const req = ++requestId;
    renderList([], "Ищу…");
    try {
      const stations = await invoke("search", { query: q });
      if (req === requestId) renderList(stations, "Ничего не нашлось");
    } catch (e) {
      if (req === requestId) renderList([], String(e));
    }
  }, 350);
}

async function playStation(station) {
  lastStation = station;
  await invoke("play", { station });
}

// ---- Focus: pomodoro and sleep timer ----

const PHASE_LABELS = {
  idle: "Готов к фокусу",
  focus: "Фокус",
  short_break: "Перерыв",
  long_break: "Длинный перерыв",
};
const SLEEP_CHOICES = [0, 15, 30, 45, 60, 90];

const focusUi = {
  badge: $("focus-badge"),
  phase: $("phase"),
  clock: $("clock"),
  rounds: $("rounds"),
  toggle: $("focus-toggle"),
  skip: $("focus-skip"),
  reset: $("focus-reset"),
  cfg: { focus_min: $("cfg-focus"), short_break_min: $("cfg-short"), long_break_min: $("cfg-long"), long_break_every: $("cfg-every") },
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

  focusUi.phase.textContent = PHASE_LABELS[state.phase] + (!idle && !state.running ? " · пауза" : "");
  focusUi.phase.classList.toggle("focus", state.phase === "focus");
  focusUi.phase.classList.toggle("break", isBreak);
  focusUi.clock.textContent = clock(state.remaining_secs);
  focusUi.clock.classList.toggle("paused", !idle && !state.running);
  focusUi.toggle.textContent = idle ? "Старт" : state.running ? "Пауза" : "Продолжить";
  focusUi.skip.disabled = idle;
  focusUi.badge.hidden = idle;
  focusUi.badge.textContent = idle ? "" : clock(state.remaining_secs);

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
  focusUi.sleepLeft.textContent = left == null ? "" : `выключу через ${clock(left)}`;
  for (const b of focusUi.sleepChips.children) b.classList.toggle("active", Number(b.dataset.min) === sleepChoice);
}

function setupFocus() {
  for (const min of SLEEP_CHOICES) {
    const b = document.createElement("button");
    b.dataset.min = min;
    b.textContent = min ? String(min) : "Выкл";
    b.title = min ? `Выключить через ${min} мин` : "Без таймера сна";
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

// ---- Ambient mixer ----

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
    const name = document.createElement("span");
    name.textContent = sound.label;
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

// ---- View switching ----

// The popover is rebuilt on every open; these keep it where the user left it.
function showView(name) {
  localStorage.setItem("view", name);
  for (const b of $("tabs").children) b.classList.toggle("active", b.dataset.view === name);
  for (const v of ["radio", "focus", "ambient"]) $(`view-${v}`).hidden = v !== name;
}

async function init() {
  const moods = await invoke("moods");
  const tabs = [{ id: FAVORITES, label: "Избранное" }, ...moods];
  for (const m of tabs) {
    const b = document.createElement("button");
    b.dataset.id = m.id;
    b.textContent = m.label;
    b.addEventListener("click", () => showMood(m.id));
    ui.moods.append(b);
  }

  const settings = await invoke("settings");
  favorites = settings.favorites;
  lastStation = settings.last_station;
  ui.volume.value = Math.round(settings.volume * 100);
  ui.showTitle.checked = settings.show_title;

  for (const b of $("tabs").children) b.addEventListener("click", () => showView(b.dataset.view));
  setupFocus();
  renderFocus(await invoke("focus_state"));
  await listen("focus-state", (event) => renderFocus(event.payload));
  await setupAmbient(settings);

  player = await invoke("player_state");
  await listen("player-state", (event) => {
    player = event.payload;
    if (player.station) lastStation = player.station;
    renderNow();
  });

  ui.play.addEventListener("click", () => invoke("toggle"));
  ui.volume.addEventListener("input", () => invoke("set_volume", { volume: ui.volume.value / 100 }));
  ui.fav.addEventListener("click", async () => {
    const st = player.station || lastStation;
    if (!st) return;
    favorites = await invoke("toggle_favorite", { station: st });
    if (currentView === FAVORITES) renderList(favorites, "Пока пусто. Нажми ♡ у играющей станции.");
    renderNow();
  });
  ui.search.addEventListener("input", onSearchInput);
  ui.showTitle.addEventListener("change", () => invoke("set_show_title", { show: ui.showTitle.checked }));
  ui.quit.addEventListener("click", () => invoke("quit"));
  document.addEventListener("keydown", (e) => {
    // Inputs and buttons handle space themselves.
    if (e.key === " " && !["INPUT", "BUTTON"].includes(document.activeElement.tagName)) {
      e.preventDefault();
      invoke("toggle");
    }
  });

  showView(localStorage.getItem("view") || "radio");
  const savedMood = localStorage.getItem("mood");
  const known = savedMood === FAVORITES || moods.some((m) => m.id === savedMood);
  showMood(known ? savedMood : favorites.length ? FAVORITES : moods[0].id);
}

init().catch((e) => {
  ui.track.textContent = "Ошибка запуска";
  ui.station.textContent = String(e);
});
