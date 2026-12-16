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
    if (e.key === " " && document.activeElement !== ui.search) {
      e.preventDefault();
      invoke("toggle");
    }
  });

  showMood(favorites.length ? FAVORITES : moods[0].id);
}

init().catch((e) => {
  ui.track.textContent = "Ошибка запуска";
  ui.station.textContent = String(e);
});
