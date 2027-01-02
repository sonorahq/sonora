/* Sonora web: the desktop app's shell and screens, wired to the headless session. The server is
   the one authority for what plays; this page renders whole snapshots, sends intents, and keeps
   one <audio> element alive so iOS keeps playing when the screen locks. All text comes from the
   server's Fluent strings; no markup is ever built from data. */

const STRINGS = {};
const VOLUME_KEY = 'sonora-volume';
const TOKEN_KEY = 'sonora-token';
const SINK_KEY = 'sonora-sink';
const NOW_PANEL_KEY = 'sonora-now-panel';
const DEFAULT_SETTINGS = {
  language: 'system',
  theme: 'system',
  font: 'system',
  rounding: 'rounded',
  density: 'regular',
  background_opacity: 60,
  background_blur: 0,
  sidebar_order: [],
  sidebar_hidden: [],
  sidebar_pins: true,
};
const SIDEBAR_DEFAULT = [
  'home',
  'search',
  'recents',
  'radio',
  'picks',
  'releases',
  'sources',
  'songs',
  'folders',
  'albums',
  'artists',
  'playlists',
  'pins',
  'account',
  'settings',
];
const SIDEBAR_GROUPS = {
  main: ['home', 'search', 'recents', 'radio', 'picks', 'releases', 'sources'],
  library: ['songs', 'folders', 'albums', 'artists', 'playlists', 'pins'],
  app: ['account', 'settings'],
};
const SIDEBAR_LABELS = {
  home: 'web-home',
  search: 'web-search',
  recents: 'web-recents',
  radio: 'web-radio',
  picks: 'web-editors-picks',
  releases: 'web-releases',
  sources: 'web-sources',
  songs: 'web-songs',
  folders: 'web-folders',
  albums: 'web-albums',
  artists: 'web-artists',
  playlists: 'web-playlists',
  pins: 'web-pinned',
  account: 'web-account',
  settings: 'web-settings',
};
let activeLocale = navigator.language || 'en-US';
const LIST_PREFS_KEY = 'sonora-list-prefs';
const CLIENT_ID = (() => {
  if (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function') {
    return crypto.randomUUID();
  }
  return `client-${Date.now().toString(36)}-${Math.random().toString(36).slice(2)}-${Math.random().toString(36).slice(2)}`;
})();

const state = {
  tracks: [],
  trackById: new Map(),
  albums: [],
  albumById: new Map(),
  albumTracksById: new Map(),
  artists: [],
  artistById: new Map(),
  artistTracksById: new Map(),
  pins: [],
  pinSet: new Set(),
  history: [],
  playlists: [],
  playlistById: new Map(),
  sources: [],
  clients: [],
  session: null,
  lastSeekId: 0,
  audioOutputs: [],
  audioSinkId: localStorage.getItem(SINK_KEY) || '',
  sheetRefresh: null,
  searchFilter: 'all',
  searchQuery: '',
  searchSuggestionsOpen: false,
  searchTimer: null,
  searchRemote: {
    query: '',
    loading: false,
    loaded: false,
    error: false,
    request: 0,
    tracks: [],
    albums: [],
    artists: [],
    playlists: [],
  },
  snapshot: null,
  events: null,
  pending: null,
  pendingSeekMs: 0,
  holdAudio: false,
  applied: { generation: -1, id: null, owner: null },
  dialogSubmit: null,
  lastCurrentId: null,
  lastGeneration: null,
  queueOpen: false,
  navOpen: false,
  nowOpen: false,
  nowCloseTimer: 0,
  needsGesture: false,
  nowPanel: ['queue', 'lyrics'].includes(localStorage.getItem(NOW_PANEL_KEY))
    ? localStorage.getItem(NOW_PANEL_KEY)
    : 'artwork',
  masterVolume: loadVolume(),
  settings: { ...DEFAULT_SETTINGS },
  background: null,
  lyrics: {
    trackId: null,
    status: 'idle',
    sheets: [],
    selected: 0,
    request: 0,
  },
  songDetail: {
    trackId: null,
    loading: false,
    data: null,
    error: false,
  },
  homeFeed: {
    loading: false,
    data: null,
    error: false,
  },
  albumDetail: {
    albumId: null,
    loading: false,
    error: false,
  },
  playlistDetail: {
    playlistId: null,
    loading: false,
    error: false,
  },
  features: {
    editors_picks: false,
    new_releases: false,
    playlist_edits: false,
    saves: false,
    folders: false,
    folder_edits: false,
    search: false,
  },
  playlistFolders: {
    loading: false,
    loaded: false,
    error: false,
    entries: [],
    request: 0,
  },
  localRoot: '',
  equalizer: {
    enabled: false,
    preamp_db: 0,
    bands: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    profiles: [],
  },
  equalizerTimer: null,
  playbackSettings: { normalisation: false, gapless: true, crossfade_ms: 0 },
  fadeStart: 0,
  scrobbleServices: [],
  desktopSettings: { discord_presence: false, discord_show_paused: false, discord_show_album: true },
  connectDevices: [],
  offlineTracks: new Set(),
  storage: {
    root: '',
    local_tracks: 0,
    library_bytes: 0,
    covers_bytes: 0,
    state_path: '',
    state_bytes: 0,
  },
  folderPicker: {
    path: '',
    parent: null,
    root: '',
    folders: [],
    loading: false,
    error: false,
    request: 0,
  },
  picksPage: {
    loading: false,
    data: null,
    error: false,
  },
  releasesPage: {
    loading: false,
    data: null,
    error: false,
  },
  releaseFilter: 'all',
  radioStations: {
    loading: false,
    loaded: false,
    error: false,
    stations: [],
  },
  genreList: {
    loading: false,
    loaded: false,
    error: false,
    genres: [],
  },
  genrePage: {
    id: null,
    loading: false,
    data: null,
    error: false,
  },
  folderPage: {
    path: null,
    loading: false,
    data: null,
    error: false,
  },
  account: null,
  userPage: {
    id: null,
    loading: false,
    data: null,
    error: false,
  },
  selection: new Set(),
  dragPayload: null,
  lastSelectedTrackId: null,
  listPrefs: (() => {
    try {
      const parsed = JSON.parse(localStorage.getItem(LIST_PREFS_KEY) || '{}');
      return parsed && typeof parsed === 'object' ? parsed : {};
    } catch (error) {
      return {};
    }
  })(),
};

function listPref(key) {
  if (!state.listPrefs[key]) {
    state.listPrefs[key] = {
      query: '',
      sort: 'default',
      dir: 'asc',
      favorites: false,
      explicit: false,
    };
  }
  return state.listPrefs[key];
}

function setListPref(key, patch) {
  state.listPrefs[key] = { ...listPref(key), ...patch };
  try {
    localStorage.setItem(LIST_PREFS_KEY, JSON.stringify(state.listPrefs));
  } catch (error) {
    /* list preferences stay in memory when storage is unavailable */
  }
}

function listIsFiltered(key) {
  const pref = listPref(key);
  return Boolean(
    pref.query.trim() || pref.sort !== 'default' || pref.favorites || pref.explicit,
  );
}

function rerenderList(key, control) {
  const scroll = viewNode.scrollTop;
  renderView();
  viewNode.scrollTop = scroll;
  requestAnimationFrame(() => {
    const node = [...document.querySelectorAll(`[data-list-control="${control}"]`)].find(
      (candidate) => candidate.dataset.listKey === key,
    );
    if (!node) {
      return;
    }
    node.focus();
    if (node.tagName === 'INPUT' && node.type === 'search') {
      const length = node.value.length;
      try {
        node.setSelectionRange(length, length);
      } catch (error) {
        /* some browsers refuse selection on search inputs */
      }
    }
  });
}

function listToolbar(key, sortOptions, options = {}) {
  const pref = listPref(key);
  const wrap = el('div', 'list-toolbar');
  const search = el('label', 'list-search');
  search.append(icon('search'));
  const input = el('input');
  input.type = 'search';
  input.value = pref.query;
  input.placeholder = t('web-list-search-placeholder');
  input.setAttribute('aria-label', t('web-list-search-placeholder'));
  input.dataset.listKey = key;
  input.dataset.listControl = 'query';
  input.addEventListener('input', () => {
    setListPref(key, { query: input.value });
    rerenderList(key, 'query');
  });
  search.append(input);
  wrap.append(search);
  if (sortOptions.length > 0) {
    const select = el('select');
    select.dataset.listKey = key;
    select.dataset.listControl = 'sort';
    select.setAttribute('aria-label', t('web-sort-default'));
    select.setAttribute('title', t('web-sort-default'));
    for (const option of sortOptions) {
      const node = el('option', null, t(option.labelKey));
      node.value = option.value;
      select.append(node);
    }
    select.value = pref.sort;
    select.addEventListener('change', () => {
      setListPref(key, { sort: select.value });
      rerenderList(key, 'sort');
    });
    wrap.append(select);
    const direction = el('button', 'action-button');
    direction.type = 'button';
    direction.textContent = pref.dir === 'asc' ? '↑' : '↓';
    const directionLabel = t(pref.dir === 'asc' ? 'web-sort-asc' : 'web-sort-desc');
    direction.setAttribute('aria-label', directionLabel);
    direction.setAttribute('title', directionLabel);
    direction.disabled = pref.sort === 'default';
    direction.dataset.listKey = key;
    direction.dataset.listControl = 'dir';
    direction.addEventListener('click', () => {
      setListPref(key, { dir: pref.dir === 'asc' ? 'desc' : 'asc' });
      rerenderList(key, 'dir');
    });
    wrap.append(direction);
  }
  if (options.favorites !== false) {
    const favoriteLabel = el('label', 'list-check');
    const favorite = el('input');
    favorite.type = 'checkbox';
    favorite.checked = pref.favorites;
    favorite.dataset.listKey = key;
    favorite.dataset.listControl = 'favorites';
    favorite.addEventListener('change', () => {
      setListPref(key, { favorites: favorite.checked });
      rerenderList(key, 'favorites');
    });
    favoriteLabel.append(favorite, el('span', null, t('web-filter-favorites')));
    wrap.append(favoriteLabel);
  }
  if (options.explicit) {
    const explicitLabel = el('label', 'list-check');
    const explicit = el('input');
    explicit.type = 'checkbox';
    explicit.checked = pref.explicit;
    explicit.dataset.listKey = key;
    explicit.dataset.listControl = 'explicit';
    explicit.addEventListener('change', () => {
      setListPref(key, { explicit: explicit.checked });
      rerenderList(key, 'explicit');
    });
    explicitLabel.append(explicit, el('span', null, t('web-filter-hide-explicit')));
    wrap.append(explicitLabel);
  }
  if (listIsFiltered(key)) {
    const reset = el('button', 'list-reset');
    reset.type = 'button';
    reset.textContent = t('web-filter-reset');
    reset.dataset.listKey = key;
    reset.dataset.listControl = 'reset';
    reset.addEventListener('click', () => {
      state.listPrefs[key] = {
        query: '',
        sort: 'default',
        dir: 'asc',
        favorites: false,
        explicit: false,
      };
      try {
        localStorage.setItem(LIST_PREFS_KEY, JSON.stringify(state.listPrefs));
      } catch (error) {
        /* ignore unavailable storage */
      }
      rerenderList(key, 'reset');
    });
    wrap.append(reset);
  }
  return wrap;
}

function filterAndSort(key, items, accessors) {
  const pref = listPref(key);
  const query = pref.query.trim().toLowerCase();
  const out = items.filter((item) => {
    if (pref.favorites && accessors.favorite && !accessors.favorite(item)) {
      return false;
    }
    if (pref.explicit && accessors.explicit && accessors.explicit(item)) {
      return false;
    }
    if (query) {
      const text = String(accessors.search ? accessors.search(item) : '').toLowerCase();
      if (!text.includes(query)) {
        return false;
      }
    }
    return true;
  });
  if (pref.sort !== 'default' && accessors.sort) {
    out.sort((one, other) => {
      const a = accessors.sort(one, pref.sort);
      const b = accessors.sort(other, pref.sort);
      const compared =
        typeof a === 'number' && typeof b === 'number'
          ? a - b
          : String(a ?? '').localeCompare(String(b ?? ''), undefined, {
              sensitivity: 'base',
            });
      return pref.dir === 'desc' ? -compared : compared;
    });
  }
  return out;
}

function trackListAccessors() {
  return {
    search: (track) => `${track.title} ${track.artists} ${track.album}`,
    favorite: (track) => isPinned('track', track.id),
    explicit: (track) => Boolean(track.explicit),
    sort: (track, field) => {
      if (field === 'title') {
        return track.title;
      }
      if (field === 'artist') {
        return track.artists;
      }
      if (field === 'album') {
        return track.album;
      }
      if (field === 'duration') {
        return track.duration_ms;
      }
      if (field === 'year') {
        return track.year || 0;
      }
      return '';
    },
  };
}

const TRACK_SORT_OPTIONS = [
  { value: 'default', labelKey: 'web-sort-default' },
  { value: 'title', labelKey: 'web-sort-title' },
  { value: 'artist', labelKey: 'web-sort-artist' },
  { value: 'album', labelKey: 'web-sort-album' },
  { value: 'duration', labelKey: 'web-sort-duration' },
  { value: 'year', labelKey: 'web-sort-year' },
];

const $ = (id) => document.getElementById(id);
const player = $('player');
const appNode = $('app');
const viewNode = $('view');

function el(tag, className, text) {
  const node = document.createElement(tag);
  if (className) {
    node.className = className;
  }
  if (text !== undefined) {
    node.textContent = text;
  }
  return node;
}

function icon(name) {
  return el('span', `icon icon-${name}`);
}

function t(key) {
  return STRINGS[key] || key;
}

function loadVolume() {
  const stored = Number(localStorage.getItem(VOLUME_KEY));
  return Number.isFinite(stored) && stored >= 0 && stored <= 1 ? stored : 1;
}

function accessToken() {
  return localStorage.getItem(TOKEN_KEY) || '';
}

function apiHeaders() {
  const headers = { 'x-sonora-client': CLIENT_ID };
  const token = accessToken();
  if (token) {
    headers.authorization = `Bearer ${token}`;
  }
  return headers;
}

function ownsPlayback(snapshot) {
  return Boolean(snapshot) && (!snapshot.owner || snapshot.owner === CLIENT_ID);
}

function detectDevice() {
  const ua = navigator.userAgent || '';
  let browser = 'Browser';
  if (/EdgiOS|Edg\//.test(ua)) {
    browser = 'Edge';
  } else if (/CriOS|Chrome\//.test(ua)) {
    browser = 'Chrome';
  } else if (/FxiOS|Firefox\//.test(ua)) {
    browser = 'Firefox';
  } else if (/Safari\//.test(ua)) {
    browser = 'Safari';
  }
  let suffix = '';
  let kind = 'desktop';
  if (/iPhone/.test(ua)) {
    suffix = 'iPhone';
    kind = 'phone';
  } else if (/iPad/.test(ua) || (/Macintosh/.test(ua) && navigator.maxTouchPoints > 1)) {
    suffix = 'iPad';
    kind = 'tablet';
  } else if (/Android/.test(ua)) {
    kind = /Mobile/.test(ua) ? 'phone' : 'tablet';
    suffix = kind === 'phone' ? 'Android phone' : 'Android tablet';
  } else if (/Mac/.test(ua)) {
    suffix = 'Mac';
  } else if (/Windows/.test(ua)) {
    suffix = 'Windows';
  } else if (/Linux/.test(ua)) {
    suffix = 'Linux';
  }
  return { name: suffix ? `${browser} · ${suffix}` : browser, kind };
}

const DEVICE = detectDevice();
let clientTimer = 0;

function api(path, options = {}) {
  return fetch(path, {
    ...options,
    headers: { ...apiHeaders(), ...(options.headers || {}) },
  });
}

let toastTimer = 0;
function toast(key) {
  const node = $('toast');
  node.textContent = t(key);
  node.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => {
    node.hidden = true;
  }, 3200);
}

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

/* ---- strings ---- */

function applyStrings() {
  for (const node of document.querySelectorAll('[data-i18n]')) {
    node.textContent = t(node.dataset.i18n);
  }
  for (const node of document.querySelectorAll('[data-i18n-aria]')) {
    const value = t(node.dataset.i18nAria);
    node.setAttribute('aria-label', value);
    node.setAttribute('title', value);
  }
  document.querySelectorAll('[data-seek]').forEach((input) => {
    input.setAttribute('aria-label', t('web-seek'));
    input.setAttribute('title', t('web-seek'));
  });
  renderVolume();
  renderSnapshotControls();
  updateNavFeatures();
}

function sidebarOrder() {
  const saved = Array.isArray(state.settings.sidebar_order) ? state.settings.sidebar_order : [];
  const seen = new Set();
  const order = [];
  for (const id of [...saved, ...SIDEBAR_DEFAULT]) {
    if (SIDEBAR_DEFAULT.includes(id) && !seen.has(id)) {
      seen.add(id);
      order.push(id);
    }
  }
  return order;
}

function sidebarHidden() {
  return new Set(
    (Array.isArray(state.settings.sidebar_hidden) ? state.settings.sidebar_hidden : []).filter(
      (id) => SIDEBAR_DEFAULT.includes(id),
    ),
  );
}

function sidebarAllowed(route) {
  if (route === 'picks') {
    return Boolean(state.features.editors_picks);
  }
  if (route === 'releases') {
    return Boolean(state.features.new_releases);
  }
  if (route === 'account') {
    return Boolean(state.account && state.features.account_page && state.account.page);
  }
  return true;
}

function applySidebarLayout() {
  const nav = document.querySelector('.sidebar .nav');
  if (!nav) {
    return;
  }
  const order = sidebarOrder();
  const orderIndex = new Map(order.map((id, index) => [id, index]));
  const hidden = sidebarHidden();
  const headingLibrary = $('nav-heading-library');
  const headingApp = $('nav-heading-app');
  const rows = [...nav.querySelectorAll('.nav-row[data-route]')];
  const visible = (route) => sidebarAllowed(route) && !hidden.has(route);
  const sorted = rows
    .slice()
    .sort(
      (one, other) =>
        (orderIndex.get(one.dataset.route) ?? SIDEBAR_DEFAULT.length) -
        (orderIndex.get(other.dataset.route) ?? SIDEBAR_DEFAULT.length),
    );
  for (const row of sorted) {
    const route = row.dataset.route;
    row.hidden = !visible(route);
    if (SIDEBAR_GROUPS.main.includes(route)) {
      nav.insertBefore(row, headingLibrary || headingApp || null);
    } else if (SIDEBAR_GROUPS.library.includes(route)) {
      nav.insertBefore(row, headingApp || null);
    } else {
      nav.append(row);
    }
  }
  if (headingLibrary) {
    headingLibrary.hidden = !SIDEBAR_GROUPS.library.some((route) => visible(route));
  }
  if (headingApp) {
    headingApp.hidden = !SIDEBAR_GROUPS.app.some((route) => visible(route));
  }
  const account = $('nav-account');
  if (account && sidebarAllowed('account')) {
    const name = state.account.name || t('web-account');
    const label = account.querySelector('.label');
    if (label) {
      label.textContent = name;
    }
    account.setAttribute('aria-label', name);
    account.setAttribute('title', name);
  }
  const pinsSection = document.querySelector('.sidebar .pins');
  if (pinsSection) {
    pinsSection.hidden = state.settings.sidebar_pins === false;
  }
}

function updateNavFeatures() {
  applySidebarLayout();
}

async function loadStrings(locale = navigator.language || 'en-US') {
  activeLocale = locale;
  try {
    const res = await fetch(`/api/strings?locale=${encodeURIComponent(locale)}`);
    if (res.ok) {
      Object.assign(STRINGS, await res.json());
    }
  } catch (error) {
    /* The markup already carries its English text. */
  }
  const base = String(locale).split('-')[0].toLowerCase() || 'en';
  document.documentElement.lang = base;
  document.documentElement.dir = base === 'fa' ? 'rtl' : 'ltr';
  applyStrings();
  if (viewNode.childElementCount === 0) {
    viewNode.append(pageNode(null, [emptyNode('web-connecting')]));
  }
}

function settingsLocale() {
  if (state.settings.language === 'system') {
    return navigator.language || 'en-US';
  }
  return state.settings.language;
}

function applyWallpaper() {
  const root = document.documentElement;
  const layer = $('wallpaper');
  if (layer) {
    layer.style.backgroundImage = state.background ? `url("${state.background}")` : '';
  }
  if (state.background) {
    root.dataset.wallpaper = 'true';
  } else {
    root.removeAttribute('data-wallpaper');
  }
  root.style.setProperty(
    '--wallpaper-opacity',
    String(Number(state.settings.background_opacity) / 100),
  );
  root.style.setProperty(
    '--wallpaper-blur',
    `${Number(state.settings.background_blur) || 0}px`,
  );
}

function applySettings() {
  const root = document.documentElement;
  const settings = state.settings;
  const dark =
    window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)').matches;
  root.dataset.theme =
    settings.theme === 'system' ? (dark ? 'dark' : 'light') : settings.theme;
  root.dataset.font = settings.font;
  root.dataset.rounding = settings.rounding;
  root.dataset.density = settings.density;
  applyWallpaper();
}

async function applySettingsLanguage(rerender = true) {
  const locale = settingsLocale();
  if (locale.toLowerCase() !== activeLocale.toLowerCase()) {
    await loadStrings(locale);
    if (rerender && viewNode.childElementCount > 0) {
      renderView();
    }
    if (state.sheetRefresh && !$('sheet-layer').hidden) {
      state.sheetRefresh();
    }
  } else {
    applyStrings();
  }
}

async function loadSettings() {
  try {
    const [res, background, equalizerRes, playbackRes, storageRes, scrobbleRes, desktopRes] = await Promise.all([
      api('/api/settings'),
      api('/api/settings/background'),
      api('/api/equalizer'),
      api('/api/playback-settings'),
      api('/api/storage'),
      api('/api/scrobble'),
      api('/api/desktop-settings'),
    ]);
    if (desktopRes && desktopRes.ok) {
      state.desktopSettings = { ...state.desktopSettings, ...(await desktopRes.json()) };
    }
    if (scrobbleRes && scrobbleRes.ok) {
      state.scrobbleServices = (await scrobbleRes.json()).services || [];
    }
    if (storageRes && storageRes.ok) {
      state.storage = { ...state.storage, ...(await storageRes.json()) };
    }
    if (playbackRes && playbackRes.ok) {
      state.playbackSettings = {
        ...state.playbackSettings,
        ...(await playbackRes.json()),
      };
    }
    if (equalizerRes && equalizerRes.ok) {
      state.equalizer = {
        ...state.equalizer,
        ...(await equalizerRes.json()),
      };
    }
    if (res.status === 401) {
      showToken();
      return false;
    }
    if (background.ok) {
      state.background = (await background.json()).data || null;
    }
    if (res.ok) {
      state.settings = { ...DEFAULT_SETTINGS, ...(await res.json()) };
      applySettings();
      await applySettingsLanguage(false);
    }
  } catch (error) {
    /* loadLibrary reports the connection problem */
  }
  return true;
}

async function saveBackground(data) {
  try {
    const res = await api('/api/settings/background', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ data }),
    });
    if (res.status === 401) {
      showToken();
      return false;
    }
    if (!res.ok) {
      toast('web-error');
      return false;
    }
    state.background = (await res.json()).data || null;
    applyWallpaper();
    if (parseRoute().name === 'settings') {
      renderView();
    }
    return true;
  } catch (error) {
    toast('web-offline');
    return false;
  }
}

function chooseBackgroundFile(file) {
  if (!file) {
    return;
  }
  if (!file.type || !file.type.startsWith('image/')) {
    toast('web-error');
    return;
  }
  if (file.size > 3_200_000) {
    toast('web-wallpaper-too-large');
    return;
  }
  const reader = new FileReader();
  reader.onload = () => {
    saveBackground(String(reader.result || ''));
  };
  reader.onerror = () => toast('web-error');
  reader.readAsDataURL(file);
}

async function saveSettings(patch) {
  state.settings = { ...state.settings, ...patch };
  applySettings();
  if (['settings', 'customize'].includes(parseRoute().name)) {
    renderView();
  }
  await applySettingsLanguage(true);
  try {
    const res = await api('/api/settings', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(state.settings),
    });
    if (res.status === 401) {
      showToken();
      return;
    }
    if (!res.ok) {
      toast('web-error');
      return;
    }
    state.settings = { ...DEFAULT_SETTINGS, ...(await res.json()) };
    applySettings();
    await applySettingsLanguage(true);
    if (['settings', 'customize'].includes(parseRoute().name)) {
      renderView();
    }
  } catch (error) {
    toast('web-offline');
  }
}

/* ---- token dialog ---- */

function showToken() {
  $('token-form').hidden = false;
  $('token').focus();
}

function hideToken() {
  $('token-form').hidden = true;
}

/* ---- covers ---- */

function hashText(text) {
  let hash = 0;
  for (const ch of String(text || 'Sonora')) {
    hash = (hash * 31 + ch.codePointAt(0)) >>> 0;
  }
  return hash;
}

function coverKey(value) {
  const text = String(value || '').trim();
  return text || 'Sonora';
}

function initialFor(text) {
  const trimmed = String(text || '').trim();
  return trimmed ? [...trimmed][0].toUpperCase() : '♪';
}

function coverColor(node, key) {
  const hash = hashText(key);
  node.style.setProperty('--h1', String(hash % 360));
  node.style.setProperty('--h2', String((hash + 52) % 360));
}

function setCoverImage(cover, url) {
  const wanted = url || '';
  if ((cover.dataset.coverSrc || '') === wanted) {
    return;
  }
  cover.dataset.coverSrc = wanted;
  for (const img of cover.querySelectorAll('img')) {
    img.remove();
  }
  cover.classList.remove('has-image');
  if (!wanted) {
    return;
  }
  const img = document.createElement('img');
  img.alt = '';
  img.loading = 'lazy';
  img.decoding = 'async';
  img.addEventListener('load', () => cover.classList.add('has-image'));
  img.addEventListener('error', () => img.remove());
  img.src = wanted;
  cover.append(img);
  if (img.complete && img.naturalWidth > 0) {
    cover.classList.add('has-image');
  }
}

function coverEl(className, key, url) {
  const cover = el('span', `cover ${className}`);
  coverColor(cover, key);
  cover.append(el('span', 'cover-letter', initialFor(key)));
  setCoverImage(cover, url);
  return cover;
}

function paintCover(coverNode, letterNode, key, url) {
  coverColor(coverNode, key);
  if (letterNode) {
    letterNode.textContent = initialFor(key);
  }
  setCoverImage(coverNode, url);
}

/* ---- tracks & library ---- */

function normalizeTrack(raw) {
  return {
    id: String(raw.id ?? ''),
    title: raw.title || '',
    artists: raw.artists || '',
    artist_ids: Array.isArray(raw.artist_ids) ? raw.artist_ids.map(String) : [],
    album: raw.album || '',
    album_artist: raw.album_artist || '',
    album_id: raw.album_id ? String(raw.album_id) : null,
    track_number: Number(raw.track_number) || 0,
    disc_number: Number(raw.disc_number) || 0,
    year: raw.year == null ? null : Number(raw.year),
    release_date: raw.release_date || null,
    genres: Array.isArray(raw.genres) ? raw.genres.map(String) : [],
    duration_ms: Number(raw.duration_ms) || 0,
    playable: raw.playable !== false,
    stream: raw.stream || '',
    cover: raw.cover || null,
    explicit: Boolean(raw.explicit),
    liked: Boolean(raw.liked),
    popularity: Number(raw.popularity) || 0,
    isrc: raw.isrc || '',
    bpm: raw.bpm == null ? null : Number(raw.bpm),
    languages: Array.isArray(raw.languages) ? raw.languages.map(String) : [],
    tags: Array.isArray(raw.tags) ? raw.tags.map(String) : [],
    moods: Array.isArray(raw.moods) ? raw.moods.map(String) : [],
  };
}

function normalizeAlbum(raw) {
  return {
    id: String(raw.id ?? ''),
    name: raw.title || raw.name || '',
    artists: raw.artists || '',
    artist_ids: Array.isArray(raw.artist_ids) ? raw.artist_ids.map(String) : [],
    cover: raw.cover || null,
    year: Number(raw.year) || 0,
    release_date: raw.release_date || null,
    release_type: raw.release_type ? String(raw.release_type) : 'Album',
    track_count: Number(raw.track_count) || 0,
    saved: Boolean(raw.saved),
  };
}

function normalizeArtist(raw) {
  return {
    id: String(raw.id ?? ''),
    name: raw.name || '',
    cover: raw.cover || null,
    followed: Boolean(raw.followed),
  };
}

function normalizeHistory(raw) {
  return {
    id: String(raw.id ?? ''),
    title: raw.title || raw.name || '',
    artists: raw.artists || '',
    album: raw.album || '',
    duration_ms: Number(raw.duration_ms) || 0,
    playable: raw.playable !== false,
    cover: raw.cover || null,
    stream: '',
  };
}

function normalizePlaylist(raw) {
  return {
    id: String(raw.id ?? ''),
    name: raw.name || '',
    track_ids: Array.isArray(raw.track_ids) ? raw.track_ids.map(String) : [],
    cover: raw.cover || null,
    source: raw.source ? String(raw.source) : 'local',
    owned: raw.owned == null ? true : Boolean(raw.owned),
    public: Boolean(raw.public),
    editable: raw.editable == null ? null : Boolean(raw.editable),
  };
}

function localPlaylist(playlist) {
  return playlist.source === 'local';
}

function pinKey(kind, id) {
  return `${kind}:${id}`;
}

function isPinned(kind, id) {
  return state.pinSet.has(pinKey(kind, id));
}

function historyTrack(entry) {
  const known = state.trackById.get(entry.id);
  if (known) {
    return known;
  }
  const track = normalizeTrack({ ...entry, stream: '' });
  track.playable = false;
  return track;
}

function playlistTracks(playlist) {
  return playlist.track_ids
    .map((id) => state.trackById.get(id))
    .filter(Boolean);
}

function sortAlbumTracks(tracks) {
  tracks.sort(
    (one, other) =>
      (one.disc_number || 1) - (other.disc_number || 1) ||
      (one.track_number || 9999) - (other.track_number || 9999) ||
      one.title.localeCompare(other.title),
  );
}

function applyLibrary(data) {
  state.tracks = (data.tracks || []).map(normalizeTrack);
  state.trackById = new Map(state.tracks.map((track) => [track.id, track]));
  state.albums = (data.albums || [])
    .map(normalizeAlbum)
    .filter((album) => album.id)
    .sort(
      (one, other) =>
        one.name.localeCompare(other.name) || one.artists.localeCompare(other.artists),
    );
  state.albumById = new Map(state.albums.map((album) => [album.id, album]));
  state.artists = (data.artists || [])
    .map(normalizeArtist)
    .filter((artist) => artist.id)
    .sort((one, other) => one.name.localeCompare(other.name));
  state.artistById = new Map(state.artists.map((artist) => [artist.id, artist]));

  state.albumTracksById = new Map(state.albums.map((album) => [album.id, []]));
  for (const track of state.tracks) {
    if (track.album_id && state.albumTracksById.has(track.album_id)) {
      state.albumTracksById.get(track.album_id).push(track);
    }
  }
  for (const tracks of state.albumTracksById.values()) {
    sortAlbumTracks(tracks);
  }

  state.artistTracksById = new Map(state.artists.map((artist) => [artist.id, []]));
  for (const track of state.tracks) {
    for (const id of new Set(track.artist_ids)) {
      if (state.artistTracksById.has(id)) {
        state.artistTracksById.get(id).push(track);
      }
    }
  }

  state.pins = (data.pins || [])
    .map((pin) => ({ kind: String(pin.kind || ''), id: String(pin.id || '') }))
    .filter((pin) => pin.kind && pin.id);
  state.pinSet = new Set(state.pins.map((pin) => pinKey(pin.kind, pin.id)));
  state.history = (data.history || []).map(normalizeHistory).filter((entry) => entry.id);
  state.playlists = (data.playlists || [])
    .map(normalizePlaylist)
    .filter((playlist) => playlist.id);
  state.playlistById = new Map(state.playlists.map((playlist) => [playlist.id, playlist]));
  state.localRoot = data.local_root ? String(data.local_root) : state.localRoot;
  state.selection = new Set(
    [...state.selection].filter((id) => state.trackById.has(id)),
  );
  state.features = {
    editors_picks: Boolean(data.features && data.features.editors_picks),
    new_releases: Boolean(data.features && data.features.new_releases),
    account_page: Boolean(data.features && data.features.account_page),
    playlist_edits: Boolean(data.features && data.features.playlist_edits),
    saves: Boolean(data.features && data.features.saves),
    folders: Boolean(data.features && data.features.folders),
    folder_edits: Boolean(data.features && data.features.folder_edits),
    search: Boolean(data.features && data.features.search),
  };
  if (!state.features.search) {
    state.searchRemote = {
      query: state.searchQuery.trim(),
      loading: false,
      loaded: false,
      error: false,
      request: (state.searchRemote.request || 0) + 1,
      tracks: [],
      albums: [],
      artists: [],
      playlists: [],
    };
  }
  if (state.features.folders) {
    refreshPlaylistFolders();
  } else {
    state.playlistFolders = {
      loading: false,
      loaded: true,
      error: false,
      entries: [],
      request: (state.playlistFolders.request || 0) + 1,
    };
  }
  state.account = data.account
    ? {
        id: String(data.account.id ?? ''),
        name: data.account.name || '',
        avatar: data.account.avatar || null,
        page: Boolean(data.account.page),
      }
    : null;
  updateNavFeatures();
  state.sources = (data.sources || [])
    .map((source) => ({
      id: String(source.id ?? ''),
      connected: Boolean(source.connected),
      guest: Boolean(source.guest),
      account: source.account ? String(source.account) : null,
      tracks: Number(source.tracks) || 0,
      detail: source.detail ? String(source.detail) : '',
    }))
    .filter((source) => source.id);
}

async function loadLibrary() {
  let res;
  try {
    res = await api('/api/library');
  } catch (error) {
    toast('web-offline');
    return false;
  }
  if (res.status === 401) {
    showToken();
    return false;
  }
  if (!res.ok) {
    toast('web-error');
    return false;
  }
  applyLibrary(await res.json());
  renderPins();
  renderView();
  renderQueue();
  updateCurrentMarkers();
  updateNowUi();
  return true;
}

function formatTime(seconds) {
  if (!Number.isFinite(seconds) || seconds < 0) {
    return '0:00';
  }
  const whole = Math.floor(seconds);
  const minutes = Math.floor(whole / 60);
  const rest = whole % 60;
  return `${minutes}:${String(rest).padStart(2, '0')}`;
}

function durationLabel(track) {
  return track.duration_ms > 0 ? formatTime(track.duration_ms / 1000) : '—';
}

/* ---- pins & library actions ---- */

async function mutateLibrary(payload) {
  try {
    const res = await api('/api/library', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(payload),
    });
    if (res.status === 401) {
      showToken();
      return null;
    }
    if (!res.ok) {
      toast('web-error');
      return null;
    }
    const data = await res.json();
    const scroll = viewNode.scrollTop;
    applyLibrary(data);
    renderPins();
    renderView();
    viewNode.scrollTop = scroll;
    renderQueue();
    updateCurrentMarkers();
    updateNowUi();
    return data;
  } catch (error) {
    toast('web-offline');
    return null;
  }
}

async function setPin(kind, id, pinned) {
  return mutateLibrary({ kind: 'set_pin', target: kind, id, pinned });
}

async function postProviderAction(payload) {
  try {
    const res = await api('/api/provider/action', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(payload),
    });
    if (res.status === 401) {
      showToken();
      return null;
    }
    if (!res.ok) {
      toast('web-error');
      return null;
    }
    const data = await res.json();
    const scroll = viewNode.scrollTop;
    applyLibrary(data);
    renderPins();
    renderView();
    viewNode.scrollTop = scroll;
    renderQueue();
    updateCurrentMarkers();
    updateNowUi();
    return data;
  } catch (error) {
    toast('web-offline');
    return null;
  }
}

function providerPlaylistEditable(playlist) {
  return Boolean(
    playlist &&
      !localPlaylist(playlist) &&
      playlist.editable !== false &&
      playlist.owned !== false &&
      state.features.playlist_edits,
  );
}

function playlistHasMenu(playlist) {
  return Boolean(
    playlist &&
      (playlistEditable(playlist) ||
        (!localPlaylist(playlist) && state.features.folder_edits)),
  );
}

function normalizeOutlineEntry(raw) {
  if (!raw || !raw.type) {
    return null;
  }
  if (raw.type === 'playlist') {
    return {
      type: 'playlist',
      id: String(raw.id || ''),
      name: raw.name ? String(raw.name) : '',
    };
  }
  if (raw.type === 'folder') {
    return {
      type: 'folder',
      id: String(raw.id || ''),
      name: raw.name ? String(raw.name) : '',
      entries: (Array.isArray(raw.entries) ? raw.entries : [])
        .map(normalizeOutlineEntry)
        .filter(Boolean),
    };
  }
  return null;
}

async function refreshPlaylistFolders() {
  if (!state.features.folders) {
    return;
  }
  const request = (state.playlistFolders.request || 0) + 1;
  state.playlistFolders.request = request;
  state.playlistFolders.loading = true;
  state.playlistFolders.error = false;
  try {
    const res = await api('/api/provider/folders');
    if (request !== state.playlistFolders.request) {
      return;
    }
    if (!res.ok) {
      state.playlistFolders = { ...state.playlistFolders, loading: false, error: true };
    } else {
      const data = await res.json();
      if (request !== state.playlistFolders.request) {
        return;
      }
      state.playlistFolders = {
        loading: false,
        loaded: true,
        error: false,
        entries: (Array.isArray(data.entries) ? data.entries : [])
          .map(normalizeOutlineEntry)
          .filter(Boolean),
        request,
      };
    }
  } catch (error) {
    if (request !== state.playlistFolders.request) {
      return;
    }
    state.playlistFolders = { ...state.playlistFolders, loading: false, error: true };
  }
  const route = parseRoute();
  if (route.name === 'playlists' || route.name === 'playlist-folder') {
    const scroll = viewNode.scrollTop;
    renderView();
    viewNode.scrollTop = scroll;
  }
}

function outlineEntries() {
  return state.playlistFolders.entries || [];
}

function findOutlineFolder(id, entries = outlineEntries(), parent = null, trail = []) {
  for (const entry of entries) {
    if (!entry || entry.type !== 'folder') {
      continue;
    }
    const nextTrail = [...trail, entry];
    if (entry.id === id) {
      return { folder: entry, parent, trail: nextTrail };
    }
    const nested = findOutlineFolder(
      id,
      entry.entries || [],
      entry,
      nextTrail,
    );
    if (nested) {
      return nested;
    }
  }
  return null;
}

function flatOutlineFolders(entries = outlineEntries(), parentId = null, prefix = []) {
  const out = [];
  for (const entry of entries) {
    if (!entry || entry.type !== 'folder') {
      continue;
    }
    const trail = [...prefix, entry.name || ''];
    out.push({
      id: entry.id,
      name: entry.name || '',
      parentId,
      pathLabel: trail.filter(Boolean).join(' / ') || entry.id,
    });
    out.push(...flatOutlineFolders(entry.entries || [], entry.id, trail));
  }
  return out;
}

function folderSubtreeIds(folder, out = new Set()) {
  if (!folder) {
    return out;
  }
  out.add(folder.id);
  for (const entry of folder.entries || []) {
    if (entry && entry.type === 'folder') {
      folderSubtreeIds(entry, out);
    }
  }
  return out;
}

function collectOutlinePlaylistIds(entries, out = new Set()) {
  for (const entry of entries || []) {
    if (!entry) {
      continue;
    }
    if (entry.type === 'playlist') {
      out.add(entry.id);
    } else if (entry.type === 'folder') {
      collectOutlinePlaylistIds(entry.entries || [], out);
    }
  }
  return out;
}

function openMoveToFolderDialog(kind, id, name, excluded = new Set()) {
  const folders = flatOutlineFolders().filter((folder) => !excluded.has(folder.id));
  const items = [
    {
      label: t('web-top-level'),
      action: () => moveToProviderFolder(kind, id, null),
    },
    ...folders.map((folder) => ({
      label: folder.pathLabel,
      action: () => moveToProviderFolder(kind, id, folder.id),
    })),
  ];
  openSheet(
    kind === 'folder'
      ? t('web-move-folder-to-folder')
      : t('web-move-playlist-to-folder'),
    items,
  );
}

async function moveToProviderFolder(kind, id, folderId) {
  await postProviderAction({
    kind: 'move_to_folder',
    entry_kind: kind,
    entry_id: id,
    folder_id: folderId,
  });
}

function playlistEditable(playlist) {
  return localPlaylist(playlist) || providerPlaylistEditable(playlist);
}

async function setProviderSaved(kind, id, saved) {
  const map = {
    track: 'set_track_saved',
    album: 'set_album_saved',
    artist: 'set_artist_saved',
  };
  const action = map[kind];
  if (!action || !state.features.saves) {
    return null;
  }
  return postProviderAction({ kind: action, id, saved });
}

function pinButton(kind, id, className = 'row-pin') {
  const button = el('button', className);
  button.type = 'button';
  button.dataset.pinKind = kind;
  button.dataset.pinId = id;
  if (kind === 'track') {
    button.dataset.trackId = id;
  }
  const pinned = isPinned(kind, id);
  button.setAttribute('aria-pressed', pinned ? 'true' : 'false');
  const label = t(pinned ? 'web-unpin' : 'web-pin');
  button.setAttribute('aria-label', label);
  button.setAttribute('title', label);
  button.append(icon(pinned ? 'heart-filled' : 'heart'));
  button.addEventListener('click', (event) => {
    event.stopPropagation();
    setPin(kind, id, !isPinned(kind, id));
  });
  return button;
}

function updatePinUi() {
  document.querySelectorAll('[data-pin-kind][data-pin-id]').forEach((button) => {
    const pinned = isPinned(button.dataset.pinKind, button.dataset.pinId);
    button.setAttribute('aria-pressed', pinned ? 'true' : 'false');
    const label = t(pinned ? 'web-unpin' : 'web-pin');
    button.setAttribute('aria-label', label);
    button.setAttribute('title', label);
    button.replaceChildren(icon(pinned ? 'heart-filled' : 'heart'));
  });
  const current = state.snapshot ? state.snapshot.current : null;
  const pinned = Boolean(current && current.id && isPinned('track', current.id));
  const like = $('like-button');
  like.setAttribute('aria-pressed', pinned ? 'true' : 'false');
  const label = t(pinned ? 'web-unpin' : 'web-pin');
  like.setAttribute('aria-label', label);
  like.setAttribute('title', label);
  $('like-icon').className = `icon ${pinned ? 'icon-heart-filled' : 'icon-heart'}`;
}

function describePin(pin) {
  if (pin.kind === 'track') {
    const track = state.trackById.get(pin.id);
    if (!track) {
      return null;
    }
    return {
      title: track.title,
      sub: track.artists || track.album || t('web-library'),
      cover: track.cover,
      coverClass: 'cover-row',
      open: () => playFromList(null, track.id),
    };
  }
  if (pin.kind === 'album') {
    const album = state.albumById.get(pin.id);
    if (!album) {
      return null;
    }
    return {
      title: album.name,
      sub: album.artists || t('web-album-label'),
      cover: album.cover,
      coverClass: 'cover-row',
      open: () => navigate(`#/album/${encodeURIComponent(album.id)}`),
    };
  }
  if (pin.kind === 'artist') {
    const artist = state.artistById.get(pin.id);
    if (!artist) {
      return null;
    }
    return {
      title: artist.name,
      sub: t('web-artist-label'),
      cover: artist.cover,
      coverClass: 'cover-row cover-avatar',
      open: () => navigate(`#/artist/${encodeURIComponent(artist.id)}`),
    };
  }
  if (pin.kind === 'playlist') {
    const playlist = state.playlistById.get(pin.id);
    if (!playlist) {
      return null;
    }
    return {
      title: playlist.name,
      sub: t('web-playlist-label'),
      cover: playlist.cover,
      coverClass: 'cover-row',
      open: () => navigate(`#/playlist/${encodeURIComponent(playlist.id)}`),
    };
  }
  return null;
}

function pinRow(pin) {
  const item = describePin(pin);
  if (!item) {
    return null;
  }
  const row = el('div', 'pin-row');
  const open = el('button', 'pin-open');
  open.type = 'button';
  open.append(coverEl(item.coverClass, coverKey(item.title), item.cover));
  const meta = el('span', 'pin-meta');
  meta.append(el('span', 'pin-title', item.title), el('span', 'pin-sub', item.sub));
  open.append(meta);
  open.addEventListener('click', item.open);
  row.append(open, pinButton(pin.kind, pin.id, 'row-pin'));
  return row;
}

function renderPins() {
  const list = $('pins-list');
  list.replaceChildren();
  for (const pin of state.pins) {
    const row = pinRow(pin);
    if (row) {
      list.append(row);
    }
  }
  $('pins-empty').hidden = list.childElementCount > 0;
  updatePinUi();
}

function renderPinsPage() {
  const page = el('div', 'page');
  page.append(el('h1', 'page-title', t('web-pinned')));
  if (state.pins.length === 0) {
    page.append(emptyNode('web-pinned-empty'));
    return page;
  }
  const key = 'pins';
  page.append(
    listToolbar(
      key,
      [
        { value: 'default', labelKey: 'web-sort-default' },
        { value: 'title', labelKey: 'web-sort-title' },
      ],
      { favorites: false },
    ),
  );
  const pins = filterAndSort(key, state.pins, {
    search: (pin) => {
      const item = describePin(pin);
      return item ? `${item.title} ${item.sub}` : '';
    },
    sort: (pin, field) => {
      const item = describePin(pin);
      return field === 'title' && item ? item.title : '';
    },
  });
  if (pins.length === 0) {
    page.append(emptyNode('web-no-results'));
    updatePinUi();
    return page;
  }
  const groups = [
    ['track', 'web-songs'],
    ['album', 'web-albums'],
    ['artist', 'web-artists'],
    ['playlist', 'web-playlists'],
  ];
  let shown = 0;
  for (const [kind, labelKey] of groups) {
    const ofKind = pins.filter((pin) => pin.kind === kind);
    const rows = ofKind.map(pinRow).filter(Boolean);
    if (rows.length === 0) {
      continue;
    }
    const list = el('div', 'pin-list pin-page-list');
    list.append(...rows);
    page.append(section(labelKey, [list]));
    shown += rows.length;
  }
  if (shown === 0) {
    page.append(emptyNode('web-pinned-empty'));
  }
  updatePinUi();
  return page;
}

/* ---- action sheets & dialogs ---- */

function paintSheet(title, items, focusFirst) {
  $('sheet-title').textContent = title;
  const body = $('sheet-body');
  body.replaceChildren();
  for (const item of items) {
    if (!item) {
      continue;
    }
    if (item.heading) {
      body.append(el('h3', 'sheet-heading', item.heading));
      continue;
    }
    if (item.note) {
      body.append(el('p', 'sheet-note', item.note));
      continue;
    }
    const button = el('button', `sheet-item${item.danger ? ' danger' : ''}`);
    button.type = 'button';
    button.disabled = Boolean(item.disabled);
    if (item.icon) {
      button.append(icon(item.icon));
    }
    button.append(el('span', 'sheet-item-label', item.label));
    if (item.detail) {
      button.append(el('span', 'sheet-item-detail', item.detail));
    }
    button.addEventListener('click', () => {
      if (!item.keepSheet) {
        closeSheet();
      }
      item.action();
    });
    body.append(button);
  }
  $('sheet-layer').hidden = false;
  if (focusFirst) {
    requestAnimationFrame(() => {
      const first = body.querySelector('button:not(:disabled)');
      if (first) {
        first.focus();
      }
    });
  }
}

function openSheet(title, items) {
  state.sheetRefresh = null;
  paintSheet(title, items, true);
}

function openDynamicSheet(title, build) {
  state.sheetRefresh = () => paintSheet(title, build(), false);
  state.sheetRefresh();
}

function closeSheet() {
  state.sheetRefresh = null;
  $('sheet-layer').hidden = true;
}

function openDialog({ title, message, inputLabel, value, confirmLabel, danger, onSubmit }) {
  $('dialog-title').textContent = title;
  const messageNode = $('dialog-message');
  messageNode.textContent = message || '';
  messageNode.hidden = !message;
  const extra = $('dialog-extra');
  if (extra) {
    extra.replaceChildren();
    extra.hidden = true;
  }
  const labelNode = $('dialog-label');
  const input = $('dialog-input');
  if (inputLabel) {
    labelNode.textContent = inputLabel;
    labelNode.hidden = false;
    input.hidden = false;
    input.value = value || '';
  } else {
    labelNode.hidden = true;
    input.hidden = true;
    input.value = '';
  }
  const confirm = $('dialog-confirm');
  confirm.textContent = confirmLabel;
  confirm.classList.toggle('danger', Boolean(danger));
  $('dialog-cancel').textContent = t('web-cancel');
  state.dialogSubmit = onSubmit;
  $('dialog-layer').hidden = false;
  requestAnimationFrame(() => {
    if (inputLabel) {
      input.focus();
      input.select();
    } else {
      confirm.focus();
    }
  });
}

function closeDialog() {
  $('dialog-layer').hidden = true;
  state.dialogSubmit = null;
}

function openTrackMenu(track, context = {}) {
  const items = [];
  if (context.playlist) {
    const { playlist, index } = context;
    const total = playlist.track_ids.length;
    items.push({
      label: t('web-move-up'),
      disabled: index <= 0,
      action: () => movePlaylistTrack(playlist.id, index, index - 1),
    });
    items.push({
      label: t('web-move-down'),
      disabled: index >= total - 1,
      action: () => movePlaylistTrack(playlist.id, index, index + 1),
    });
    items.push({
      label: t('web-remove-from-playlist'),
      danger: true,
      action: () => removePlaylistTrack(playlist.id, index),
    });
    items.push({ heading: t('web-more') });
  }
  if (track.id) {
    if (state.features.saves) {
      items.push({
        label: t(track.liked ? 'web-unlike' : 'web-like'),
        icon: track.liked ? 'heart-filled' : 'heart',
        action: () => setProviderSaved('track', track.id, !track.liked),
      });
    }
    const selected = state.selection.has(track.id);
    items.push({
      label: t(selected ? 'web-deselect-track' : 'web-select-track'),
      icon: 'list',
      action: () => toggleTrackSelection(track.id),
    });
    items.push({
      label: t('web-view-song'),
      icon: 'music',
      action: () => navigate(`#/song/${encodeURIComponent(track.id)}`),
    });
    items.push({
      label: t('web-start-radio'),
      icon: 'radio',
      action: () => startRadio('track', track.id, track),
    });
    items.push({
      label: t('web-play-next'),
      action: () => sendIntent({ kind: 'play_next', ids: [track.id] }),
    });
    items.push({
      label: t('web-add-to-queue'),
      action: () => sendIntent({ kind: 'add_to_queue', ids: [track.id] }),
    });
    const pinned = isPinned('track', track.id);
    items.push({
      label: t(pinned ? 'web-unpin' : 'web-pin'),
      icon: pinned ? 'heart-filled' : 'heart',
      action: () => setPin('track', track.id, !pinned),
    });
    if (isLocalTrackId(track.id)) {
      items.push({
        label: t('web-tag-edit-title'),
        icon: 'pencil',
        action: () => openTagEditor(track),
      });
    }
    if (track.stream) {
      const cached = state.offlineTracks.has(offlineStreamKey(track.stream));
      items.push({
        label: t(cached ? 'web-offline-remove' : 'web-offline-save'),
        icon: 'folder',
        action: () => toggleOfflineTrack(track),
      });
    }
    items.push({ heading: t('web-add-to-playlist') });
    for (const playlist of state.playlists.filter(playlistEditable)) {
      items.push({
        label: playlist.name,
        action: () => addTracksToPlaylist(playlist.id, [track.id]),
      });
    }
    items.push({
      label: t('web-new-playlist-option'),
      action: () => openNewPlaylistDialog(track.id),
    });
    if (state.features.playlist_edits) {
      items.push({
        label: t('web-new-provider-playlist'),
        action: () => openNewProviderPlaylistDialog(track.id),
      });
    }
  }
  openSheet(track.title || t('web-more'), items);
}

function openAlbumMenu(album) {
  const tracks = state.albumTracksById.get(album.id) || [];
  const ids = tracks.map((track) => track.id);
  const pinned = isPinned('album', album.id);
  openSheet(album.name, [
    ...(state.features.saves
      ? [
          {
            label: t(album.saved ? 'web-unsave-album' : 'web-save-album'),
            icon: album.saved ? 'heart-filled' : 'heart',
            action: () => setProviderSaved('album', album.id, !album.saved),
          },
        ]
      : []),
    {
      label: t('web-play-next'),
      disabled: ids.length === 0,
      action: () => sendIntent({ kind: 'play_next', ids }),
    },
    {
      label: t('web-add-to-queue'),
      disabled: ids.length === 0,
      action: () => sendIntent({ kind: 'add_to_queue', ids }),
    },
    {
      label: t(pinned ? 'web-unpin' : 'web-pin'),
      icon: pinned ? 'heart-filled' : 'heart',
      action: () => setPin('album', album.id, !pinned),
    },
  ]);
}

function openArtistMenu(artist) {
  const tracks = state.artistTracksById.get(artist.id) || [];
  const ids = tracks.map((track) => track.id);
  const pinned = isPinned('artist', artist.id);
  openSheet(artist.name, [
    ...(state.features.saves
      ? [
          {
            label: t(artist.followed ? 'web-unfollow' : 'web-follow'),
            icon: artist.followed ? 'heart-filled' : 'heart',
            action: () => setProviderSaved('artist', artist.id, !artist.followed),
          },
        ]
      : []),
    {
      label: t('web-play-next'),
      disabled: ids.length === 0,
      action: () => sendIntent({ kind: 'play_next', ids }),
    },
    {
      label: t('web-add-to-queue'),
      disabled: ids.length === 0,
      action: () => sendIntent({ kind: 'add_to_queue', ids }),
    },
    {
      label: t(pinned ? 'web-unpin' : 'web-pin'),
      icon: pinned ? 'heart-filled' : 'heart',
      action: () => setPin('artist', artist.id, !pinned),
    },
  ]);
}

function openPlaylistMenu(playlist) {
  const pinned = isPinned('playlist', playlist.id);
  const editable = playlistEditable(playlist);
  const items = [];
  if (editable) {
    items.push({
      label: t('web-rename'),
      action: () => openRenamePlaylistDialog(playlist),
    });
  }
  if (providerPlaylistEditable(playlist)) {
    items.push({
      label: t(playlist.public ? 'web-make-private' : 'web-make-public'),
      action: () =>
        postProviderAction({
          kind: 'set_playlist_public',
          playlist_id: playlist.id,
          public: !playlist.public,
        }),
    });
  }
  items.push({
    label: t(pinned ? 'web-unpin' : 'web-pin'),
    icon: pinned ? 'heart-filled' : 'heart',
    action: () => setPin('playlist', playlist.id, !pinned),
  });
  if (!localPlaylist(playlist) && state.features.folder_edits) {
    items.push({
      label: t('web-move-to-folder'),
      icon: 'folder',
      action: () =>
        openMoveToFolderDialog('playlist', playlist.id, playlist.name),
    });
  }
  if (editable) {
    items.push({
      label: t('web-delete-playlist'),
      danger: true,
      action: () => openDeletePlaylistDialog(playlist),
    });
  }
  openSheet(playlist.name, items);
}

function openFolderMenu(folder) {
  const info = findOutlineFolder(folder.id);
  const items = [];
  if (state.features.folder_edits) {
    items.push(
      {
        label: t('web-new-folder'),
        icon: 'folder-plus',
        action: () => openNewFolderDialog(folder.id),
      },
      {
        label: t('web-rename-folder'),
        action: () => openRenameFolderDialog(folder),
      },
      {
        label: t('web-move-to-folder'),
        icon: 'folder',
        action: () =>
          openMoveToFolderDialog(
            'folder',
            folder.id,
            folder.name,
            folderSubtreeIds(folder),
          ),
      },
      {
        label: t('web-delete-folder'),
        danger: true,
        action: () => openDeleteFolderDialog(folder),
      },
    );
  }
  if (items.length === 0) {
    items.push({
      label: info && info.parent ? t('web-open-folder') : t('web-playlists'),
      action: () =>
        navigate(
          info && info.parent
            ? `#/playlist-folder/${encodeURIComponent(info.parent.id)}`
            : '#/playlists',
        ),
    });
  }
  openSheet(folder.name || t('web-playlist-folder'), items);
}

function openNewFolderDialog(parentId = null) {
  openDialog({
    title: t('web-new-folder'),
    inputLabel: t('web-folder-name'),
    value: '',
    confirmLabel: t('web-create-folder'),
    onSubmit: async (value) => {
      if (!value) {
        toast('web-error');
        return;
      }
      await postProviderAction({
        kind: 'create_folder',
        name: value,
        parent_id: parentId,
      });
    },
  });
}

function openRenameFolderDialog(folder) {
  openDialog({
    title: t('web-rename-folder'),
    inputLabel: t('web-folder-name'),
    value: folder.name || '',
    confirmLabel: t('web-save'),
    onSubmit: async (value) => {
      if (!value) {
        toast('web-error');
        return;
      }
      await postProviderAction({
        kind: 'rename_folder',
        folder_id: folder.id,
        name: value,
      });
    },
  });
}

function openDeleteFolderDialog(folder) {
  openDialog({
    title: t('web-delete-folder'),
    message: t('web-delete-folder-confirm'),
    confirmLabel: t('web-delete'),
    danger: true,
    onSubmit: async () => {
      const data = await postProviderAction({
        kind: 'delete_folder',
        folder_id: folder.id,
      });
      const route = parseRoute();
      if (data && route.name === 'playlist-folder' && route.key === folder.id) {
        navigate('#/playlists');
      }
    },
  });
}

let folderPickerRefs = null;

function offlineStreamKey(stream) {
  try {
    const url = new URL(stream, location.href);
    return `${url.pathname}${url.search}`;
  } catch (error) {
    return String(stream);
  }
}

async function loadOfflineTracks() {
  if (!('caches' in window)) {
    return;
  }
  try {
    const cache = await caches.open('sonora-audio-v1');
    const keys = await cache.keys();
    state.offlineTracks = new Set(keys.map((request) => offlineStreamKey(request.url)));
  } catch (error) {
    /* offline downloads stay unavailable when cache storage is blocked */
  }
}

async function toggleOfflineTrack(track) {
  if (!track || !track.stream || !('caches' in window)) {
    toast('web-error');
    return;
  }
  const key = offlineStreamKey(track.stream);
  try {
    const cache = await caches.open('sonora-audio-v1');
    const request = new Request(track.stream, { credentials: 'same-origin' });
    if (state.offlineTracks.has(key)) {
      await cache.delete(request);
      state.offlineTracks.delete(key);
      toast('web-offline-removed');
      return;
    }
    const response = await fetch(track.stream, { credentials: 'same-origin' });
    if (!response.ok) {
      toast('web-error');
      return;
    }
    await cache.put(request, response);
    state.offlineTracks.add(key);
    toast('web-offline-saved');
  } catch (error) {
    toast('web-offline');
  }
}

function isLocalTrackId(id) {
  return String(id || '').startsWith('local:');
}

function tagDialogField(extra, name, label, value, options = {}) {
  const wrap = el('label', 'dialog-field');
  wrap.append(el('span', null, label));
  const input = options.multiline ? el('textarea') : el('input');
  if (options.multiline) {
    input.rows = options.rows || 2;
  } else {
    input.type = 'text';
    input.autocomplete = 'off';
  }
  input.dataset.field = name;
  input.value = value == null ? '' : String(value);
  if (options.placeholder) {
    input.placeholder = options.placeholder;
  }
  wrap.append(input);
  extra.append(wrap);
  return input;
}

async function openTagEditor(track) {
  if (!track || !isLocalTrackId(track.id)) {
    return;
  }
  try {
    const res = await api(`/api/tags?track=${encodeURIComponent(track.id)}`);
    if (res.status === 401) {
      showToken();
      return;
    }
    if (!res.ok) {
      toast('web-error');
      return;
    }
    const tags = await res.json();
    showTagDialog(track, tags || {});
  } catch (error) {
    toast('web-offline');
  }
}

function showTagDialog(track, tags) {
  openDialog({
    title: t('web-tag-edit-title'),
    message: track.title || '',
    inputLabel: null,
    confirmLabel: t('web-save'),
    onSubmit: (values) => saveTrackTags(track, values),
  });
  const extra = $('dialog-extra');
  extra.replaceChildren();
  extra.hidden = false;
  const lines = (value) => (Array.isArray(value) ? value.join('\n') : '');
  tagDialogField(extra, 'title', t('web-tag-title'), tags.title || '');
  tagDialogField(extra, 'artists', t('web-tag-artists'), lines(tags.artists), {
    multiline: true,
    rows: 2,
    placeholder: t('web-tag-artists-hint'),
  });
  tagDialogField(extra, 'album', t('web-tag-album'), tags.album || '');
  tagDialogField(
    extra,
    'album_artists',
    t('web-tag-album-artists'),
    lines(tags.album_artists),
    {
      multiline: true,
      rows: 2,
      placeholder: t('web-tag-artists-hint'),
    },
  );
  const pair = el('div', 'dialog-field-row');
  const trackNumberWrap = el('label', 'dialog-field');
  trackNumberWrap.append(el('span', null, t('web-tag-track-number')));
  const trackNumber = el('input');
  trackNumber.type = 'text';
  trackNumber.autocomplete = 'off';
  trackNumber.dataset.field = 'track_number';
  trackNumber.value = tags.track_number || '';
  trackNumberWrap.append(trackNumber);
  const trackTotalWrap = el('label', 'dialog-field');
  trackTotalWrap.append(el('span', null, t('web-tag-track-total')));
  const trackTotal = el('input');
  trackTotal.type = 'text';
  trackTotal.autocomplete = 'off';
  trackTotal.dataset.field = 'track_total';
  trackTotal.value = tags.track_total || '';
  trackTotalWrap.append(trackTotal);
  pair.append(trackNumberWrap, trackTotalWrap);
  extra.append(pair);
  const discPair = el('div', 'dialog-field-row');
  const discNumberWrap = el('label', 'dialog-field');
  discNumberWrap.append(el('span', null, t('web-tag-disc-number')));
  const discNumber = el('input');
  discNumber.type = 'text';
  discNumber.autocomplete = 'off';
  discNumber.dataset.field = 'disc_number';
  discNumber.value = tags.disc_number || '';
  discNumberWrap.append(discNumber);
  const discTotalWrap = el('label', 'dialog-field');
  discTotalWrap.append(el('span', null, t('web-tag-disc-total')));
  const discTotal = el('input');
  discTotal.type = 'text';
  discTotal.autocomplete = 'off';
  discTotal.dataset.field = 'disc_total';
  discTotal.value = tags.disc_total || '';
  discTotalWrap.append(discTotal);
  discPair.append(discNumberWrap, discTotalWrap);
  extra.append(discPair);
  tagDialogField(extra, 'date', t('web-tag-date'), tags.date || '', {
    placeholder: '2004 or 2004-05-12',
  });
  tagDialogField(extra, 'genre', t('web-tag-genre'), tags.genre || '');
  tagDialogField(extra, 'composer', t('web-tag-composer'), tags.composer || '');
  tagDialogField(extra, 'publisher', t('web-tag-publisher'), tags.publisher || '');
  tagDialogField(extra, 'isrc', t('web-tag-isrc'), tags.isrc || '');
  tagDialogField(extra, 'comment', t('web-tag-comment'), tags.comment || '', {
    multiline: true,
    rows: 2,
  });
  tagDialogField(extra, 'lyrics', t('web-tag-lyrics'), tags.lyrics || '', {
    multiline: true,
    rows: 4,
  });
  const keepWrap = el('label', 'dialog-check');
  const keep = el('input');
  keep.type = 'checkbox';
  keep.dataset.field = 'keep_dates';
  keep.checked = false;
  keepWrap.append(keep, el('span', null, t('web-tag-keep-dates')));
  extra.append(keepWrap);
  requestAnimationFrame(() => extra.querySelector('input')?.focus());
}

function splitTagNames(value) {
  return String(value || '')
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean);
}

async function saveTrackTags(track, values) {
  const payload = {
    track: track.id,
    keep_dates: Boolean(values.keep_dates),
    tags: {
      title: String(values.title || '').trim(),
      artists: splitTagNames(values.artists),
      album: String(values.album || '').trim(),
      album_artists: splitTagNames(values.album_artists),
      track_number: String(values.track_number || '').trim(),
      track_total: String(values.track_total || '').trim(),
      disc_number: String(values.disc_number || '').trim(),
      disc_total: String(values.disc_total || '').trim(),
      date: String(values.date || '').trim(),
      genre: String(values.genre || '').trim(),
      composer: String(values.composer || '').trim(),
      publisher: String(values.publisher || '').trim(),
      isrc: String(values.isrc || '').trim(),
      comment: String(values.comment || '').trim(),
      lyrics: String(values.lyrics || '').trim(),
    },
  };
  try {
    const res = await api('/api/tags', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(payload),
    });
    if (res.status === 401) {
      showToken();
      return;
    }
    if (!res.ok) {
      toast('web-error');
      return;
    }
    const data = await res.json();
    const scroll = viewNode.scrollTop;
    applyLibrary(data);
    renderPins();
    renderView();
    viewNode.scrollTop = scroll;
    renderQueue();
    updateCurrentMarkers();
    updateNowUi();
    toast('web-tag-saved');
  } catch (error) {
    toast('web-offline');
  }
}

function renderFolderPicker() {
  if (!folderPickerRefs || !folderPickerRefs.status.isConnected) {
    return;
  }
  const { status, up, list, note } = folderPickerRefs;
  const picker = state.folderPicker;
  status.textContent = picker.loading
    ? t('web-loading')
    : picker.error
      ? t('web-folder-missing')
      : picker.path;
  up.disabled = picker.loading || !picker.parent;
  list.replaceChildren();
  note.hidden = true;
  if (picker.loading) {
    note.hidden = false;
    note.textContent = t('web-loading');
    return;
  }
  if (picker.error) {
    note.hidden = false;
    note.textContent = t('web-folder-missing');
    return;
  }
  if (picker.folders.length === 0) {
    note.hidden = false;
    note.textContent = t('web-folder-picker-empty');
    return;
  }
  for (const folder of picker.folders) {
    const row = el('button', 'picker-row');
    row.type = 'button';
    row.append(icon('folder'), el('span', null, folder.name));
    row.addEventListener('click', () => loadFolderPicker(folder.path));
    list.append(row);
  }
}

async function loadFolderPicker(path) {
  const request = (state.folderPicker.request || 0) + 1;
  state.folderPicker = {
    ...state.folderPicker,
    loading: true,
    error: false,
    request,
  };
  renderFolderPicker();
  try {
    const query = path ? `?path=${encodeURIComponent(path)}` : '';
    const res = await api(`/api/local/picker${query}`);
    if (request !== state.folderPicker.request) {
      return;
    }
    if (res.status === 401) {
      showToken();
      state.folderPicker = { ...state.folderPicker, loading: false, error: true };
    } else if (!res.ok) {
      state.folderPicker = { ...state.folderPicker, loading: false, error: true };
    } else {
      const data = await res.json();
      if (request !== state.folderPicker.request) {
        return;
      }
      state.folderPicker = {
        root: String(data.root || ''),
        path: String(data.path || ''),
        parent: data.parent ? String(data.parent) : null,
        folders: (Array.isArray(data.folders) ? data.folders : [])
          .map((folder) => ({
            name: String(folder.name || ''),
            path: String(folder.path || ''),
          }))
          .filter((folder) => folder.path),
        loading: false,
        error: false,
        request,
      };
    }
  } catch (error) {
    if (request !== state.folderPicker.request) {
      return;
    }
    state.folderPicker = { ...state.folderPicker, loading: false, error: true };
  }
  renderFolderPicker();
}

function openFolderPicker(startPath = null) {
  openDialog({
    title: t('web-folder-picker'),
    message: null,
    inputLabel: null,
    confirmLabel: t('web-choose-this-folder'),
    onSubmit: () => choosePickedFolder(),
  });
  const extra = $('dialog-extra');
  extra.replaceChildren();
  extra.hidden = false;
  const status = el('p', 'picker-current');
  const up = el('button', 'picker-row');
  up.type = 'button';
  up.append(icon('folder'), el('span', null, t('web-parent-folder')));
  up.addEventListener('click', () => {
    if (state.folderPicker.parent) {
      loadFolderPicker(state.folderPicker.parent);
    }
  });
  const list = el('div', 'picker-list');
  const note = el('p', 'picker-note');
  note.hidden = true;
  extra.append(status, up, list, note);
  folderPickerRefs = { status, up, list, note };
  loadFolderPicker(startPath || state.localRoot || '');
}

async function choosePickedFolder() {
  const path = state.folderPicker.path;
  if (!path || state.folderPicker.error) {
    toast('web-error');
    return;
  }
  try {
    const res = await api('/api/local/root', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ path }),
    });
    if (res.status === 401) {
      showToken();
      return;
    }
    if (!res.ok) {
      toast('web-error');
      return;
    }
    const data = await res.json();
    applyLibrary(data);
    state.localRoot = data.local_root ? String(data.local_root) : state.localRoot;
    renderPins();
    renderView();
    renderQueue();
    updateCurrentMarkers();
    updateNowUi();
    toast('web-folder-changed');
  } catch (error) {
    toast('web-offline');
  }
}

function localFolderGroup() {
  const group = el('section', 'settings-group');
  group.append(el('h2', 'settings-group-title', t('web-local-library-folder')));
  const path = el('p', 'local-root-path', state.localRoot || t('web-folder-root'));
  const actions = el('div', 'settings-options');
  const choose = el('button', 'settings-option', t('web-choose-folder'));
  choose.type = 'button';
  choose.addEventListener('click', () => openFolderPicker());
  actions.append(choose);
  group.append(path, actions);
  return group;
}

function openHistoryMenu(entry, index) {
  const id = entry.id ? String(entry.id) : '';
  const items = [
    {
      label: t('web-play'),
      icon: 'play',
      action: () =>
        sendIntent({ kind: 'select', position: { part: 'past', index } }),
    },
  ];
  if (id) {
    items.push(
      {
        label: t('web-play-next'),
        action: () => sendIntent({ kind: 'play_next', ids: [id] }),
      },
      {
        label: t('web-add-to-queue'),
        action: () => sendIntent({ kind: 'add_to_queue', ids: [id] }),
      },
    );
  }
  openSheet(entry.name || t('web-more'), items);
}

function openQueueMenu(entry, index, total) {
  openSheet(entry.name || t('web-more'), [
    {
      label: t('web-move-up'),
      disabled: index <= 0,
      action: () => sendIntent({ kind: 'move_upcoming', from: index, to: index - 1 }),
    },
    {
      label: t('web-move-down'),
      disabled: index >= total - 1,
      action: () => sendIntent({ kind: 'move_upcoming', from: index, to: index + 1 }),
    },
    {
      label: t('web-remove-from-queue'),
      danger: true,
      action: () => sendIntent({ kind: 'remove_upcoming', index }),
    },
  ]);
}

function openNewPlaylistDialog(trackId = null) {
  openDialog({
    title: t('web-new-playlist'),
    inputLabel: t('web-playlist-name'),
    value: '',
    confirmLabel: t('web-create-playlist'),
    onSubmit: async (value) => {
      if (!value) {
        toast('web-error');
        return;
      }
      const before = new Set(state.playlists.map((playlist) => playlist.id));
      let data = await mutateLibrary({ kind: 'create_playlist', name: value });
      if (!data) {
        return;
      }
      const created = data.playlists.find((playlist) => !before.has(playlist.id));
      if (created && trackId) {
        data = await mutateLibrary({
          kind: 'add_to_playlist',
          playlist_id: created.id,
          track_id: trackId,
        });
      }
      if (created) {
        navigate(`#/playlist/${encodeURIComponent(created.id)}`);
      }
    },
  });
}

function openRenamePlaylistDialog(playlist) {
  openDialog({
    title: t('web-rename-playlist'),
    inputLabel: t('web-playlist-name'),
    value: playlist.name,
    confirmLabel: t('web-save'),
    onSubmit: async (value) => {
      if (!value) {
        toast('web-error');
        return;
      }
      if (providerPlaylistEditable(playlist)) {
        await postProviderAction({
          kind: 'rename_playlist',
          playlist_id: playlist.id,
          name: value,
        });
      } else {
        await mutateLibrary({ kind: 'rename_playlist', id: playlist.id, name: value });
      }
    },
  });
}

function openDeletePlaylistDialog(playlist) {
  openDialog({
    title: t('web-delete-playlist'),
    message: t('web-delete-playlist-confirm'),
    confirmLabel: t('web-delete'),
    danger: true,
    onSubmit: async () => {
      const data = providerPlaylistEditable(playlist)
        ? await postProviderAction({ kind: 'delete_playlist', playlist_id: playlist.id })
        : await mutateLibrary({ kind: 'delete_playlist', id: playlist.id });
      const route = parseRoute();
      if (data && route.name === 'playlist' && route.key === playlist.id) {
        navigate('#/playlists');
      }
    },
  });
}

function openNewProviderPlaylistDialog(trackId = null) {
  openDialog({
    title: t('web-new-provider-playlist'),
    inputLabel: t('web-playlist-name'),
    value: '',
    confirmLabel: t('web-create-playlist'),
    onSubmit: async (value) => {
      if (!value) {
        toast('web-error');
        return;
      }
      const data = await postProviderAction({ kind: 'create_playlist', name: value });
      if (!data || !data.created_playlist) {
        return;
      }
      if (trackId) {
        await addTracksToPlaylist(data.created_playlist, [trackId]);
      }
      navigate(`#/playlist/${encodeURIComponent(data.created_playlist)}`);
    },
  });
}

async function movePlaylistTrack(playlistId, from, to) {
  const playlist = state.playlistById.get(playlistId);
  if (playlist && providerPlaylistEditable(playlist)) {
    await postProviderAction({
      kind: 'move_playlist_track',
      playlist_id: playlistId,
      from,
      to,
    });
    return;
  }
  await mutateLibrary({
    kind: 'move_playlist_track',
    playlist_id: playlistId,
    from,
    to,
  });
}

async function removePlaylistTrack(playlistId, index) {
  const playlist = state.playlistById.get(playlistId);
  if (playlist && providerPlaylistEditable(playlist)) {
    await postProviderAction({
      kind: 'remove_from_playlist',
      playlist_id: playlistId,
      index,
    });
    return;
  }
  await mutateLibrary({
    kind: 'remove_from_playlist',
    playlist_id: playlistId,
    index,
  });
}

/* ---- sources ---- */

function sourceMethod(id) {
  if (id === 'subsonic' || id === 'jellyfin') {
    return 'credentials';
  }
  if (id === 'youtube' || id === 'soundcloud' || id === 'deezer' || id === 'apple') {
    return 'cookie';
  }
  return 'interactive';
}

function sourceCard(source) {
  const card = el('article', 'source-card');
  const visual = el('span', 'source-icon');
  visual.append(icon(source.id === 'local' ? 'music' : 'plug'));
  const body = el('div', 'source-body');
  const heading = el('div', 'source-heading');
  heading.append(el('h2', 'source-title', t(`web-source-${source.id}`)));
  const badge = el(
    'span',
    'source-badge',
    t(
      source.connected
        ? source.guest
          ? 'web-source-guest'
          : 'web-connected'
        : 'web-source-disconnected',
    ),
  );
  if (source.connected) {
    badge.classList.add('connected');
  }
  heading.append(badge);
  body.append(heading);

  let detail = '';
  if (source.id === 'local') {
    detail = source.detail;
  } else if (!source.connected) {
    const method = sourceMethod(source.id);
    detail =
      method === 'interactive'
        ? `${t(`web-source-${source.id}-hint`)} (sonora-server --login ${source.id})`
        : t(`web-source-${source.id}-hint`);
  } else if (source.guest) {
    detail = t('web-source-guest-note');
  } else {
    detail = source.account || '';
  }
  if (detail) {
    body.append(el('p', 'source-detail', detail));
  }
  if (source.id !== 'local') {
    const actions = el('div', 'source-actions');
    const method = sourceMethod(source.id);
    const signIn = el('button', 'pill', t('web-source-sign-in'));
    signIn.type = 'button';
    signIn.addEventListener('click', () =>
      method === 'credentials'
        ? openSourceCredentialsDialog(source)
        : openSourceCookieDialog(source),
    );
    if (!source.connected) {
      if (source.id === 'youtube') {
        const guest = el('button', 'pill', t('web-source-guest-start'));
        guest.type = 'button';
        guest.addEventListener('click', () =>
          postSourceAction({ source: source.id, action: 'guest' }),
        );
        actions.append(guest);
      }
      if (method !== 'interactive') {
        actions.append(signIn);
      }
    } else {
      if (source.guest) {
        actions.append(signIn);
      }
      const disconnect = el('button', 'pill', t('web-source-disconnect'));
      disconnect.type = 'button';
      disconnect.addEventListener('click', () =>
        openDisconnectSourceDialog(source),
      );
      actions.append(disconnect);
    }
    if (actions.childElementCount > 0) {
      body.append(actions);
    }
  }
  card.append(visual, body);
  return card;
}

async function postSourceAction(payload) {
  try {
    const res = await api('/api/sources/action', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(payload),
    });
    if (res.status === 401) {
      showToken();
      return null;
    }
    if (!res.ok) {
      toast('web-source-action-failed');
      return null;
    }
    const data = await res.json();
    const scroll = viewNode.scrollTop;
    applyLibrary(data);
    renderPins();
    renderView();
    viewNode.scrollTop = scroll;
    renderQueue();
    updateCurrentMarkers();
    updateNowUi();
    return data;
  } catch (error) {
    toast('web-offline');
    return null;
  }
}

function openSourceCookieDialog(source) {
  openDialog({
    title: t('web-source-sign-in-title'),
    message: t('web-source-cookie-hint'),
    inputLabel: null,
    confirmLabel: t('web-source-sign-in'),
    onSubmit: async (values) => {
      const secret = String(values.secret || '').trim();
      if (!secret) {
        toast('web-error');
        return;
      }
      await postSourceAction({
        source: source.id,
        action: 'secret',
        secret,
      });
    },
  });
  const extra = $('dialog-extra');
  extra.replaceChildren();
  extra.hidden = false;
  const wrap = el('label', 'dialog-field');
  wrap.append(el('span', null, t('web-source-cookie')));
  const input = el('textarea');
  input.rows = 5;
  input.dataset.field = 'secret';
  input.autocomplete = 'off';
  input.placeholder = 'Cookie: ...';
  input.value = '';
  wrap.append(input);
  extra.append(wrap);
  requestAnimationFrame(() => input.focus());
}

function openSourceCredentialsDialog(source) {
  openDialog({
    title: t('web-source-credentials-title'),
    message: t(`web-source-${source.id}-credentials-hint`),
    inputLabel: null,
    confirmLabel: t('web-source-sign-in'),
    onSubmit: async (values) => {
      const server = String(values.server || '').trim();
      const username = String(values.username || '').trim();
      const password = String(values.password || '');
      if (!server || !password) {
        toast('web-error');
        return;
      }
      await postSourceAction({
        source: source.id,
        action: 'credentials',
        server,
        username,
        password,
      });
    },
  });
  const extra = $('dialog-extra');
  extra.replaceChildren();
  extra.hidden = false;
  for (const [name, label, type, placeholder] of [
    ['server', t('web-source-server'), 'url', 'https://music.example.com'],
    ['username', t('web-source-username'), 'text', ''],
    ['password', t('web-source-password'), 'password', ''],
  ]) {
    const wrap = el('label', 'dialog-field');
    wrap.append(el('span', null, label));
    const input = el('input');
    input.type = type;
    input.dataset.field = name;
    input.autocomplete = 'off';
    input.placeholder = placeholder;
    wrap.append(input);
    extra.append(wrap);
  }
  requestAnimationFrame(() => extra.querySelector('input')?.focus());
}

function openDisconnectSourceDialog(source) {
  openDialog({
    title: t('web-source-disconnect'),
    message: t('web-source-disconnect-confirm'),
    inputLabel: null,
    confirmLabel: t('web-source-disconnect'),
    danger: true,
    onSubmit: () =>
      postSourceAction({ source: source.id, action: 'disconnect' }),
  });
}

function renderSources() {
  const page = el('div', 'page');
  page.append(el('h1', 'page-title', t('web-sources')));
  page.append(el('p', 'source-intro', t('web-sources-hint')));
  const list = el('div', 'source-list');
  for (const source of state.sources) {
    list.append(sourceCard(source));
  }
  page.append(list);
  return page;
}

/* ---- routing ---- */

function parseRoute() {
  const hash = location.hash.replace(/^#\/?/, '');
  if (!hash) {
    return { name: 'home' };
  }
  if (hash.startsWith('album/')) {
    return { name: 'album', key: decodeURIComponent(hash.slice(6)) };
  }
  if (hash.startsWith('artist/')) {
    return { name: 'artist', key: decodeURIComponent(hash.slice(7)) };
  }
  if (hash.startsWith('playlist-folder/')) {
    return { name: 'playlist-folder', key: decodeURIComponent(hash.slice(16)) };
  }
  if (hash.startsWith('playlist/')) {
    return { name: 'playlist', key: decodeURIComponent(hash.slice(9)) };
  }
  if (hash.startsWith('song/')) {
    return { name: 'song', key: decodeURIComponent(hash.slice(5)) };
  }
  if (hash.startsWith('genre/')) {
    return { name: 'genre', key: decodeURIComponent(hash.slice(6)) };
  }
  if (hash === 'folders') {
    return { name: 'folders', key: '' };
  }
  if (hash.startsWith('folders/')) {
    return { name: 'folders', key: decodeURIComponent(hash.slice(8)) };
  }
  if (hash.startsWith('user/')) {
    return { name: 'user', key: decodeURIComponent(hash.slice(5)) };
  }
  return { name: hash.split('/')[0] || 'home' };
}

function routeChanged() {
  closeNav();
  closeSheet();
  closeDialog();
  renderView();
}

function navigate(path) {
  if (!path) {
    return;
  }
  if (location.hash === path) {
    routeChanged();
    return;
  }
  history.pushState(null, '', path);
  routeChanged();
}

function markNav(route) {
  const active =
    route.name === 'album'
      ? 'albums'
      : route.name === 'artist'
        ? 'artists'
        : route.name === 'playlist'
          ? 'playlists'
          : route.name === 'playlist-folder'
            ? 'playlists'
            : route.name;
  document.querySelectorAll('.nav-row').forEach((row) => {
    if (row.dataset.route === active) {
      row.setAttribute('aria-current', 'page');
    } else {
      row.removeAttribute('aria-current');
    }
  });
}

function closeNav() {
  state.navOpen = false;
  appNode.classList.remove('nav-open');
  updateScrim();
}

function updateScrim() {
  const narrow = window.innerWidth < 1180;
  $('scrim').hidden = !(state.navOpen || (state.queueOpen && narrow));
}

function setQueueOpen(open) {
  state.queueOpen = open;
  appNode.classList.toggle('queue-open', open);
  $('queue-panel').hidden = !open;
  if (open) {
    renderQueue();
  }
  updateScrim();
}

/* ---- intents & playback ---- */

function optimisticPlay(track) {
  if (!track || !track.stream) {
    toast('web-error');
    return false;
  }
  state.pending = track.id;
  state.pendingSeekMs = 0;
  state.applied = { generation: -1, id: track.id, owner: CLIENT_ID };
  state.fadeStart = performance.now();
  player.src = track.stream;
  player.load();
  paintHero(track);
  startAudio();
  return true;
}

function playFromList(list, id) {
  const track = state.trackById.get(id);
  if (!track) {
    return;
  }
  if (list && Array.isArray(list.ids)) {
    const start = list.ids.indexOf(id);
    if (start >= 0) {
      if (optimisticPlay(track)) {
        sendIntent({ kind: 'play_collection', ids: list.ids, start });
      }
      return;
    }
  }
  if (optimisticPlay(track)) {
    sendIntent({ kind: 'play', id });
  }
}

function playCollection(tracks) {
  const ids = tracks.map((track) => track.id);
  if (ids.length === 0) {
    return;
  }
  if (optimisticPlay(tracks[0])) {
    sendIntent({ kind: 'play_collection', ids, start: 0 });
  }
}

async function shufflePlayCollection(tracks) {
  const ids = tracks.map((track) => track.id);
  if (ids.length === 0) {
    return;
  }
  if (!optimisticPlay(tracks[0])) {
    return;
  }
  state.holdAudio = true;
  try {
    await sendIntent({ kind: 'set_shuffle', on: true });
    await sendIntent({ kind: 'play_collection', ids, start: 0 });
  } finally {
    state.holdAudio = false;
  }
}

async function sendIntent(intent) {
  try {
    const res = await api('/api/intents', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(intent),
    });
    if (res.ok) {
      applySnapshot(await res.json());
    } else if (res.status === 401) {
      showToken();
    } else if (res.status === 400) {
      toast('web-error');
    }
  } catch (error) {
    toast('web-offline');
  }
}

function applySnapshot(snapshot) {
  if (state.snapshot && snapshot.seq < state.snapshot.seq) {
    return;
  }
  const incomingId = snapshot.current ? snapshot.current.id : null;
  if (state.holdAudio && incomingId !== state.pending) {
    return;
  }
  state.snapshot = snapshot;
  state.clients = Array.isArray(snapshot.clients) ? snapshot.clients : [];
  state.session = snapshot.session || null;
  if (snapshot.seek && snapshot.seek.id !== state.lastSeekId) {
    state.lastSeekId = snapshot.seek.id;
    state.pendingSeekMs = snapshot.seek.position_ms || 0;
  }
  trackRecents(snapshot);
  renderSnapshotControls();
  renderQueue();
  updateNowUi();
  updateCurrentMarkers();
  syncAudio(snapshot);
  updateProgress();
  if (state.sheetRefresh && !$('sheet-layer').hidden) {
    state.sheetRefresh();
  }
}

function trackRecents(snapshot) {
  const current = snapshot.current;
  const currentId = current ? current.id : null;
  if (!currentId) {
    state.lastCurrentId = null;
    state.lastGeneration = null;
    return;
  }
  const generation = snapshot.generation;
  if (currentId === state.lastCurrentId && generation === state.lastGeneration) {
    return;
  }
  state.lastCurrentId = currentId;
  state.lastGeneration = generation;
  const track = state.trackById.get(currentId);
  if (!track) {
    return;
  }
  const entry = {
    id: currentId,
    title: current.name || track.title,
    artists: current.artists || track.artists,
    album: current.album || track.album,
    duration_ms: current.duration_ms || track.duration_ms,
    playable: current.playable !== false,
    cover: track.cover,
  };
  state.history = [entry, ...state.history.filter((old) => old.id !== currentId)].slice(0, 50);
  const route = parseRoute();
  if (route.name === 'recents' || route.name === 'home') {
    renderView();
  }
}

function renderSnapshotControls() {
  const snapshot = state.snapshot;
  const playingHere = Boolean(snapshot && snapshot.playing && ownsPlayback(snapshot));
  const shuffleOn = Boolean(snapshot && snapshot.shuffle);
  const repeat = snapshot ? snapshot.repeat : 'off';
  const hasCurrent = Boolean(snapshot && snapshot.current);
  document.querySelectorAll('[data-action="toggle"]').forEach((button) => {
    button.setAttribute('aria-pressed', playingHere ? 'true' : 'false');
    const label = t(playingHere ? 'web-pause' : 'web-play');
    button.setAttribute('aria-label', label);
    button.setAttribute('title', label);
    button.disabled = !hasCurrent;
    const glyph = button.querySelector('.icon');
    if (glyph) {
      glyph.className = `icon ${playingHere ? 'icon-pause' : 'icon-play'}`;
    }
  });
  document.querySelectorAll('[data-action="shuffle"]').forEach((button) => {
    button.setAttribute('aria-pressed', shuffleOn ? 'true' : 'false');
    const label = t(shuffleOn ? 'web-shuffle-on' : 'web-shuffle-off');
    button.setAttribute('aria-label', label);
    button.setAttribute('title', label);
  });
  document.querySelectorAll('[data-action="repeat"]').forEach((button) => {
    const label = t(
      repeat === 'one' ? 'web-repeat-one' : repeat === 'all' ? 'web-repeat-all' : 'web-repeat-off',
    );
    button.setAttribute('aria-label', label);
    button.setAttribute('title', label);
    button.setAttribute('aria-pressed', repeat === 'off' ? 'false' : 'true');
    const glyph = button.querySelector('.icon');
    if (glyph) {
      glyph.className = `icon ${repeat === 'one' ? 'icon-repeat-one' : 'icon-repeat'}`;
    }
  });
  document.querySelectorAll('[data-action="previous"], [data-action="next"]').forEach((button) => {
    button.disabled = !hasCurrent;
  });
  const sessionsButton = $('sessions-button');
  if (sessionsButton) {
    const elsewhere = Boolean(snapshot && snapshot.owner && snapshot.owner !== CLIENT_ID);
    const together = Boolean(state.session && state.session.code);
    sessionsButton.classList.toggle('active', elsewhere || together);
  }
}

function entryKey(entry) {
  return coverKey(entry.album || entry.name || entry.id);
}

function paintHero(track) {
  const key = coverKey(track.album || track.title);
  paintCover($('hero-cover'), $('hero-letter'), key, track.cover);
  coverColor($('now-view'), key);
  $('hero-title').textContent = track.title || '';
  $('hero-artist').textContent = track.artists || '';
  paintNowBar(key, track.title || '', track.artists || '', track.cover);
}

function paintNowBar(key, title, artists, cover) {
  paintCover($('now-cover'), $('now-cover-letter'), key, cover);
  $('now-title').textContent = title || t('web-nothing-playing');
  $('now-artist').textContent = artists || '';
}

function updateNowUi() {
  const snapshot = state.snapshot;
  const current = snapshot ? snapshot.current : null;
  if (!current) {
    paintNowBar('Sonora', '', '', null);
    $('hero-title').textContent = '—';
    $('hero-artist').textContent = '';
    paintCover($('hero-cover'), $('hero-letter'), 'Sonora', null);
    updateMediaSession(null);
    updatePinUi();
    syncLyricsForTrack(null);
    return;
  }
  const track = current.id ? state.trackById.get(current.id) : null;
  const cover = track ? track.cover : null;
  const key = entryKey(current);
  paintNowBar(key, current.name, current.artists, cover);
  paintCover($('hero-cover'), $('hero-letter'), key, cover);
  coverColor($('now-view'), key);
  $('hero-title').textContent = current.name || '';
  $('hero-artist').textContent = current.artists || '';
  updateMediaSession(ownsPlayback(snapshot) ? current : null, cover);
  updatePinUi();
  syncLyricsForTrack(current);
}

function updateCurrentMarkers() {
  const current = state.snapshot ? state.snapshot.current : null;
  const currentId = current ? current.id : null;
  document.querySelectorAll('.track-row[data-track-id]').forEach((row) => {
    row.classList.toggle('current', row.dataset.trackId === currentId);
  });
  document.querySelectorAll('.queue-row[data-track-id]').forEach((row) => {
    row.classList.toggle('current', row.dataset.trackId === currentId);
  });
}

function streamFor(id) {
  const track = state.trackById.get(id);
  return track ? track.stream : '';
}

function showTapNotice() {
  let notice = document.getElementById('tap-notice');
  if (!notice) {
    notice = el('button', 'tap-notice');
    notice.id = 'tap-notice';
    notice.type = 'button';
    notice.addEventListener('click', unlockPlayback);
    document.body.append(notice);
  }
  notice.textContent = t('web-tap-to-play');
  notice.hidden = false;
}

function hideTapNotice() {
  const notice = document.getElementById('tap-notice');
  if (notice) {
    notice.hidden = true;
  }
}

function unlockPlayback() {
  state.needsGesture = false;
  hideTapNotice();
  if (
    state.snapshot &&
    ownsPlayback(state.snapshot) &&
    state.snapshot.playing &&
    player.getAttribute('src')
  ) {
    startAudio();
  }
}

function startAudio() {
  state.needsGesture = false;
  const attempt = player.play();
  if (attempt) {
    attempt.catch((error) => {
      if (player.error) {
        toast('web-error');
        return;
      }
      if (error && error.name === 'NotAllowedError') {
        state.needsGesture = true;
        showTapNotice();
      }
    });
  }
}

function registerPlaybackUnlock() {
  const unlock = (event) => {
    if (!state.needsGesture) {
      return;
    }
    if (event.target && event.target.id === 'tap-notice') {
      return;
    }
    unlockPlayback();
  };
  document.addEventListener('pointerdown', unlock, true);
  document.addEventListener('keydown', unlock, true);
}

function applyPendingSeek() {
  if (!state.pendingSeekMs || player.readyState < 1) {
    return;
  }
  const target = state.pendingSeekMs / 1000;
  state.pendingSeekMs = 0;
  if (Number.isFinite(target) && Math.abs(player.currentTime - target) > 0.5) {
    try {
      player.currentTime = target;
    } catch (error) {
      /* the stream may still refuse an early seek */
    }
  }
}

function releasePlayer() {
  hideTapNotice();
  if (!player.paused) {
    player.pause();
  }
  if (player.getAttribute('src')) {
    player.removeAttribute('src');
    player.load();
  }
}

function syncAudio(snapshot) {
  const current = snapshot.current;
  if (!current) {
    releasePlayer();
    state.applied = { generation: -1, id: null, owner: null };
    state.pending = null;
    state.pendingSeekMs = 0;
    updateProgress();
    return;
  }

  const owner = snapshot.owner || null;
  const mine = !owner || owner === CLIENT_ID;
  if (!mine) {
    releasePlayer();
    state.applied = { generation: snapshot.generation, id: current.id, owner };
    state.pending = null;
    state.pendingSeekMs = 0;
    updateProgress();
    return;
  }

  const stream = streamFor(current.id);
  if (!stream) {
    if (state.pending !== current.id) {
      toast('web-error');
    }
    state.pending = null;
    state.applied = { generation: snapshot.generation, id: current.id, owner };
    return;
  }

  const pending = state.pending === current.id;
  const sameTrack = state.applied.id === current.id;
  const sameGeneration = state.applied.generation === snapshot.generation;
  const sameOwner = state.applied.owner === owner;
  if (pending) {
    state.pending = null;
    state.applied = { generation: snapshot.generation, id: current.id, owner };
    if (player.getAttribute('src') !== stream) {
      player.src = stream;
      player.load();
    }
    if (snapshot.playing && player.paused) {
      startAudio();
    } else if (!snapshot.playing && !player.paused) {
      player.pause();
    }
    applyPendingSeek();
    updateProgress();
    return;
  }
  if (!sameTrack || !sameGeneration || !sameOwner || player.getAttribute('src') !== stream) {
    if (!state.pendingSeekMs) {
      if (!sameTrack || !sameGeneration || !sameOwner) {
        state.pendingSeekMs = snapshot.position_ms || 0;
      }
    }
    state.applied = { generation: snapshot.generation, id: current.id, owner };
    state.fadeStart = performance.now();
    player.src = stream;
    player.load();
    if (snapshot.playing) {
      startAudio();
    }
    applyPendingSeek();
    updateProgress();
    return;
  }

  if (snapshot.playing && player.paused) {
    startAudio();
  } else if (!snapshot.playing && !player.paused) {
    player.pause();
  }
  applyPendingSeek();
  updateProgress();
}

function takeOverPlayback(snapshot) {
  const current = snapshot && snapshot.current;
  if (!current) {
    return;
  }
  const stream = streamFor(current.id);
  if (!stream) {
    toast('web-error');
    return;
  }
  state.pending = current.id;
  state.pendingSeekMs = snapshot.position_ms || 0;
  state.applied = { generation: -1, id: current.id, owner: CLIENT_ID };
  state.fadeStart = performance.now();
  if (player.getAttribute('src') !== stream) {
    player.src = stream;
    player.load();
  }
  startAudio();
  sendIntent({ kind: 'resume' });
}

function togglePlayback() {
  const snapshot = state.snapshot;
  if (!snapshot || !snapshot.current) {
    return;
  }
  if (snapshot.playing && ownsPlayback(snapshot)) {
    if (!player.paused) {
      player.pause();
      sendIntent({ kind: 'pause' });
      return;
    }
    if (player.getAttribute('src')) {
      startAudio();
      return;
    }
  }
  takeOverPlayback(snapshot);
}

function cycleRepeat() {
  const snapshot = state.snapshot;
  if (!snapshot) {
    return;
  }
  const next =
    snapshot.repeat === 'off' ? 'all' : snapshot.repeat === 'all' ? 'one' : 'off';
  sendIntent({ kind: 'set_repeat', repeat: next });
}

function beat() {
  if (
    !ownsPlayback(state.snapshot) ||
    player.paused ||
    !state.snapshot ||
    !state.snapshot.current
  ) {
    return;
  }
  api('/api/heartbeat', {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ position_ms: Math.round(player.currentTime * 1000) }),
  }).catch(() => {});
}

/* ---- progress, volume & media session ---- */

function updateProgress() {
  const snapshot = state.snapshot;
  const current = snapshot ? snapshot.current : null;
  const owned = ownsPlayback(snapshot);
  const fallback = current && current.duration_ms ? current.duration_ms / 1000 : 0;
  const track = current ? state.trackById.get(current.id) : null;
  const known = track && track.duration_ms ? track.duration_ms / 1000 : fallback;
  const duration =
    owned && Number.isFinite(player.duration) && player.duration > 0
      ? player.duration
      : known;
  const position = owned
    ? player.currentTime || 0
    : current
      ? (Number(snapshot.position_ms) || 0) / 1000
      : 0;
  const ratio = duration > 0 ? Math.min(1, position / duration) : 0;
  document.querySelectorAll('[data-seek]').forEach((input) => {
    input.disabled = !current || !owned;
    if (document.activeElement !== input) {
      input.value = String(Math.round(ratio * 1000));
    }
    input.style.setProperty('--progress', `${(ratio * 100).toFixed(1)}%`);
  });
  document.querySelectorAll('[data-position]').forEach((node) => {
    node.textContent = formatTime(position);
  });
  document.querySelectorAll('[data-duration]').forEach((node) => {
    node.textContent = formatTime(duration);
  });
  updateLyricsProgress();
}

function updateFade() {
  const ms = Number(state.playbackSettings.crossfade_ms) || 0;
  if (!ms || player.paused) {
    player.volume = state.masterVolume;
    return;
  }
  let factor = 1;
  const since = performance.now() - (state.fadeStart || 0);
  if (since < ms) {
    factor = Math.min(factor, since / ms);
  }
  const duration = player.duration;
  if (Number.isFinite(duration) && duration > 0) {
    const remaining = duration - player.currentTime;
    if (remaining < ms / 1000) {
      factor = Math.min(factor, Math.max(0, remaining / (ms / 1000)));
    }
  }
  player.volume = state.masterVolume * Math.max(0, Math.min(1, factor));
}

function renderVolume() {
  const value = state.masterVolume;
  updateFade();
  const slider = $('volume');
  slider.value = String(Math.round(value * 100));
  slider.style.setProperty('--progress', `${(value * 100).toFixed(1)}%`);
  const muted = value === 0;
  $('mute-icon').className = `icon ${muted ? 'icon-volume-x' : 'icon-volume'}`;
  const label = t(muted ? 'web-unmute' : 'web-mute');
  const button = $('mute');
  button.setAttribute('aria-label', label);
  button.setAttribute('title', label);
  button.setAttribute('aria-pressed', muted ? 'true' : 'false');
}

function setVolume(value) {
  state.masterVolume = Math.max(0, Math.min(1, value));
  localStorage.setItem(VOLUME_KEY, String(state.masterVolume));
  renderVolume();
}

function updateMediaSession(current, cover) {
  if (!('mediaSession' in navigator) || typeof MediaMetadata === 'undefined') {
    return;
  }
  if (!current) {
    navigator.mediaSession.metadata = null;
    return;
  }
  navigator.mediaSession.metadata = new MediaMetadata({
    title: current.name || '',
    artist: current.artists || 'Sonora',
    album: current.album || '',
    artwork: [{ src: cover || '/icon.svg', sizes: cover ? '512x512' : 'any' }],
  });
}

function registerMediaSession() {
  if (!('mediaSession' in navigator)) {
    return;
  }
  const session = navigator.mediaSession;
  session.setActionHandler('play', () => {
    const snapshot = state.snapshot;
    if (!snapshot || !snapshot.current) {
      return;
    }
    if (snapshot.playing && ownsPlayback(snapshot)) {
      if (player.getAttribute('src')) {
        startAudio();
      }
      return;
    }
    takeOverPlayback(snapshot);
  });
  session.setActionHandler('pause', () => {
    if (!ownsPlayback(state.snapshot)) {
      return;
    }
    player.pause();
    sendIntent({ kind: 'pause' });
  });
  session.setActionHandler('previoustrack', () => sendIntent({ kind: 'previous' }));
  session.setActionHandler('nexttrack', () => sendIntent({ kind: 'next' }));
  session.setActionHandler('seekto', (details) => {
    if (!ownsPlayback(state.snapshot)) {
      return;
    }
    if (typeof details.seekTime === 'number') {
      player.currentTime = details.seekTime;
      updateProgress();
      beat();
    }
  });
}

/* ---- state & events from the server ---- */

async function loadState() {
  try {
    const res = await api('/api/state');
    if (res.status === 401) {
      showToken();
      return;
    }
    if (res.ok) {
      applySnapshot(await res.json());
    }
  } catch (error) {
    /* the event stream owns reconnects */
  }
}

async function openEvents() {
  if (state.events) {
    state.events.abort();
  }
  const controller = new AbortController();
  state.events = controller;
  let backoff = 1500;
  while (!controller.signal.aborted) {
    try {
      const res = await api('/api/events', {
        signal: controller.signal,
        headers: { accept: 'text/event-stream' },
      });
      if (res.status === 401) {
        showToken();
        await sleep(backoff);
        continue;
      }
      if (!res.ok || !res.body) {
        throw new Error('event stream refused');
      }
      backoff = 1500;
      const reader = res.body.getReader();
      const decoder = new TextDecoder();
      let buffer = '';
      while (true) {
        const { value, done } = await reader.read();
        if (done) {
          break;
        }
        buffer += decoder.decode(value, { stream: true });
        let split = buffer.indexOf('\n\n');
        while (split !== -1) {
          const block = buffer.slice(0, split);
          buffer = buffer.slice(split + 2);
          const data = block.split('\n').find((line) => line.startsWith('data: '));
          if (data) {
            try {
              applySnapshot(JSON.parse(data.slice(6)));
            } catch (error) {
              /* a malformed event is skipped; the next snapshot is complete */
            }
          }
          split = buffer.indexOf('\n\n');
        }
      }
    } catch (error) {
      if (controller.signal.aborted) {
        return;
      }
    }
    if (controller.signal.aborted) {
      return;
    }
    toast('web-offline');
    await sleep(backoff);
    backoff = Math.min(backoff * 2, 15000);
    await loadLibrary();
    await loadState();
  }
}

async function refreshLibrary() {
  state.homeFeed = { loading: false, data: null, error: false };
  try {
    const res = await api('/api/tracks/refresh', { method: 'POST' });
    if (res.status === 401) {
      showToken();
      return;
    }
    if (!res.ok) {
      toast('web-error');
      return;
    }
    applyLibrary(await res.json());
    renderPins();
    renderView();
    renderQueue();
    updateCurrentMarkers();
    updateNowUi();
  } catch (error) {
    toast('web-offline');
  }
}

async function connect() {
  state.homeFeed = { loading: false, data: null, error: false };
  state.picksPage = { loading: false, data: null, error: false };
  state.releasesPage = { loading: false, data: null, error: false };
  if (!(await loadSettings())) {
    return;
  }
  if (!(await loadLibrary())) {
    return;
  }
  startClientPresence();
  applyAudioSink();
  await loadState();
  openEvents();
}

async function registerClient() {
  try {
    const res = await api('/api/clients', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ name: DEVICE.name, kind: DEVICE.kind }),
    });
    if (res.status === 401) {
      showToken();
    }
  } catch (error) {
    /* reconnect will try again */
  }
}

function startClientPresence() {
  registerClient();
  clearInterval(clientTimer);
  clientTimer = setInterval(registerClient, 12000);
}

function leaveClient() {
  api('/api/clients/leave', { method: 'POST', keepalive: true }).catch(() => {});
}

function applyAudioSink() {
  if (!state.audioSinkId || !('setSinkId' in player)) {
    return;
  }
  player.setSinkId(state.audioSinkId).catch(() => {});
}

function deviceIcon(kind) {
  return kind === 'phone' ? 'smartphone' : kind === 'tablet' ? 'tablet' : 'monitor';
}

function sessionErrorKey(code) {
  const key = `web-session-error-${code || 'failed'}`;
  return t(key) === key ? 'web-session-error-failed' : key;
}

function toastSessionError(code) {
  toast(sessionErrorKey(code));
}

async function transferToClient(id) {
  try {
    const res = await api('/api/clients/transfer', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ client: id }),
    });
    if (res.status === 401) {
      showToken();
      return;
    }
    if (!res.ok) {
      toast('web-error');
      return;
    }
    applySnapshot(await res.json());
  } catch (error) {
    toast('web-offline');
  }
}

async function chooseAudioOutput(id) {
  state.audioSinkId = id;
  if (id) {
    localStorage.setItem(SINK_KEY, id);
  } else {
    localStorage.removeItem(SINK_KEY);
  }
  if (!('setSinkId' in player)) {
    return;
  }
  try {
    await player.setSinkId(id);
    toast('web-audio-output-changed');
  } catch (error) {
    toast('web-error');
  }
}

async function loadAudioOutputs() {
  if (!('setSinkId' in player) || !navigator.mediaDevices || !navigator.mediaDevices.enumerateDevices) {
    state.audioOutputs = [];
    return;
  }
  try {
    const devices = await navigator.mediaDevices.enumerateDevices();
    state.audioOutputs = devices
      .filter((device) => device.kind === 'audiooutput')
      .map((device, index) => ({
        id: device.deviceId,
        label: device.label || `${t('web-audio-output-device')} ${index + 1}`,
      }));
  } catch (error) {
    state.audioOutputs = [];
  }
  if (state.sheetRefresh && !$('sheet-layer').hidden) {
    state.sheetRefresh();
  }
}

async function sessionAction(action, extra = {}) {
  try {
    const res = await api('/api/sessions/action', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ action, ...extra }),
    });
    if (res.status === 401) {
      showToken();
      return false;
    }
    if (!res.ok) {
      let data = {};
      try {
        data = await res.json();
      } catch (error) {
        /* fall back to the generic failure */
      }
      toastSessionError(data.error);
      return false;
    }
    applySnapshot(await res.json());
    return true;
  } catch (error) {
    toast('web-offline');
    return false;
  }
}

async function copySessionCode(code) {
  try {
    if (navigator.clipboard && navigator.clipboard.writeText) {
      await navigator.clipboard.writeText(code);
    } else {
      const input = document.createElement('textarea');
      input.value = code;
      document.body.append(input);
      input.select();
      document.execCommand('copy');
      input.remove();
    }
    toast('web-copied');
  } catch (error) {
    toast('web-error');
  }
}

function openJoinSessionDialog() {
  openDialog({
    title: t('web-session-join-title'),
    message: t('web-session-join-detail'),
    inputLabel: t('web-session-code'),
    value: '',
    confirmLabel: t('web-session-join-confirm'),
    onSubmit: async (value) => {
      const code = String(value || '').replace(/\D/g, '');
      if (code.length !== 6) {
        toast('web-session-error-invalid_code');
        return;
      }
      if (await sessionAction('join', { code })) {
        openSessionsSheet();
      }
    },
  });
}

function sessionsItems() {
  const items = [];
  const snapshot = state.snapshot;
  const owner = snapshot ? snapshot.owner : null;
  const clients = state.clients.length
    ? state.clients
    : [{ id: CLIENT_ID, name: DEVICE.name, kind: DEVICE.kind }];

  items.push({ heading: t('web-play-on') });
  if (clients.length === 0) {
    items.push({ note: t('web-clients-empty') });
  }
  for (const client of clients) {
    const self = client.id === CLIENT_ID;
    const playingHere = owner === client.id;
    const detail = [self ? t('web-this-device') : '', playingHere ? t('web-playing-here') : '']
      .filter(Boolean)
      .join(' · ');
    items.push({
      label: client.name,
      detail,
      icon: deviceIcon(client.kind),
      disabled: playingHere,
      action: () => {
        if (self && snapshot && snapshot.current) {
          takeOverPlayback(snapshot);
        } else {
          transferToClient(client.id);
        }
      },
    });
  }

  items.push({ heading: t('web-connect-devices') });
  if (!state.connectDevices.length) {
    items.push({ note: t('web-connect-empty') });
  } else {
    for (const device of state.connectDevices) {
      items.push({
        label: device.name,
        detail: device.source,
        icon: deviceIcon(device.kind),
        action: () => transferProviderDevice(device.source, device.id),
      });
    }
  }

  items.push({ heading: t('web-audio-output') });
  if (!('setSinkId' in player)) {
    items.push({ note: t('web-audio-output-unsupported') });
  } else {
    const outputs = [
      { id: '', label: t('web-system-default') },
      ...state.audioOutputs.filter((device) => device.id),
    ];
    for (const output of outputs) {
      const selected = state.audioSinkId === output.id;
      items.push({
        label: output.label,
        detail: selected ? t('web-current') : '',
        icon: 'volume',
        disabled: selected,
        action: () => {
          chooseAudioOutput(output.id);
        },
      });
    }
  }

  items.push({ heading: t('web-listening-together') });
  const session = state.session;
  if (!session || !session.available) {
    items.push({ note: t('web-session-unavailable') });
    return items;
  }
  if (session.error) {
    items.push({ note: t(sessionErrorKey(session.error)) });
  }
  if (session.code) {
    items.push({ note: `${t('web-session-code-label')}: ${session.code}` });
    const memberNames = (session.members || [])
      .map((member) => {
        let suffix = '';
        if (member.host) {
          suffix += ` (${t('web-session-host')})`;
        } else if (member.you) {
          suffix += ` (${t('web-session-you')})`;
        }
        return `${member.name || ''}${suffix}`;
      })
      .join(', ');
    if (memberNames) {
      items.push({ note: `${t('web-session-members')}: ${memberNames}` });
    }
    items.push({
      label: t('web-session-copy'),
      icon: 'ellipsis',
      keepSheet: true,
      action: () => {
        copySessionCode(session.code);
      },
    });
    items.push({
      label: session.hosting ? t('web-session-end') : t('web-session-leave'),
      icon: 'x',
      danger: true,
      action: () => {
        sessionAction('leave');
      },
    });
    return items;
  }
  if (session.asking) {
    items.push({ note: t('web-session-connecting') });
  } else if (session.reconnecting) {
    items.push({ note: t('web-session-reconnecting') });
  }
  const busy = Boolean(session.asking);
  items.push({
    label: t('web-session-start'),
    icon: 'user',
    disabled: busy,
    keepSheet: true,
    action: () => {
      sessionAction('start');
    },
  });
  items.push({
    label: t('web-session-join'),
    icon: 'list',
    disabled: busy,
    action: () => openJoinSessionDialog(),
  });
  return items;
}

async function transferProviderDevice(source, id) {
  try {
    const res = await api('/api/connect/transfer', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ source, device: id }),
    });
    if (res.ok) {
      state.connectDevices = (await res.json()).devices || [];
      toast('web-saved');
    } else if (res.status === 401) {
      showToken();
    } else {
      toast('web-error');
    }
  } catch (error) {
    toast('web-offline');
  }
}

async function openSessionsSheet() {
  try {
    const res = await api('/api/connect');
    if (res.ok) {
      state.connectDevices = (await res.json()).devices || [];
    }
  } catch (error) {
    state.connectDevices = [];
  }
  openDynamicSheet(t('web-sessions'), sessionsItems);
  loadAudioOutputs();
}

/* ---- view building blocks ---- */

function rowPinButton(track) {
  return pinButton('track', track.id, 'row-pin');
}

function trackRow(track, index, list, options = {}) {
  const showAlbum = options.showAlbum !== false;
  const row = el('div', 'track-row');
  row.dataset.trackId = track.id;
  row.tabIndex = 0;
  row.setAttribute('role', 'button');
  if (state.selection.has(track.id)) {
    row.classList.add('selected');
    row.setAttribute('aria-pressed', 'true');
  }
  row.draggable = true;
  row.addEventListener('click', (event) => {
    if (event.metaKey || event.ctrlKey || event.shiftKey) {
      event.preventDefault();
      toggleTrackSelection(track.id, { range: event.shiftKey });
      return;
    }
    playFromList(list, track.id);
  });
  row.addEventListener('keydown', (event) => {
    if (event.target !== row) {
      return;
    }
    if (event.key === 'Enter' || event.key === ' ') {
      event.preventDefault();
      if (event.metaKey || event.ctrlKey || event.shiftKey) {
        toggleTrackSelection(track.id, { range: event.shiftKey });
      } else {
        playFromList(list, track.id);
      }
    }
  });
  row.addEventListener('dragstart', (event) => {
    const ids = state.selection.has(track.id) ? selectionIds() : [track.id];
    const playlistIndex = options.playlistIndex ? options.playlistIndex(track, index) : index;
    state.dragPayload = options.playlist
      ? {
          kind: 'playlist-track',
          ids,
          playlistId: options.playlist.id,
          fromIndex: playlistIndex,
          trackId: track.id,
        }
      : { kind: 'tracks', ids, trackId: track.id };
    if (event.dataTransfer) {
      event.dataTransfer.effectAllowed = 'copyMove';
      event.dataTransfer.setData('text/plain', ids.join('\n'));
    }
    row.classList.add('dragging');
  });
  row.addEventListener('dragend', () => {
    state.dragPayload = null;
    row.classList.remove('dragging');
  });
  row.addEventListener('dragover', (event) => {
    if (options.playlist && state.dragPayload) {
      event.preventDefault();
      if (event.dataTransfer) {
        event.dataTransfer.dropEffect = 'move';
      }
    }
  });
  row.addEventListener('drop', (event) => {
    if (!options.playlist || !state.dragPayload) {
      return;
    }
    event.preventDefault();
    event.stopPropagation();
    const payload = state.dragPayload;
    state.dragPayload = null;
    row.classList.remove('dragging');
    const toIndex = options.playlistIndex ? options.playlistIndex(track, index) : index;
    if (payload.kind === 'playlist-track' && payload.playlistId === options.playlist.id) {
      if (payload.fromIndex !== toIndex) {
        movePlaylistTrack(options.playlist.id, payload.fromIndex, toIndex);
      }
    } else if (payload.kind === 'tracks') {
      addTracksToPlaylist(options.playlist.id, payload.ids);
    }
  });
  const number = options.trackNumbers && track.track_number ? track.track_number : index + 1;
  row.append(el('span', 'row-index', String(number)));

  const main = el('div', 'row-main');
  main.append(coverEl('cover-row', coverKey(track.album || track.title), track.cover));
  const meta = el('div', 'row-meta');
  meta.append(el('span', 'row-title', track.title));
  if (track.artists) {
    meta.append(el('span', 'row-artist', track.artists));
  }
  main.append(meta);
  row.append(main);

  if (showAlbum) {
    row.append(el('span', 'row-album col-album', track.album));
  }

  const end = el('div', 'row-end');
  end.append(rowPinButton(track), el('span', 'row-length', durationLabel(track)));
  const menu = el('button', 'icon-button row-menu');
  menu.type = 'button';
  const menuLabel = t('web-more');
  menu.setAttribute('aria-label', menuLabel);
  menu.setAttribute('title', menuLabel);
  menu.append(icon('ellipsis'));
  menu.addEventListener('click', (event) => {
    event.stopPropagation();
    const playlistIndex = options.playlistIndex ? options.playlistIndex(track, index) : index;
    openTrackMenu(
      track,
      options.playlist ? { playlist: options.playlist, index: playlistIndex } : {},
    );
  });
  menu.addEventListener('keydown', (event) => event.stopPropagation());
  end.append(menu);
  row.append(end);
  return row;
}

function trackTable(tracks, list, options = {}) {
  const showAlbum = options.showAlbum !== false;
  const table = el('div', showAlbum ? 'table' : 'table no-album');
  const head = el('div', 'table-head');
  head.append(
    el('span', 'col-index', '#'),
    el('span', 'col-title', t('web-title-column')),
  );
  if (showAlbum) {
    head.append(el('span', 'col-album', t('web-album-column')));
  }
  head.append(el('span', 'row-length', t('web-length-column')));
  table.append(head);
  tracks.forEach((track, index) => table.append(trackRow(track, index, list, options)));
  return table;
}

function section(titleKey, children) {
  const node = el('section', 'section');
  node.append(el('h2', 'section-title', t(titleKey)), ...children);
  return node;
}

function pageNode(titleKey, children) {
  const page = el('div', 'page');
  if (titleKey) {
    page.append(el('h1', 'page-title', t(titleKey)));
  }
  page.append(...children);
  return page;
}

function settingsChoice(field, value, label) {
  const chosen = state.settings[field] === value;
  const button = el('button', 'settings-option', label);
  button.type = 'button';
  button.setAttribute('aria-pressed', chosen ? 'true' : 'false');
  button.addEventListener('click', () => {
    saveSettings({ [field]: value });
  });
  return button;
}

const EQUALIZER_BANDS = ['31', '62', '125', '250', '500', '1k', '2k', '4k', '8k', '16k'];

async function saveEqualizer(patch = null) {
  if (patch) {
    state.equalizer = { ...state.equalizer, ...patch };
  }
  try {
    const res = await api('/api/equalizer', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(state.equalizer),
    });
    if (res.status === 401) {
      showToken();
      return false;
    }
    if (!res.ok) {
      toast('web-error');
      return false;
    }
    state.equalizer = { ...state.equalizer, ...(await res.json()) };
    return true;
  } catch (error) {
    toast('web-offline');
    return false;
  }
}

function scheduleEqualizerSave() {
  clearTimeout(state.equalizerTimer);
  state.equalizerTimer = setTimeout(() => saveEqualizer(), 180);
}

function equalizerSliderRow(label, value, min, max, step, onChange) {
  const row = el('div', 'settings-slider-row');
  row.append(el('span', 'settings-slider-label', label));
  const input = el('input', 'settings-slider');
  input.type = 'range';
  input.min = String(min);
  input.max = String(max);
  input.step = String(step);
  input.value = String(Number(value) || 0);
  input.setAttribute('aria-label', label);
  const shown = el('span', 'settings-slider-value', `${Number(input.value) || 0} dB`);
  input.addEventListener('input', () => {
    const next = Number(input.value) || 0;
    shown.textContent = `${next} dB`;
    onChange(next);
    scheduleEqualizerSave();
  });
  row.append(input, shown);
  return row;
}

async function savePlaybackSettings(patch) {
  state.playbackSettings = { ...state.playbackSettings, ...patch };
  try {
    const res = await api('/api/playback-settings', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(state.playbackSettings),
    });
    if (res.status === 401) {
      showToken();
      return;
    }
    if (!res.ok) {
      toast('web-error');
      return;
    }
    state.playbackSettings = {
      ...state.playbackSettings,
      ...(await res.json()),
    };
    renderView();
  } catch (error) {
    toast('web-offline');
  }
}

function formatBytes(bytes) {
  const value = Number(bytes) || 0;
  if (value < 1024) return `${value} B`;
  if (value < 1024 * 1024) return `${(value / 1024).toFixed(1)} KB`;
  if (value < 1024 * 1024 * 1024) return `${(value / (1024 * 1024)).toFixed(1)} MB`;
  return `${(value / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

async function rescanLibraryFromSettings() {
  try {
    const res = await api('/api/tracks/refresh', { method: 'POST' });
    if (res.status === 401) {
      showToken();
      return;
    }
    if (!res.ok) {
      toast('web-error');
      return;
    }
    applyLibrary(await res.json());
    const storageRes = await api('/api/storage');
    if (storageRes.ok) {
      state.storage = { ...state.storage, ...(await storageRes.json()) };
    }
    renderPins();
    renderView();
    renderQueue();
    updateCurrentMarkers();
    updateNowUi();
  } catch (error) {
    toast('web-offline');
  }
}

function storageSettingsGroup() {
  const group = el('section', 'settings-group');
  group.append(el('h2', 'settings-group-title', t('web-storage')));
  const rows = [
    [t('web-storage-root'), state.storage.root || state.localRoot || t('web-folder-root')],
    [t('web-storage-tracks'), String(state.storage.local_tracks || 0)],
    [t('web-storage-library'), formatBytes(state.storage.library_bytes)],
    [t('web-storage-covers'), formatBytes(state.storage.covers_bytes)],
    [t('web-storage-state'), `${state.storage.state_path || ''} · ${formatBytes(state.storage.state_bytes)}`],
  ];
  for (const [label, value] of rows) {
    const row = el('div', 'storage-row');
    row.append(el('span', 'storage-label', label), el('span', 'storage-value', value));
    group.append(row);
  }
  const actions = el('div', 'settings-options');
  const choose = el('button', 'settings-option', t('web-choose-folder'));
  choose.type = 'button';
  choose.addEventListener('click', () => openFolderPicker());
  const rescan = el('button', 'settings-option', t('web-storage-rescan'));
  rescan.type = 'button';
  rescan.addEventListener('click', () => rescanLibraryFromSettings());
  actions.append(choose, rescan);
  group.append(actions);
  return group;
}

async function postScrobbleAction(action, service, fields = {}) {
  try {
    const res = await api('/api/scrobble/action', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ action, service, fields }),
    });
    if (res.status === 401) {
      showToken();
      return false;
    }
    if (!res.ok) {
      toast('web-error');
      return false;
    }
    state.scrobbleServices = (await res.json()).services || [];
    renderView();
    return true;
  } catch (error) {
    toast('web-offline');
    return false;
  }
}

function openScrobbleDialog(service) {
  const fields = {
    keys: [
      ['key', 'web-scrobble-key'],
      ['secret', 'web-scrobble-secret'],
    ],
    token: [
      ['token', 'web-scrobble-token'],
      ['server', 'web-scrobble-server'],
    ],
    server: [
      ['url', 'web-scrobble-url'],
      ['key', 'web-scrobble-key'],
    ],
    password: [
      ['identifier', 'web-scrobble-identifier'],
      ['password', 'web-scrobble-password'],
    ],
  }[service.link] || [];
  openDialog({
    title: t(`web-scrobble-${service.id}`),
    message: service.link === 'browser' ? t('web-scrobble-browser-hint') : null,
    inputLabel: null,
    confirmLabel: t('web-scrobble-connect'),
    onSubmit: (values) => postScrobbleAction('connect', service.id, values),
  });
  if (fields.length === 0) {
    return;
  }
  const extra = $('dialog-extra');
  extra.replaceChildren();
  extra.hidden = false;
  for (const [name, key] of fields) {
    const wrap = el('label', 'dialog-field');
    wrap.append(el('span', null, t(key)));
    const input = el('input');
    input.type = name === 'secret' || name === 'password' || name === 'token' ? 'password' : 'text';
    input.autocomplete = 'off';
    input.dataset.field = name;
    wrap.append(input);
    extra.append(wrap);
  }
  requestAnimationFrame(() => extra.querySelector('input')?.focus());
}

function scrobbleSettingsGroup() {
  const group = el('section', 'settings-group');
  group.append(el('h2', 'settings-group-title', t('web-scrobble')));
  for (const service of state.scrobbleServices) {
    const row = el('div', 'storage-row');
    const label = el('span', 'storage-label', t(`web-scrobble-${service.id}`));
    const status = el(
      'span',
      'storage-value',
      service.linked ? service.name || t('web-connected') : t('web-source-disconnected'),
    );
    row.append(label, status);
    group.append(row);
    const actions = el('div', 'settings-options');
    if (service.linked) {
      const disconnect = el('button', 'settings-option danger', t('web-scrobble-disconnect'));
      disconnect.type = 'button';
      disconnect.addEventListener('click', () =>
        postScrobbleAction('disconnect', service.id),
      );
      actions.append(disconnect);
    } else if (service.link === 'browser') {
      const connect = el('button', 'settings-option', t('web-scrobble-connect'));
      connect.type = 'button';
      connect.addEventListener('click', () =>
        postScrobbleAction('connect', service.id),
      );
      actions.append(connect);
    } else {
      const connect = el('button', 'settings-option', t('web-scrobble-connect'));
      connect.type = 'button';
      connect.addEventListener('click', () => openScrobbleDialog(service));
      actions.append(connect);
    }
    if (actions.childElementCount > 0) {
      group.append(actions);
    }
  }
  return group;
}

async function postDesktopSettings(partial) {
  state.desktopSettings = { ...state.desktopSettings, ...partial };
  try {
    const res = await api('/api/desktop-settings', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(state.desktopSettings),
    });
    if (res.ok) {
      state.desktopSettings = { ...state.desktopSettings, ...(await res.json()) };
    } else if (res.status === 401) {
      showToken();
    } else {
      toast('web-error');
    }
  } catch (error) {
    toast('web-offline');
  }
  renderView();
}

function desktopSettingsGroup() {
  const group = el('section', 'settings-group');
  group.append(el('h2', 'settings-group-title', t('web-desktop')));
  const note = el('p', 'settings-note', t('web-desktop-note'));
  group.append(note);
  const options = el('div', 'settings-options');
  for (const [field, onKey, offKey] of [
    ['discord_presence', 'web-discord-on', 'web-discord-off'],
    ['discord_show_paused', 'web-discord-paused-on', 'web-discord-paused-off'],
    ['discord_show_album', 'web-discord-album-on', 'web-discord-album-off'],
  ]) {
    const on = Boolean(state.desktopSettings[field]);
    const button = el('button', 'settings-option', t(on ? onKey : offKey));
    button.type = 'button';
    button.setAttribute('aria-pressed', on ? 'true' : 'false');
    button.addEventListener('click', () => postDesktopSettings({ [field]: !on }));
    options.append(button);
  }
  group.append(options);
  return group;
}

function playbackSettingsGroup() {
  const group = el('section', 'settings-group');
  group.append(el('h2', 'settings-group-title', t('web-playback')));
  const fadeRow = el('div', 'settings-slider-row');
  fadeRow.append(el('span', 'settings-slider-label', t('web-crossfade')));
  const fadeInput = el('input', 'settings-slider');
  fadeInput.type = 'range';
  fadeInput.min = '0';
  fadeInput.max = '12000';
  fadeInput.step = '500';
  fadeInput.value = String(Number(state.playbackSettings.crossfade_ms) || 0);
  fadeInput.setAttribute('aria-label', t('web-crossfade'));
  const fadeValue = el('span', 'settings-slider-value', `${(Number(fadeInput.value) || 0) / 1000}s`);
  fadeInput.addEventListener('input', () => {
    const value = Number(fadeInput.value) || 0;
    state.playbackSettings.crossfade_ms = value;
    fadeValue.textContent = `${value / 1000}s`;
  });
  fadeInput.addEventListener('change', () => {
    savePlaybackSettings({ crossfade_ms: Number(fadeInput.value) || 0 });
  });
  fadeRow.append(fadeInput, fadeValue);
  group.append(fadeRow);
  const options = el('div', 'settings-options');
  for (const [field, onKey, offKey] of [
    ['normalisation', 'web-normalisation-on', 'web-normalisation-off'],
    ['gapless', 'web-gapless-on', 'web-gapless-off'],
  ]) {
    const on = Boolean(state.playbackSettings[field]);
    const button = el('button', 'settings-option', t(on ? onKey : offKey));
    button.type = 'button';
    button.setAttribute('aria-pressed', on ? 'true' : 'false');
    if (on) button.classList.add('active');
    button.addEventListener('click', () =>
      savePlaybackSettings({ [field]: !on }),
    );
    options.append(button);
  }
  group.append(options);
  return group;
}

function equalizerGroup() {
  const group = el('section', 'settings-group equalizer-group');
  const titleRow = el('div', 'page-heading');
  titleRow.append(el('h2', 'settings-group-title', t('web-equalizer')));
  const enabled = el('button', 'pill', t(state.equalizer.enabled ? 'web-equalizer-on' : 'web-equalizer-off'));
  enabled.type = 'button';
  enabled.setAttribute('aria-pressed', state.equalizer.enabled ? 'true' : 'false');
  enabled.addEventListener('click', async () => {
    const on = !state.equalizer.enabled;
    await saveEqualizer({ enabled: on });
    renderView();
  });
  titleRow.append(enabled);
  group.append(titleRow);
  group.append(
    equalizerSliderRow(
      t('web-equalizer-preamp'),
      state.equalizer.preamp_db,
      -30,
      12,
      1,
      (value) => {
        state.equalizer.preamp_db = value;
      },
    ),
  );
  for (let band = 0; band < EQUALIZER_BANDS.length; band += 1) {
    group.append(
      equalizerSliderRow(
        `${EQUALIZER_BANDS[band]} Hz`,
        state.equalizer.bands[band] || 0,
        -24,
        24,
        1,
        (value) => {
          const bands = [...state.equalizer.bands];
          while (bands.length < 10) bands.push(0);
          bands[band] = value;
          state.equalizer.bands = bands;
        },
      ),
    );
  }
  const profileRow = el('div', 'settings-options equalizer-profiles');
  const select = el('select');
  select.setAttribute('aria-label', t('web-equalizer-profiles'));
  const none = el('option', null, t('web-equalizer-profile-none'));
  none.value = '';
  select.append(none);
  for (const profile of state.equalizer.profiles || []) {
    const option = el('option', null, profile.name);
    option.value = profile.name;
    select.append(option);
  }
  const apply = el('button', 'settings-option', t('web-equalizer-apply'));
  apply.type = 'button';
  apply.addEventListener('click', async () => {
    const chosen = (state.equalizer.profiles || []).find((p) => p.name === select.value);
    if (!chosen) return;
    await saveEqualizer({
      preamp_db: chosen.preamp_db,
      bands: chosen.bands,
    });
    renderView();
  });
  const remove = el('button', 'settings-option danger', t('web-equalizer-delete'));
  remove.type = 'button';
  remove.addEventListener('click', async () => {
    const chosen = select.value;
    if (!chosen) return;
    await saveEqualizer({
      profiles: (state.equalizer.profiles || []).filter((p) => p.name !== chosen),
    });
    renderView();
  });
  profileRow.append(select, apply, remove);
  group.append(profileRow);
  const nameRow = el('div', 'settings-options');
  const name = el('input', 'equalizer-name');
  name.type = 'text';
  name.maxLength = 60;
  name.placeholder = t('web-equalizer-profile-name');
  name.setAttribute('aria-label', t('web-equalizer-profile-name'));
  const storeButton = el('button', 'settings-option', t('web-equalizer-save'));
  storeButton.type = 'button';
  storeButton.addEventListener('click', async () => {
    const label = name.value.trim();
    if (!label) {
      toast('web-error');
      return;
    }
    const profiles = (state.equalizer.profiles || []).filter((p) => p.name !== label);
    profiles.push({
      name: label,
      preamp_db: state.equalizer.preamp_db,
      bands: [...state.equalizer.bands],
    });
    await saveEqualizer({ profiles });
    renderView();
  });
  nameRow.append(name, storeButton);
  group.append(nameRow);
  return group;
}

function settingsGroup(titleKey, field, choices) {
  const group = el('section', 'settings-group');
  group.append(el('h2', 'settings-group-title', t(titleKey)));
  const options = el('div', 'settings-options');
  for (const [value, labelKey] of choices) {
    options.append(settingsChoice(field, value, t(labelKey)));
  }
  group.append(options);
  return group;
}

function settingsSlider(labelKey, field, max, suffix) {
  const row = el('div', 'settings-slider-row');
  const label = el('span', 'settings-slider-label', t(labelKey));
  const input = el('input', 'settings-slider');
  input.type = 'range';
  input.min = '0';
  input.max = String(max);
  input.step = '1';
  input.value = String(Number(state.settings[field]) || 0);
  input.setAttribute('aria-label', t(labelKey));
  const value = el('span', 'settings-slider-value', `${input.value}${suffix}`);
  input.addEventListener('input', () => {
    state.settings[field] = Number(input.value);
    value.textContent = `${input.value}${suffix}`;
    applyWallpaper();
  });
  input.addEventListener('change', () => {
    state.settings[field] = Number(input.value);
    saveSettings({ [field]: Number(input.value) });
  });
  row.append(label, input, value);
  return row;
}

function backgroundGroup() {
  const group = el('section', 'settings-group');
  group.append(el('h2', 'settings-group-title', t('web-background')));
  const actions = el('div', 'settings-options');
  const file = el('input');
  file.type = 'file';
  file.accept = 'image/png,image/jpeg,image/gif,image/webp,image/avif';
  file.hidden = true;
  file.id = 'wallpaper-file';
  file.addEventListener('change', () => {
    const chosen = file.files && file.files[0];
    if (chosen) {
      chooseBackgroundFile(chosen);
    }
  });
  const choose = el(
    'button',
    'settings-option',
    t(state.background ? 'web-wallpaper-change' : 'web-wallpaper-choose'),
  );
  choose.type = 'button';
  choose.addEventListener('click', () => file.click());
  actions.append(choose);
  if (state.background) {
    const clear = el('button', 'settings-option danger', t('web-wallpaper-clear'));
    clear.type = 'button';
    clear.addEventListener('click', () => saveBackground(null));
    actions.append(clear);
  }
  actions.append(file);
  group.append(actions);
  group.append(
    settingsSlider('web-wallpaper-opacity', 'background_opacity', 100, '%'),
    settingsSlider('web-wallpaper-blur', 'background_blur', 24, 'px'),
  );
  return group;
}

function moveSidebarRoute(route, delta) {
  const group = Object.values(SIDEBAR_GROUPS).find((items) => items.includes(route));
  if (!group) {
    return;
  }
  const order = sidebarOrder();
  const inside = order.filter((id) => group.includes(id));
  const index = inside.indexOf(route);
  const target = index + delta;
  if (target < 0 || target >= inside.length) {
    return;
  }
  const next = order.slice();
  const other = inside[target];
  const at = next.indexOf(route);
  const withOther = next.indexOf(other);
  next[at] = other;
  next[withOther] = route;
  saveSettings({ sidebar_order: next });
}

function setSidebarRouteVisible(route, visible) {
  const hidden = sidebarHidden();
  if (visible) {
    hidden.delete(route);
  } else {
    hidden.add(route);
  }
  saveSettings({ sidebar_hidden: [...hidden] });
}

function renderCustomizePage() {
  const page = el('div', 'page customize-page');
  const heading = el('div', 'page-heading');
  heading.append(el('h1', 'page-title', t('web-customize')));
  const actions = el('div', 'page-actions');
  const restore = el('button', 'pill');
  restore.type = 'button';
  restore.textContent = t('web-customize-restore');
  restore.addEventListener('click', () =>
    saveSettings({ sidebar_order: [], sidebar_hidden: [], sidebar_pins: true }),
  );
  const done = el('button', 'pill');
  done.type = 'button';
  done.textContent = t('web-customize-done');
  done.addEventListener('click', () => navigate('#/settings'));
  actions.append(restore, done);
  heading.append(actions);
  page.append(heading);
  page.append(el('p', 'song-note', t('web-customize-detail')));
  const hidden = sidebarHidden();
  const groups = [
    ['main', 'web-customize-main'],
    ['library', 'web-library-heading'],
    ['app', 'web-app-heading'],
  ];
  for (const [group, labelKey] of groups) {
    const order = sidebarOrder().filter((id) => SIDEBAR_GROUPS[group].includes(id));
    const list = el('div', 'customize-list');
    order.forEach((route, index) => {
      const row = el('div', 'customize-row');
      const label = el('label', 'customize-label');
      const checkbox = el('input');
      checkbox.type = 'checkbox';
      checkbox.checked = !hidden.has(route);
      checkbox.disabled = !sidebarAllowed(route);
      checkbox.addEventListener('change', () =>
        setSidebarRouteVisible(route, checkbox.checked),
      );
      const name = t(SIDEBAR_LABELS[route] || route);
      label.append(checkbox, el('span', null, name));
      if (!sidebarAllowed(route)) {
        label.append(el('span', 'customize-unavailable', t('web-customize-unavailable')));
      }
      const controls = el('div', 'customize-controls');
      const up = el('button', 'action-button');
      up.type = 'button';
      up.textContent = '↑';
      const upLabel = t('web-move-up');
      up.setAttribute('aria-label', upLabel);
      up.setAttribute('title', upLabel);
      up.disabled = index === 0;
      up.addEventListener('click', () => moveSidebarRoute(route, -1));
      const down = el('button', 'action-button');
      down.type = 'button';
      down.textContent = '↓';
      const downLabel = t('web-move-down');
      down.setAttribute('aria-label', downLabel);
      down.setAttribute('title', downLabel);
      down.disabled = index === order.length - 1;
      down.addEventListener('click', () => moveSidebarRoute(route, 1));
      controls.append(up, down);
      row.append(label, controls);
      list.append(row);
    });
    page.append(sectionText(t(labelKey), [list]));
  }
  const pinsWrap = el('div', 'customize-list');
  const pinsRow = el('div', 'customize-row');
  const pinsLabel = el('label', 'customize-label');
  const pinsCheck = el('input');
  pinsCheck.type = 'checkbox';
  pinsCheck.checked = state.settings.sidebar_pins !== false;
  pinsCheck.addEventListener('change', () =>
    saveSettings({ sidebar_pins: pinsCheck.checked }),
  );
  pinsLabel.append(pinsCheck, el('span', null, t('web-customize-pins')));
  pinsRow.append(pinsLabel);
  pinsWrap.append(pinsRow);
  page.append(sectionText(t('web-customize-pins-section'), [pinsWrap]));
  return page;
}

function renderSettingsPage() {
  const page = el('div', 'page settings-page');
  page.append(el('h1', 'page-title', t('web-settings')));
  const customize = el('button', 'pill customize-link');
  customize.type = 'button';
  customize.append(icon('settings'), el('span', null, t('web-customize')));
  customize.addEventListener('click', () => navigate('#/customize'));
  page.append(customize);
  page.append(
    localFolderGroup(),
    storageSettingsGroup(),
    playbackSettingsGroup(),
    desktopSettingsGroup(),
    scrobbleSettingsGroup(),
    equalizerGroup(),
    settingsGroup('web-language', 'language', [
      ['system', 'web-language-system'],
      ['en-US', 'web-language-english'],
      ['de', 'web-language-german'],
      ['es', 'web-language-spanish'],
      ['ca', 'web-language-catalan'],
      ['fr', 'web-language-french'],
      ['it', 'web-language-italian'],
      ['id', 'web-language-indonesian'],
      ['ja', 'web-language-japanese'],
      ['ko', 'web-language-korean'],
      ['ru', 'web-language-russian'],
      ['uk', 'web-language-ukrainian'],
      ['pl', 'web-language-polish'],
      ['cs', 'web-language-czech'],
      ['pt-BR', 'web-language-portuguese-br'],
      ['pt-PT', 'web-language-portuguese-pt'],
      ['zh-CN', 'web-language-chinese-cn'],
      ['zh-TW', 'web-language-chinese-tw'],
      ['tr', 'web-language-turkish'],
      ['sq', 'web-language-albanian'],
      ['vi', 'web-language-vietnamese'],
      ['fa', 'web-language-persian'],
    ]),
    settingsGroup('web-theme', 'theme', [
      ['system', 'web-theme-system'],
      ['light', 'web-theme-light'],
      ['dark', 'web-theme-dark'],
    ]),
    backgroundGroup(),
    settingsGroup('web-font', 'font', [
      ['system', 'web-font-system'],
      ['serif', 'web-font-serif'],
      ['mono', 'web-font-mono'],
    ]),
    settingsGroup('web-corners', 'rounding', [
      ['square', 'web-corners-square'],
      ['subtle', 'web-corners-subtle'],
      ['rounded', 'web-corners-rounded'],
      ['round', 'web-corners-round'],
    ]),
    settingsGroup('web-row-size', 'density', [
      ['compact', 'web-row-compact'],
      ['regular', 'web-row-regular'],
      ['spacious', 'web-row-spacious'],
    ]),
  );
  return page;
}

function emptyNode(key) {
  return el('p', 'empty', t(key));
}

function menuButton(action, className = 'card-menu') {
  const menu = el('button', className);
  menu.type = 'button';
  menu.append(icon('ellipsis'));
  const label = t('web-more');
  menu.setAttribute('aria-label', label);
  menu.setAttribute('title', label);
  menu.addEventListener('click', (event) => {
    event.preventDefault();
    event.stopPropagation();
    action();
  });
  return menu;
}

function cardShell(card, openMenu) {
  const shell = el('div', 'card-shell');
  shell.append(card);
  if (openMenu) {
    shell.append(menuButton(openMenu, 'card-menu'));
  }
  return shell;
}

function albumCard(album) {
  const card = el('a', 'card');
  card.href = `#/album/${encodeURIComponent(album.id)}`;
  card.append(coverEl('cover-card', coverKey(album.name), album.cover));
  card.append(el('span', 'card-title', album.name));
  const sub = [album.artists, album.year ? String(album.year) : ''].filter(Boolean).join(' · ');
  card.append(el('span', 'card-sub', sub || t('web-album-label')));
  return cardShell(card, () => openAlbumMenu(album));
}

function artistCard(artist) {
  const card = el('a', 'card');
  card.href = `#/artist/${encodeURIComponent(artist.id)}`;
  card.append(coverEl('cover-card cover-avatar', coverKey(artist.name), artist.cover));
  card.append(el('span', 'card-title', artist.name));
  card.append(el('span', 'card-sub', t('web-artist-label')));
  return cardShell(card, () => openArtistMenu(artist));
}

function playlistCard(playlist) {
  const card = el('a', 'card');
  card.href = `#/playlist/${encodeURIComponent(playlist.id)}`;
  const firstTrack = playlistTracks(playlist)[0];
  const cover = playlist.cover || (firstTrack ? firstTrack.cover : null);
  card.append(coverEl('cover-card', coverKey(playlist.name), cover));
  card.append(el('span', 'card-title', playlist.name));
  const label =
    playlist.source === 'youtube' ? t('web-source-youtube') : t('web-playlist-label');
  card.append(el('span', 'card-sub', label));
  const shell = cardShell(
    card,
    playlistHasMenu(playlist) ? () => openPlaylistMenu(playlist) : null,
  );
  if (playlistEditable(playlist)) {
    bindTrackDropZone(shell, (payload) => {
      const ids = payload.kind === 'tracks' ? payload.ids : payload.trackId ? [payload.trackId] : [];
      if (ids.length > 0) {
        addTracksToPlaylist(playlist.id, ids);
      }
    });
  }
  return shell;
}

function cardGrid(items) {
  const grid = el('div', 'card-grid');
  grid.append(...items);
  return grid;
}

function recentRow(track) {
  const row = el('button', 'recent-row');
  row.type = 'button';
  row.append(coverEl('cover-thumb', coverKey(track.album || track.title), track.cover));
  const meta = el('div', 'row-meta');
  meta.append(el('span', 'row-title', track.title));
  if (track.artists) {
    meta.append(el('span', 'row-artist', track.artists));
  }
  row.append(meta);
  row.addEventListener('click', () => playFromList(null, track.id));
  return row;
}

/* ---- views ---- */

function applyBrowseItems(items) {
  for (const item of items) {
    if (!item || !item.type) {
      continue;
    }
    if (item.type === 'track' && item.track) {
      const track = normalizeTrack(item.track);
      if (track.id) {
        state.trackById.set(track.id, track);
      }
    } else if (item.type === 'album' && item.album) {
      const album = normalizeAlbum(item.album);
      if (album.id && !state.albumById.has(album.id)) {
        state.albumById.set(album.id, album);
        state.albums.push(album);
        state.albumTracksById.set(album.id, []);
      }
    } else if (item.type === 'artist' && item.artist) {
      const artist = normalizeArtist(item.artist);
      if (artist.id && !state.artistById.has(artist.id)) {
        state.artistById.set(artist.id, artist);
        state.artists.push(artist);
        state.artistTracksById.set(artist.id, []);
      }
    } else if (item.type === 'playlist' && item.playlist) {
      const playlist = normalizePlaylist(item.playlist);
      if (playlist.id && !state.playlistById.has(playlist.id)) {
        state.playlistById.set(playlist.id, playlist);
        state.playlists.push(playlist);
      }
    }
  }
}

function applyHomeFeed(data) {
  const items = [
    ...(Array.isArray(data.listen_again) ? data.listen_again : []),
    ...(Array.isArray(data.sections) ? data.sections.flatMap((section) => section.items || []) : []),
  ];
  for (const raw of Array.isArray(data.quick_picks) ? data.quick_picks : []) {
    const track = normalizeTrack(raw);
    if (track.id) {
      state.trackById.set(track.id, track);
    }
  }
  applyBrowseItems(items);
}

async function fetchHomeFeed() {
  const request = (state.homeFeedRequest = (state.homeFeedRequest || 0) + 1);
  try {
    const res = await api('/api/home');
    if (request !== state.homeFeedRequest) {
      return;
    }
    if (res.status === 401) {
      showToken();
      state.homeFeed = { loading: false, data: null, error: true };
      return;
    }
    if (!res.ok) {
      state.homeFeed = { loading: false, data: null, error: true };
    } else {
      const data = await res.json();
      applyHomeFeed(data);
      state.homeFeed = { loading: false, data, error: false };
    }
  } catch (error) {
    if (request !== state.homeFeedRequest) {
      return;
    }
    state.homeFeed = { loading: false, data: null, error: true };
  }
  if (parseRoute().name === 'home') {
    const scroll = viewNode.scrollTop;
    renderView();
    viewNode.scrollTop = scroll;
  }
}

function homeTrackCard(track) {
  const card = el('button', 'card');
  card.type = 'button';
  card.append(coverEl('cover-card', coverKey(track.album || track.title), track.cover));
  card.append(el('span', 'card-title', track.title));
  card.append(el('span', 'card-sub', track.artists || t('web-artist-label')));
  card.addEventListener('click', () => playFromList(null, track.id));
  return cardShell(card, () => openTrackMenu(track));
}

function normalizeGenre(raw) {
  return {
    id: String(raw.id ?? ''),
    name: raw.name || '',
    cover: raw.cover || null,
  };
}

function genreCard(genre) {
  const card = el('a', 'card');
  card.href = `#/genre/${encodeURIComponent(genre.id)}`;
  card.append(coverEl('cover-card', coverKey(genre.name), genre.cover));
  card.append(el('span', 'card-title', genre.name));
  card.append(el('span', 'card-sub', t('web-genre-label')));
  return card;
}

function homeItemCard(item) {
  if (!item || !item.type) {
    return null;
  }
  if (item.type === 'track' && item.track) {
    const id = String(item.track.id ?? '');
    const track = state.trackById.get(id) || normalizeTrack(item.track);
    return homeTrackCard(track);
  }
  if (item.type === 'album' && item.album) {
    const id = String(item.album.id ?? '');
    return albumCard(state.albumById.get(id) || normalizeAlbum(item.album));
  }
  if (item.type === 'artist' && item.artist) {
    const id = String(item.artist.id ?? '');
    return artistCard(state.artistById.get(id) || normalizeArtist(item.artist));
  }
  if (item.type === 'playlist' && item.playlist) {
    const id = String(item.playlist.id ?? '');
    return playlistCard(state.playlistById.get(id) || normalizePlaylist(item.playlist));
  }
  if (item.type === 'genre' && item.genre) {
    return genreCard(item.genre);
  }
  return null;
}

function shelfRow(items) {
  const row = el('div', 'shelf-scroll');
  for (const item of items) {
    const card = homeItemCard(item);
    if (card) {
      row.append(card);
    }
  }
  return row;
}

function providerSection(title, items) {
  const node = el('section', 'section');
  node.append(el('h2', 'section-title', title), shelfRow(items));
  return node;
}

function renderHome() {
  let needsFetch = false;
  if (!state.homeFeed.data && !state.homeFeed.loading && !state.homeFeed.error) {
    state.homeFeed = { loading: true, data: null, error: false };
    needsFetch = true;
  }
  if (needsFetch) {
    fetchHomeFeed();
  }
  const children = [];
  const feed = state.homeFeed.data;
  if (feed) {
    applyHomeFeed(feed);
    const picks = Array.isArray(feed.quick_picks) ? feed.quick_picks : [];
    if (picks.length > 0) {
      children.push(
        section('web-quick-picks', [
          shelfRow(picks.map((track) => ({ type: 'track', track }))),
        ]),
      );
    }
    const listenAgain = Array.isArray(feed.listen_again) ? feed.listen_again : [];
    if (listenAgain.length > 0) {
      children.push(section('web-listen-again', [shelfRow(listenAgain)]));
    }
    for (const sectionData of Array.isArray(feed.sections) ? feed.sections : []) {
      if (Array.isArray(sectionData.items) && sectionData.items.length > 0) {
        children.push(providerSection(sectionData.title || '', sectionData.items));
      }
    }
  }
  const recentTracks = state.history
    .map(historyTrack)
    .filter(Boolean)
    .slice(0, 6);
  if (state.tracks.length > 0 && recentTracks.length > 0) {
    const grid = el('div', 'recent-grid');
    recentTracks.forEach((track) => grid.append(recentRow(track)));
    children.push(section('web-recently-played', [grid]));
  }
  const albums = state.albums;
  if (state.tracks.length > 0 && albums.length > 0) {
    children.push(section('web-albums', [cardGrid(albums.slice(0, 8).map(albumCard))]));
  }
  const artists = state.artists;
  if (state.tracks.length > 0 && artists.length > 0) {
    children.push(section('web-artists', [cardGrid(artists.slice(0, 8).map(artistCard))]));
  }
  if (state.tracks.length > 0 && state.playlists.length > 0) {
    children.push(
      section('web-playlists', [cardGrid(state.playlists.slice(0, 8).map(playlistCard))]),
    );
  }
  if (children.length === 0) {
    if (!state.homeFeed.loading && state.tracks.length === 0) {
      children.push(emptyNode('web-empty-home'));
      const connect = el('button', 'pill', t('web-connect-source'));
      connect.type = 'button';
      connect.addEventListener('click', () => {
        navigate('#/sources');
      });
      const wrap = el('div', 'empty-actions');
      wrap.append(connect);
      children.push(wrap);
    } else if (state.homeFeed.loading) {
      children.push(el('p', 'song-note', t('web-loading')));
    } else if (state.tracks.length > 0) {
      children.push(section('web-songs', [trackTable(state.tracks.slice(0, 8), null)]));
    } else {
      children.push(emptyNode('web-empty-home'));
    }
  }
  return pageNode('web-home', children);
}

function featuredCard(featured) {
  const card = homeItemCard(featured.item);
  if (!card) {
    return null;
  }
  const wrap = el('div', 'featured-card');
  if (featured.badge) {
    wrap.append(el('span', 'featured-badge', featured.badge));
  }
  wrap.append(card);
  return wrap;
}

function renderPicksPage() {
  let needsFetch = false;
  if (!state.picksPage.data && !state.picksPage.loading && !state.picksPage.error) {
    state.picksPage = { loading: true, data: null, error: false };
    needsFetch = true;
  }
  if (needsFetch) {
    fetchPicksPage();
  }
  const page = el('div', 'page');
  page.append(el('h1', 'page-title', t('web-editors-picks')));
  const picks = state.picksPage;
  if (picks.loading) {
    page.append(el('p', 'song-note', t('web-loading')));
    return page;
  }
  if (!picks.data) {
    page.append(emptyNode('web-picks-empty'));
    return page;
  }
  const data = picks.data;
  for (const featured of Array.isArray(data.featured) ? data.featured : []) {
    applyBrowseItems([featured.item]);
  }
  const featuredCards = (Array.isArray(data.featured) ? data.featured : [])
    .map(featuredCard)
    .filter(Boolean);
  if (featuredCards.length > 0) {
    const grid = el('div', 'featured-grid');
    grid.append(...featuredCards);
    page.append(grid);
  }
  let sections = 0;
  for (const sectionData of Array.isArray(data.sections) ? data.sections : []) {
    if (!Array.isArray(sectionData.items) || sectionData.items.length === 0) {
      continue;
    }
    applyBrowseItems(sectionData.items);
    page.append(providerSection(sectionData.title || '', sectionData.items));
    sections += 1;
  }
  if (featuredCards.length === 0 && sections === 0) {
    page.append(emptyNode('web-picks-empty'));
  }
  return page;
}

async function fetchPicksPage() {
  const request = (state.picksPageRequest = (state.picksPageRequest || 0) + 1);
  try {
    const res = await api('/api/editors-picks');
    if (request !== state.picksPageRequest) {
      return;
    }
    if (!res.ok) {
      state.picksPage = { loading: false, data: null, error: true };
    } else {
      const data = await res.json();
      state.picksPage = { loading: false, data, error: false };
    }
  } catch (error) {
    if (request !== state.picksPageRequest) {
      return;
    }
    state.picksPage = { loading: false, data: null, error: true };
  }
  if (parseRoute().name === 'picks') {
    const scroll = viewNode.scrollTop;
    renderView();
    viewNode.scrollTop = scroll;
  }
}

function releaseKindOf(album) {
  const kind = String(album.release_type || 'Album').toLowerCase();
  if (kind === 'single' || kind === 'ep') {
    return 'single';
  }
  if (kind === 'compilation') {
    return 'compilation';
  }
  return 'album';
}

function renderReleasesPage() {
  let needsFetch = false;
  if (!state.releasesPage.data && !state.releasesPage.loading && !state.releasesPage.error) {
    state.releasesPage = { loading: true, data: null, error: false };
    needsFetch = true;
  }
  if (needsFetch) {
    fetchReleasesPage();
  }
  const page = el('div', 'page');
  page.append(el('h1', 'page-title', t('web-releases')));
  const releases = state.releasesPage;
  if (releases.loading) {
    page.append(el('p', 'song-note', t('web-loading')));
    return page;
  }
  if (!releases.data) {
    page.append(emptyNode('web-releases-empty'));
    return page;
  }
  const albums = Array.isArray(releases.data.albums) ? releases.data.albums : [];
  const filters = [
    ['all', 'web-releases-filter-all'],
    ['album', 'web-releases-filter-albums'],
    ['single', 'web-releases-filter-singles'],
    ['compilation', 'web-releases-filter-compilations'],
  ];
  const active = state.releaseFilter || 'all';
  const pills = el('div', 'release-filters');
  for (const [value, labelKey] of filters) {
    const button = el('button', 'pill');
    button.type = 'button';
    button.textContent = t(labelKey);
    button.setAttribute('aria-pressed', active === value ? 'true' : 'false');
    button.addEventListener('click', () => {
      state.releaseFilter = value;
      renderView();
    });
    pills.append(button);
  }
  page.append(pills);
  const shown = albums.filter((album) => active === 'all' || releaseKindOf(album) === active);
  if (shown.length === 0) {
    page.append(emptyNode('web-releases-empty'));
    return page;
  }
  const groups = new Map();
  for (const album of shown) {
    const key = album.year ? String(album.year) : t('web-releases-undated');
    if (!groups.has(key)) {
      groups.set(key, []);
    }
    groups.get(key).push(album);
  }
  for (const [heading, group] of groups) {
    page.append(sectionText(heading, [cardGrid(group.map(albumCard))]));
  }
  return page;
}

function sectionText(title, children) {
  const node = el('section', 'section');
  node.append(el('h2', 'section-title', title), ...children);
  return node;
}

async function fetchReleasesPage() {
  const request = (state.releasesPageRequest = (state.releasesPageRequest || 0) + 1);
  try {
    const res = await api('/api/releases');
    if (request !== state.releasesPageRequest) {
      return;
    }
    if (!res.ok) {
      state.releasesPage = { loading: false, data: null, error: true };
    } else {
      const data = await res.json();
      const albums = (Array.isArray(data.albums) ? data.albums : []).map(normalizeAlbum);
      for (const album of albums) {
        if (!album.id) {
          continue;
        }
        state.albumById.set(album.id, album);
        if (!state.albums.some((known) => known.id === album.id)) {
          state.albums.push(album);
        }
        if (!state.albumTracksById.has(album.id)) {
          state.albumTracksById.set(album.id, []);
        }
      }
      state.releasesPage = { loading: false, data: { ...data, albums }, error: false };
    }
  } catch (error) {
    if (request !== state.releasesPageRequest) {
      return;
    }
    state.releasesPage = { loading: false, data: null, error: true };
  }
  if (parseRoute().name === 'releases') {
    const scroll = viewNode.scrollTop;
    renderView();
    viewNode.scrollTop = scroll;
  }
}

const STATION_ERROR_KEYS = {
  invalid_station_address: 'web-station-address-wrong',
  station_name_missing: 'web-station-name-missing',
  no_stations_found: 'web-stations-none',
  station_not_found: 'web-station-not-found',
};

function applyRadioStations(rawStations) {
  const stations = (Array.isArray(rawStations) ? rawStations : [])
    .map((raw) => {
      const track = normalizeTrack(raw.track || {});
      if (track.id) {
        state.trackById.set(track.id, track);
      }
      return {
        id: String(raw.id ?? ''),
        name: raw.name || '',
        address: raw.address || '',
        homepage: raw.homepage || '',
        cover: raw.cover || track.cover || null,
        track,
      };
    })
    .filter((station) => station.id);
  state.radioStations = { loading: false, loaded: true, error: false, stations };
}

async function fetchRadioStations() {
  const request = (state.radioStationsRequest = (state.radioStationsRequest || 0) + 1);
  try {
    const res = await api('/api/radio/stations');
    if (request !== state.radioStationsRequest) {
      return;
    }
    if (res.status === 401) {
      showToken();
      state.radioStations = { loading: false, loaded: true, error: true, stations: [] };
      return;
    }
    if (!res.ok) {
      state.radioStations = { loading: false, loaded: true, error: true, stations: [] };
    } else {
      const data = await res.json();
      applyRadioStations(data.stations);
    }
  } catch (error) {
    if (request !== state.radioStationsRequest) {
      return;
    }
    state.radioStations = { loading: false, loaded: true, error: true, stations: [] };
  }
  if (parseRoute().name === 'radio') {
    const scroll = viewNode.scrollTop;
    renderView();
    viewNode.scrollTop = scroll;
  }
}

function urlHost(value) {
  try {
    return new URL(value).hostname.replace(/^www\./, '');
  } catch (error) {
    return String(value || '');
  }
}

function stationCaption(station) {
  return urlHost(station.homepage || station.address || '') || t('web-radio');
}

function stationCard(station) {
  const card = el('button', 'card');
  card.type = 'button';
  card.append(coverEl('cover-card', coverKey(station.name), station.cover));
  card.append(el('span', 'card-title', station.name));
  card.append(el('span', 'card-sub', stationCaption(station)));
  card.addEventListener('click', () => playFromList(null, station.track.id));
  return cardShell(card, () => openStationMenu(station));
}

function openStationMenu(station) {
  const items = [
    {
      label: t('web-play'),
      icon: 'play',
      action: () => playFromList(null, station.track.id),
    },
    {
      label: t('web-station-edit'),
      icon: 'settings',
      action: () => openStationDialog(station),
    },
  ];
  if (station.homepage) {
    items.push({
      label: t('web-station-website'),
      icon: 'search',
      action: () => window.open(station.homepage, '_blank', 'noopener,noreferrer'),
    });
  }
  items.push({
    label: t('web-station-remove'),
    icon: 'x',
    danger: true,
    action: () => openRemoveStationDialog(station),
  });
  openSheet(station.name || t('web-radio'), items);
}

function openStationDialog(station = null) {
  const editing = Boolean(station);
  openDialog({
    title: t(editing ? 'web-station-edit-title' : 'web-station-new-title'),
    message: t('web-station-hint'),
    inputLabel: null,
    confirmLabel: t('web-save'),
    onSubmit: (values) => saveStation(values, station),
  });
  const extra = $('dialog-extra');
  extra.replaceChildren();
  extra.hidden = false;
  const fields = [
    ['name', t('web-station-name'), t('web-station-name-placeholder'), station?.name || ''],
    [
      'address',
      t('web-station-address'),
      t('web-station-address-placeholder'),
      station?.address || '',
    ],
    [
      'homepage',
      t('web-station-homepage'),
      t('web-station-homepage-placeholder'),
      station?.homepage || '',
    ],
    [
      'cover',
      t('web-station-cover'),
      t('web-station-cover-placeholder'),
      station?.cover || '',
    ],
  ];
  for (const [field, label, placeholder, value] of fields) {
    const wrap = el('label', 'dialog-field');
    wrap.append(el('span', null, label));
    const input = el('input');
    input.type = 'text';
    input.autocomplete = 'off';
    input.dataset.field = field;
    input.placeholder = placeholder;
    input.value = value;
    wrap.append(input);
    extra.append(wrap);
  }
  requestAnimationFrame(() => extra.querySelector('input')?.focus());
}

async function postRadioAction(payload) {
  try {
    const res = await api('/api/radio/action', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(payload),
    });
    if (res.status === 401) {
      showToken();
      return null;
    }
    if (!res.ok) {
      let key = 'web-error';
      try {
        const data = await res.json();
        key = STATION_ERROR_KEYS[data.error] || key;
      } catch (error) {
        /* use the generic message */
      }
      toast(key);
      return null;
    }
    const data = await res.json();
    applyRadioStations(data.stations || []);
    if (parseRoute().name === 'radio') {
      const scroll = viewNode.scrollTop;
      renderView();
      viewNode.scrollTop = scroll;
    }
    return data;
  } catch (error) {
    toast('web-offline');
    return null;
  }
}

async function saveStation(values, station = null) {
  const name = String(values.name || '').trim();
  const address = String(values.address || '').trim();
  if (!name) {
    toast('web-station-name-missing');
    return;
  }
  if (!/^https?:\/\//i.test(address)) {
    toast('web-station-address-wrong');
    return;
  }
  const body = {
    kind: station ? 'edit' : 'add',
    name,
    address,
    homepage: String(values.homepage || '').trim() || null,
    cover: String(values.cover || '').trim() || null,
  };
  if (station) {
    body.id = station.id;
  }
  const data = await postRadioAction(body);
  if (data) {
    toast(station ? 'web-station-saved' : 'web-station-added');
  }
}

function openRemoveStationDialog(station) {
  openDialog({
    title: t('web-station-remove-title'),
    message: t('web-station-remove-confirm'),
    confirmLabel: t('web-station-remove'),
    danger: true,
    onSubmit: async () => {
      await postRadioAction({ kind: 'remove', id: station.id });
    },
  });
}

function importStations() {
  const input = document.createElement('input');
  input.type = 'file';
  input.accept = '.m3u,.m3u8,.pls,audio/x-mpegurl,audio/x-scpls,text/plain';
  input.hidden = true;
  input.addEventListener('change', async () => {
    const file = input.files && input.files[0];
    input.remove();
    if (!file) {
      return;
    }
    try {
      const text = await file.text();
      const data = await postRadioAction({ kind: 'import', text });
      if (data) {
        toast('web-stations-imported');
      }
    } catch (error) {
      toast('web-error');
    }
  });
  document.body.append(input);
  input.click();
}

async function exportStations(format) {
  try {
    const res = await api(`/api/radio/export?format=${encodeURIComponent(format)}`);
    if (res.status === 401) {
      showToken();
      return;
    }
    if (!res.ok) {
      toast('web-error');
      return;
    }
    const blob = await res.blob();
    const url = URL.createObjectURL(blob);
    const link = el('a');
    link.href = url;
    link.download = `sonora-stations.${format}`;
    link.hidden = true;
    document.body.append(link);
    link.click();
    link.remove();
    setTimeout(() => URL.revokeObjectURL(url), 2000);
    toast('web-stations-exported');
  } catch (error) {
    toast('web-offline');
  }
}

function openExportStationsSheet() {
  openSheet(t('web-station-export'), [
    {
      label: t('web-station-export-m3u'),
      icon: 'list',
      action: () => exportStations('m3u'),
    },
    {
      label: t('web-station-export-pls'),
      icon: 'list-music',
      action: () => exportStations('pls'),
    },
  ]);
}

function renderRadioPage() {
  let needsFetch = false;
  if (!state.radioStations.loaded && !state.radioStations.loading) {
    state.radioStations = { ...state.radioStations, loading: true, error: false };
    needsFetch = true;
  }
  if (needsFetch) {
    fetchRadioStations();
  }
  const page = el('div', 'page');
  const heading = el('div', 'page-heading');
  heading.append(el('h1', 'page-title', t('web-radio')));
  const actions = el('div', 'page-actions');
  const add = el('button', 'pill');
  add.type = 'button';
  add.append(icon('plus'), el('span', null, t('web-station-add')));
  const addLabel = t('web-station-new-title');
  add.setAttribute('aria-label', addLabel);
  add.setAttribute('title', addLabel);
  add.addEventListener('click', () => openStationDialog());
  const importButton = el('button', 'pill');
  importButton.type = 'button';
  importButton.append(icon('list-music'), el('span', null, t('web-station-import')));
  importButton.setAttribute('aria-label', t('web-stations-import'));
  importButton.setAttribute('title', t('web-stations-import'));
  importButton.addEventListener('click', importStations);
  const exportButton = el('button', 'pill');
  exportButton.type = 'button';
  exportButton.append(icon('list'), el('span', null, t('web-station-export')));
  exportButton.setAttribute('aria-label', t('web-stations-export'));
  exportButton.setAttribute('title', t('web-stations-export'));
  exportButton.addEventListener('click', openExportStationsSheet);
  actions.append(add, importButton, exportButton);
  heading.append(actions);
  page.append(heading);
  const radio = state.radioStations;
  if (radio.loading) {
    page.append(el('p', 'song-note', t('web-loading')));
  } else if (radio.error) {
    page.append(emptyNode('web-stations-error'));
  } else if (radio.stations.length === 0) {
    page.append(emptyNode('web-stations-empty'));
  } else {
    const grid = el('div', 'radio-grid');
    grid.append(...radio.stations.map(stationCard));
    page.append(grid);
  }
  return page;
}

async function fetchRadioTracks(seed, item) {
  try {
    const res = await api(
      `/api/radio/station?seed=${encodeURIComponent(seed)}&item=${encodeURIComponent(item)}`,
    );
    if (res.status === 401) {
      showToken();
      return null;
    }
    if (!res.ok) {
      return null;
    }
    const data = await res.json();
    const tracks = (Array.isArray(data.tracks) ? data.tracks : []).map(normalizeTrack);
    for (const track of tracks) {
      if (track.id) {
        state.trackById.set(track.id, track);
      }
    }
    return tracks;
  } catch (error) {
    toast('web-offline');
    return null;
  }
}

async function startRadio(seed, item, seedTrack = null) {
  if (seed === 'track' && seedTrack) {
    if (!optimisticPlay(seedTrack)) {
      return;
    }
    await sendIntent({ kind: 'play', id: seedTrack.id });
    const tracks = await fetchRadioTracks(seed, item);
    if (tracks && tracks.length > 0) {
      await sendIntent({ kind: 'play_next', ids: tracks.map((track) => track.id) });
    } else {
      toast('web-radio-empty');
    }
    return;
  }
  const tracks = await fetchRadioTracks(seed, item);
  if (!tracks || tracks.length === 0) {
    toast('web-radio-empty');
    return;
  }
  playCollection(tracks);
}

function radioButton(seed, item) {
  const button = el('button', 'action-button');
  button.type = 'button';
  button.append(icon('radio'));
  const label = t('web-start-radio');
  button.setAttribute('aria-label', label);
  button.setAttribute('title', label);
  button.addEventListener('click', () => startRadio(seed, item));
  return button;
}

async function fetchGenres() {
  const request = (state.genreListRequest = (state.genreListRequest || 0) + 1);
  try {
    const res = await api('/api/genres');
    if (request !== state.genreListRequest) {
      return;
    }
    if (!res.ok) {
      state.genreList = { loading: false, loaded: true, error: true, genres: [] };
    } else {
      const data = await res.json();
      state.genreList = {
        loading: false,
        loaded: true,
        error: false,
        genres: (Array.isArray(data.genres) ? data.genres : [])
          .map(normalizeGenre)
          .filter((genre) => genre.id),
      };
    }
  } catch (error) {
    if (request !== state.genreListRequest) {
      return;
    }
    state.genreList = { loading: false, loaded: true, error: true, genres: [] };
  }
  if (parseRoute().name === 'search') {
    const results = $('search-results');
    if (results) {
      renderSearchResults(results, state.searchQuery);
    }
  }
}

function renderGenreBrowse(container) {
  const list = state.genreList;
  if (!list.loaded && !list.loading) {
    state.genreList = { ...list, loading: true, error: false };
    fetchGenres();
  }
  if (state.genreList.loading || !state.genreList.loaded) {
    container.append(el('p', 'song-note', t('web-loading')));
    return;
  }
  if (state.genreList.error || state.genreList.genres.length === 0) {
    container.append(emptyNode('web-empty-genres'));
    return;
  }
  container.append(section('web-browse-genres', [cardGrid(state.genreList.genres.map(genreCard))]));
}

function renderGenrePage(id) {
  let needsFetch = false;
  if (!state.genrePage.data || state.genrePage.id !== id) {
    if (!state.genrePage.loading || state.genrePage.id !== id) {
      state.genrePage = { id, loading: true, data: null, error: false };
      needsFetch = true;
    }
  }
  if (needsFetch) {
    fetchGenrePage(id);
  }
  const page = el('div', 'page');
  const genreState = state.genrePage;
  const data = genreState.id === id ? genreState.data : null;
  page.append(el('h1', 'page-title', (data && data.name) || t('web-genre-label')));
  if (genreState.id === id && genreState.loading) {
    page.append(el('p', 'song-note', t('web-loading')));
    return page;
  }
  if (!data) {
    page.append(emptyNode('web-empty-genre'));
    return page;
  }
  for (const featured of Array.isArray(data.featured) ? data.featured : []) {
    applyBrowseItems([featured.item]);
  }
  const featuredCards = (Array.isArray(data.featured) ? data.featured : [])
    .map(featuredCard)
    .filter(Boolean);
  if (featuredCards.length > 0) {
    const grid = el('div', 'featured-grid');
    grid.append(...featuredCards);
    page.append(grid);
  }
  const sections = Array.isArray(data.sections) ? data.sections : [];
  const directory = sections
    .flatMap((sectionData) => sectionData.items || [])
    .filter((item) => item && item.type === 'genre');
  const onlyGenres =
    sections.length > 0 &&
    sections.every((sectionData) =>
      (sectionData.items || []).every((item) => item && item.type === 'genre'),
    );
  if (onlyGenres && directory.length > 0) {
    page.append(
      cardGrid(directory.map((item) => genreCard(normalizeGenre(item.genre || {})))),
    );
  } else {
    let count = 0;
    for (const sectionData of sections) {
      if (!Array.isArray(sectionData.items) || sectionData.items.length === 0) {
        continue;
      }
      applyBrowseItems(sectionData.items);
      page.append(providerSection(sectionData.title || '', sectionData.items));
      count += 1;
    }
    if (featuredCards.length === 0 && count === 0) {
      page.append(emptyNode('web-empty-genre'));
    }
  }
  return page;
}

async function fetchGenrePage(id) {
  const request = (state.genrePageRequest = (state.genrePageRequest || 0) + 1);
  try {
    const res = await api(`/api/genre?id=${encodeURIComponent(id)}`);
    if (request !== state.genrePageRequest || !state.genrePage || state.genrePage.id !== id) {
      return;
    }
    if (!res.ok) {
      state.genrePage = { id, loading: false, data: null, error: true };
    } else {
      const data = await res.json();
      state.genrePage = { id, loading: false, data, error: false };
    }
  } catch (error) {
    if (request !== state.genrePageRequest || !state.genrePage || state.genrePage.id !== id) {
      return;
    }
    state.genrePage = { id, loading: false, data: null, error: true };
  }
  const route = parseRoute();
  if (route.name === 'genre' && route.key === id) {
    const scroll = viewNode.scrollTop;
    renderView();
    viewNode.scrollTop = scroll;
  }
}

function fetchFolderPage(path) {
  const request = (state.folderPageRequest = (state.folderPageRequest || 0) + 1);
  try {
    const res = api(`/api/local/folders?path=${encodeURIComponent(path || '')}`);
    return res
      .then(async (answer) => {
        if (request !== state.folderPageRequest || !state.folderPage || state.folderPage.path !== path) {
          return;
        }
        if (answer.status === 401) {
          showToken();
          state.folderPage = { path, loading: false, data: null, error: true };
        } else if (!answer.ok) {
          state.folderPage = { path, loading: false, data: null, error: true };
        } else {
          const data = await answer.json();
          const tracks = (Array.isArray(data.tracks) ? data.tracks : []).map(normalizeTrack);
          for (const track of tracks) {
            if (track.id) {
              state.trackById.set(track.id, track);
            }
          }
          state.folderPage = {
            path,
            loading: false,
            error: false,
            data: {
              path: data.path || '',
              parent: data.parent == null ? null : String(data.parent),
              folders: Array.isArray(data.folders) ? data.folders : [],
              tracks,
            },
          };
        }
        const route = parseRoute();
        if (route.name === 'folders' && (route.key || '') === (path || '')) {
          const scroll = viewNode.scrollTop;
          renderView();
          viewNode.scrollTop = scroll;
        }
      })
      .catch(() => {
        if (request !== state.folderPageRequest || !state.folderPage || state.folderPage.path !== path) {
          return;
        }
        state.folderPage = { path, loading: false, data: null, error: true };
        const route = parseRoute();
        if (route.name === 'folders') {
          renderView();
        }
      });
  } catch (error) {
    state.folderPage = { path, loading: false, data: null, error: true };
  }
}

function folderCard(folder) {
  const card = el('a', 'card');
  card.href = `#/folders/${encodeURIComponent(folder.path)}`;
  card.append(coverEl('cover-card', coverKey(folder.name), null));
  card.append(el('span', 'card-title', folder.name));
  card.append(el('span', 'card-sub', t('web-folders')));
  return card;
}

function folderTrail(path) {
  const trail = el('nav', 'folder-trail');
  const root = el('a', null, t('web-folder-root'));
  root.href = '#/folders';
  trail.append(root);
  const parts = String(path || '').split('/').filter(Boolean);
  let cumulative = '';
  for (const part of parts) {
    cumulative = cumulative ? `${cumulative}/${part}` : part;
    trail.append(el('span', null, '/'));
    const link = el('a', null, part);
    link.href = `#/folders/${encodeURIComponent(cumulative)}`;
    trail.append(link);
  }
  return trail;
}

function renderFoldersPage(path) {
  const current = path || '';
  let needsFetch = false;
  if (!state.folderPage || state.folderPage.path !== current || (!state.folderPage.data && !state.folderPage.loading && !state.folderPage.error)) {
    state.folderPage = { path: current, loading: true, data: null, error: false };
    needsFetch = true;
  }
  if (needsFetch) {
    fetchFolderPage(current);
  }
  const page = el('div', 'page');
  const parts = current.split('/').filter(Boolean);
  const title = parts.length > 0 ? parts[parts.length - 1] : t('web-folder-root');
  const heading = el('div', 'page-heading');
  heading.append(el('h1', 'page-title', title));
  if (!current) {
    const choose = el('button', 'pill');
    choose.type = 'button';
    choose.append(icon('folder-plus'), el('span', null, t('web-choose-folder')));
    choose.setAttribute('aria-label', t('web-choose-folder'));
    choose.setAttribute('title', t('web-choose-folder'));
    choose.addEventListener('click', () => openFolderPicker());
    heading.append(choose);
  }
  page.append(heading);
  page.append(folderTrail(current));
  const folder = state.folderPage;
  if (folder.loading) {
    page.append(el('p', 'song-note', t('web-loading')));
    return page;
  }
  if (!folder.data) {
    page.append(emptyNode('web-folder-missing'));
    return page;
  }
  const data = folder.data;
  const tracks = Array.isArray(data.tracks) ? data.tracks : [];
  const folders = Array.isArray(data.folders) ? data.folders : [];
  if (tracks.length > 0 || folders.length > 0) {
    const actions = el('div', 'actions');
    actions.append(playPill('web-play-folder', tracks), shuffleButton(tracks));
    page.append(actions);
  }
  const key = `folder:${current}`;
  const pref = listPref(key);
  const query = pref.query.trim().toLowerCase();
  const shownTracks = filterAndSort(key, tracks, trackListAccessors());
  const shownFolders = query
    ? folders.filter((folder) => folder.name.toLowerCase().includes(query))
    : folders;
  if (tracks.length > 0 || folders.length > 0) {
    page.append(listToolbar(key, TRACK_SORT_OPTIONS, { explicit: true }));
  }
  if (shownFolders.length > 0) {
    page.append(section('web-folders', [cardGrid(shownFolders.map(folderCard))]));
  }
  if (shownTracks.length > 0) {
    const ids = shownTracks.map((track) => track.id);
    page.append(trackTable(shownTracks, { ids }, { showAlbum: false, trackNumbers: true }));
  }
  if (tracks.length === 0 && folders.length === 0) {
    page.append(emptyNode('web-folder-empty'));
  } else if (shownTracks.length === 0 && shownFolders.length === 0) {
    page.append(emptyNode('web-no-results'));
  }
  return page;
}

function normalizeUser(raw) {
  return {
    id: String(raw.id ?? ''),
    name: raw.name || '',
    avatar: raw.avatar || null,
    followers: raw.followers == null ? null : Number(raw.followers),
    following: raw.following == null ? null : Number(raw.following),
    playlists: Array.isArray(raw.playlists)
      ? raw.playlists.map(normalizePlaylist).filter((playlist) => playlist.id)
      : [],
  };
}

function renderUserPage(id) {
  if (!id) {
    return pageNode(null, [emptyNode('web-account-no-page')]);
  }
  let needsFetch = false;
  if (!state.userPage || state.userPage.id !== id) {
    state.userPage = { id, loading: true, data: null, error: false };
    needsFetch = true;
  } else if (!state.userPage.data && !state.userPage.loading && !state.userPage.error) {
    state.userPage = { id, loading: true, data: null, error: false };
    needsFetch = true;
  }
  if (needsFetch) {
    fetchUserPage(id);
  }
  const page = el('div', 'page');
  const userState = state.userPage;
  if (userState.id === id && userState.loading) {
    page.append(el('p', 'song-note', t('web-loading')));
    return page;
  }
  const user = userState.id === id && userState.data ? userState.data : null;
  if (!user) {
    page.append(emptyNode('web-user-missing'));
    return page;
  }
  for (const playlist of user.playlists) {
    if (!state.playlistById.has(playlist.id)) {
      state.playlistById.set(playlist.id, playlist);
      state.playlists.push(playlist);
    }
  }
  const key = coverKey(user.name);
  const banner = el('div', 'artist-banner');
  coverColor(banner, key);
  banner.append(coverEl('cover-avatar', key, user.avatar));
  const text = el('div', 'artist-banner-text');
  text.append(el('p', 'eyebrow', t('web-profile-eyebrow')));
  text.append(el('h2', 'artist-name', user.name));
  const meta = [];
  if (user.followers != null) {
    meta.push(`${user.followers} ${t('web-user-followers')}`);
  }
  if (user.following != null) {
    meta.push(`${user.following} ${t('web-user-following')}`);
  }
  if (meta.length > 0) {
    text.append(el('p', 'artist-meta', meta.join(' · ')));
  }
  banner.append(text);
  page.append(banner);
  if (user.playlists.length > 0) {
    page.append(
      sectionText(t('web-user-playlists'), [cardGrid(user.playlists.map(playlistCard))]),
    );
  } else {
    page.append(sectionText(t('web-user-playlists'), [emptyNode('web-user-playlists-empty')]));
  }
  return page;
}

async function fetchUserPage(id) {
  const request = (state.userPageRequest = (state.userPageRequest || 0) + 1);
  try {
    const res = await api(`/api/user?id=${encodeURIComponent(id)}`);
    if (request !== state.userPageRequest || !state.userPage || state.userPage.id !== id) {
      return;
    }
    if (!res.ok) {
      state.userPage = { id, loading: false, data: null, error: true };
    } else {
      state.userPage = { id, loading: false, data: normalizeUser(await res.json()), error: false };
    }
  } catch (error) {
    if (request !== state.userPageRequest || !state.userPage || state.userPage.id !== id) {
      return;
    }
    state.userPage = { id, loading: false, data: null, error: true };
  }
  const route = parseRoute();
  const wanted = route.name === 'user' ? route.key : route.name === 'account' ? state.account?.id : null;
  if (wanted === id) {
    const scroll = viewNode.scrollTop;
    renderView();
    viewNode.scrollTop = scroll;
  }
}

function selectionIds() {
  return [...state.selection];
}

function toggleTrackSelection(id, options = {}) {
  if (!id) {
    return;
  }
  if (options.range && state.lastSelectedTrackId) {
    const rows = [...viewNode.querySelectorAll('.track-row[data-track-id]')].map(
      (row) => row.dataset.trackId,
    );
    const from = rows.indexOf(state.lastSelectedTrackId);
    const to = rows.indexOf(id);
    if (from >= 0 && to >= 0) {
      const start = Math.min(from, to);
      const end = Math.max(from, to);
      for (let index = start; index <= end; index += 1) {
        state.selection.add(rows[index]);
      }
    } else if (state.selection.has(id)) {
      state.selection.delete(id);
    } else {
      state.selection.add(id);
    }
  } else if (state.selection.has(id)) {
    state.selection.delete(id);
  } else {
    state.selection.add(id);
  }
  state.lastSelectedTrackId = id;
  updateSelectionUi();
}

function updateSelectionUi() {
  viewNode.querySelectorAll('.track-row[data-track-id]').forEach((row) => {
    const selected = state.selection.has(row.dataset.trackId);
    row.classList.toggle('selected', selected);
    if (selected) {
      row.setAttribute('aria-pressed', 'true');
    } else {
      row.removeAttribute('aria-pressed');
    }
  });
  renderSelectionBar();
}

function renderSelectionBar() {
  const bar = $('selection-bar');
  if (!bar) {
    return;
  }
  bar.replaceChildren();
  if (state.selection.size === 0) {
    bar.hidden = true;
    return;
  }
  bar.hidden = false;
  bar.append(
    el('span', 'selection-count', `${state.selection.size} ${t('web-selected-tracks')}`),
  );
  const addButton = (labelKey, action) => {
    const button = el('button', 'pill');
    button.type = 'button';
    button.textContent = t(labelKey);
    button.addEventListener('click', action);
    bar.append(button);
  };
  addButton('web-play', () => {
    const tracks = selectionIds()
      .map((id) => state.trackById.get(id))
      .filter((track) => track && track.playable);
    if (tracks.length > 0) {
      playCollection(tracks);
    }
  });
  addButton('web-add-to-queue', () => {
    const ids = selectionIds();
    if (ids.length > 0) {
      sendIntent({ kind: 'add_to_queue', ids });
    }
  });
  addButton('web-add-to-playlist', openSelectionPlaylistSheet);
  addButton('web-pin', () => addTracksToPins(selectionIds()));
  addButton('web-clear-selection', () => {
    state.selection.clear();
    state.lastSelectedTrackId = null;
    updateSelectionUi();
  });
}

async function addTracksToPlaylist(playlistId, ids) {
  const playlist = state.playlistById.get(playlistId);
  const provider = Boolean(playlist && providerPlaylistEditable(playlist));
  for (const trackId of ids) {
    const data = provider
      ? await postProviderAction({
          kind: 'add_to_playlist',
          playlist_id: playlistId,
          track_id: trackId,
        })
      : await mutateLibrary({
          kind: 'add_to_playlist',
          playlist_id: playlistId,
          track_id: trackId,
        });
    if (!data) {
      return;
    }
  }
}

async function addTracksToPins(ids) {
  for (const id of ids) {
    if (!isPinned('track', id)) {
      await setPin('track', id, true);
    }
  }
}

function openSelectionPlaylistSheet() {
  const ids = selectionIds();
  if (ids.length === 0) {
    return;
  }
  const items = state.playlists.filter(playlistEditable).map((playlist) => ({
    label: playlist.name,
    action: () => addTracksToPlaylist(playlist.id, ids),
  }));
  items.push({
    label: t('web-new-playlist-option'),
    icon: 'plus',
    action: () => openSelectionNewPlaylist(ids),
  });
  if (state.features.playlist_edits) {
    items.push({
      label: t('web-new-provider-playlist'),
      icon: 'plus',
      action: () => openSelectionNewProviderPlaylist(ids),
    });
  }
  openSheet(t('web-add-to-playlist'), items);
}

function openSelectionNewProviderPlaylist(ids) {
  openDialog({
    title: t('web-new-provider-playlist'),
    inputLabel: t('web-playlist-name'),
    value: '',
    confirmLabel: t('web-create-playlist'),
    onSubmit: async (value) => {
      if (!value) {
        toast('web-error');
        return;
      }
      const data = await postProviderAction({ kind: 'create_playlist', name: value });
      if (!data || !data.created_playlist) {
        return;
      }
      await addTracksToPlaylist(data.created_playlist, ids);
      navigate(`#/playlist/${encodeURIComponent(data.created_playlist)}`);
    },
  });
}

function openSelectionNewPlaylist(ids) {
  openDialog({
    title: t('web-new-playlist'),
    inputLabel: t('web-playlist-name'),
    value: '',
    confirmLabel: t('web-create-playlist'),
    onSubmit: async (value) => {
      if (!value) {
        toast('web-error');
        return;
      }
      const before = new Set(state.playlists.map((playlist) => playlist.id));
      const data = await mutateLibrary({ kind: 'create_playlist', name: value });
      if (!data) {
        return;
      }
      const created = data.playlists.find((playlist) => !before.has(playlist.id));
      if (!created) {
        return;
      }
      await addTracksToPlaylist(created.id, ids);
      navigate(`#/playlist/${encodeURIComponent(created.id)}`);
    },
  });
}

function bindTrackDropZone(element, handler) {
  if (!element) {
    return;
  }
  element.addEventListener('dragover', (event) => {
    if (!state.dragPayload) {
      return;
    }
    event.preventDefault();
    if (event.dataTransfer) {
      event.dataTransfer.dropEffect = 'copy';
    }
    element.classList.add('drop-target');
  });
  element.addEventListener('dragleave', () => element.classList.remove('drop-target'));
  element.addEventListener('drop', (event) => {
    if (!state.dragPayload) {
      return;
    }
    event.preventDefault();
    const payload = state.dragPayload;
    state.dragPayload = null;
    element.classList.remove('drop-target');
    handler(payload);
  });
}

function bindDropZones() {
  const queueTargets = [$('queue-content'), document.querySelector('.now-side.now-queue')];
  for (const target of queueTargets) {
    bindTrackDropZone(target, (payload) => {
      if (payload.kind === 'queue-move') {
        return;
      }
      const ids =
        payload.kind === 'tracks' ? payload.ids : payload.trackId ? [payload.trackId] : [];
      if (ids.length > 0) {
        sendIntent({ kind: 'add_to_queue', ids });
      }
    });
  }
  bindTrackDropZone(document.querySelector('.sidebar .pins'), (payload) => {
    if (payload.kind === 'queue-move') {
      return;
    }
    const ids = payload.kind === 'tracks' ? payload.ids : payload.trackId ? [payload.trackId] : [];
    if (ids.length > 0) {
      addTracksToPins(ids);
    }
  });
}

function renderSongs() {
  if (state.tracks.length === 0) {
    return pageNode('web-songs', [emptyNode('web-empty')]);
  }
  const key = 'songs';
  const tracks = filterAndSort(key, state.tracks, trackListAccessors());
  const page = el('div', 'page');
  page.append(
    el('h1', 'page-title', t('web-songs')),
    listToolbar(key, TRACK_SORT_OPTIONS, { explicit: true }),
  );
  if (tracks.length === 0) {
    page.append(emptyNode('web-no-results'));
  } else {
    page.append(trackTable(tracks, { ids: tracks.map((track) => track.id) }));
  }
  return page;
}

function renderRecents() {
  const all = state.history.map(historyTrack).filter(Boolean);
  if (all.length === 0) {
    return pageNode('web-recents', [emptyNode('web-empty-recents')]);
  }
  const key = 'recents';
  const tracks = filterAndSort(key, all, trackListAccessors());
  const page = el('div', 'page');
  page.append(
    el('h1', 'page-title', t('web-recents')),
    listToolbar(key, TRACK_SORT_OPTIONS),
  );
  if (tracks.length === 0) {
    page.append(emptyNode('web-no-results'));
  } else {
    page.append(trackTable(tracks, { ids: tracks.map((track) => track.id) }));
  }
  return page;
}

function renderAlbums() {
  if (state.albums.length === 0) {
    return pageNode('web-albums', [emptyNode('web-empty-albums')]);
  }
  const key = 'albums';
  const albums = filterAndSort(key, state.albums, {
    search: (album) => `${album.name} ${album.artists}`,
    favorite: (album) => isPinned('album', album.id),
    sort: (album, field) => {
      if (field === 'name') {
        return album.name;
      }
      if (field === 'artist') {
        return album.artists;
      }
      if (field === 'year') {
        return album.year || 0;
      }
      if (field === 'tracks') {
        return album.track_count || 0;
      }
      return '';
    },
  });
  const page = el('div', 'page');
  page.append(
    el('h1', 'page-title', t('web-albums')),
    listToolbar(key, [
      { value: 'default', labelKey: 'web-sort-default' },
      { value: 'name', labelKey: 'web-sort-name' },
      { value: 'artist', labelKey: 'web-sort-artist' },
      { value: 'year', labelKey: 'web-sort-year' },
      { value: 'tracks', labelKey: 'web-sort-tracks' },
    ]),
  );
  page.append(
    albums.length === 0 ? emptyNode('web-no-results') : cardGrid(albums.map(albumCard)),
  );
  return page;
}

function renderArtists() {
  if (state.artists.length === 0) {
    return pageNode('web-artists', [emptyNode('web-empty-artists')]);
  }
  const key = 'artists';
  const artists = filterAndSort(key, state.artists, {
    search: (artist) => artist.name,
    favorite: (artist) => isPinned('artist', artist.id),
    sort: (artist) => artist.name,
  });
  const page = el('div', 'page');
  page.append(
    el('h1', 'page-title', t('web-artists')),
    listToolbar(key, [
      { value: 'default', labelKey: 'web-sort-default' },
      { value: 'name', labelKey: 'web-sort-name' },
    ]),
  );
  page.append(
    artists.length === 0 ? emptyNode('web-no-results') : cardGrid(artists.map(artistCard)),
  );
  return page;
}

function folderCard(folder) {
  const card = el('a', 'card');
  card.href = `#/playlist-folder/${encodeURIComponent(folder.id)}`;
  const cover = el('div', 'cover cover-card');
  cover.append(icon('folder'));
  card.append(cover);
  card.append(el('span', 'card-title', folder.name || t('web-playlist-folder')));
  card.append(el('span', 'card-sub', t('web-playlist-folder')));
  return cardShell(
    card,
    state.features.folder_edits ? () => openFolderMenu(folder) : null,
  );
}

function playlistEntryCard(entry) {
  const playlist = state.playlistById.get(entry.id);
  if (playlist) {
    return playlistCard(playlist);
  }
  return playlistCard({
    id: entry.id,
    name: entry.name || entry.id,
    track_ids: [],
    cover: null,
    source: String(entry.id).split(':')[0] || 'provider',
    owned: false,
  });
}

function renderPlaylistFolder(id) {
  const page = el('div', 'page');
  const found = findOutlineFolder(id);
  if (!found) {
    const loading = state.playlistFolders.loading && !state.playlistFolders.loaded;
    return pageNode(
      'web-playlist-folder',
      [emptyNode(loading ? 'web-loading' : 'web-playlist-folder-missing')],
    );
  }
  const folder = found.folder;
  const trail = el('nav', 'folder-trail');
  const root = el('a', null, t('web-playlists'));
  root.href = '#/playlists';
  trail.append(root);
  for (const node of found.trail) {
    trail.append(el('span', 'folder-trail-sep', '/'));
    if (node.id === folder.id) {
      trail.append(el('strong', null, node.name || t('web-playlist-folder')));
    } else {
      const link = el('a', null, node.name || t('web-playlist-folder'));
      link.href = `#/playlist-folder/${encodeURIComponent(node.id)}`;
      trail.append(link);
    }
  }
  page.append(trail);
  const heading = el('div', 'page-heading');
  heading.append(el('h1', 'page-title', folder.name || t('web-playlist-folder')));
  if (state.features.folder_edits) {
    const create = el('button', 'pill');
    create.type = 'button';
    create.append(icon('folder-plus'), el('span', null, t('web-new-folder')));
    create.setAttribute('aria-label', t('web-create-folder'));
    create.setAttribute('title', t('web-create-folder'));
    create.addEventListener('click', () => openNewFolderDialog(folder.id));
    heading.append(create);
    heading.append(menuButton(() => openFolderMenu(folder), 'action-button'));
  }
  page.append(heading);
  const cards = [];
  for (const entry of folder.entries || []) {
    if (entry.type === 'folder') {
      cards.push(folderCard(entry));
    } else if (entry.type === 'playlist') {
      cards.push(playlistEntryCard(entry));
    }
  }
  if (cards.length === 0) {
    page.append(emptyNode('web-playlist-folder-empty'));
  } else {
    page.append(cardGrid(cards));
  }
  return page;
}

function renderPlaylists() {
  const page = el('div', 'page');
  const heading = el('div', 'page-heading');
  heading.append(el('h1', 'page-title', t('web-playlists')));
  const create = el('button', 'pill');
  create.type = 'button';
  create.append(icon('plus'), el('span', null, t('web-new-playlist')));
  create.setAttribute('aria-label', t('web-create-playlist'));
  create.setAttribute('title', t('web-create-playlist'));
  create.addEventListener('click', () => openNewPlaylistDialog());
  heading.append(create);
  if (state.features.playlist_edits) {
    const providerCreate = el('button', 'pill');
    providerCreate.type = 'button';
    providerCreate.append(icon('plus'), el('span', null, t('web-new-provider-playlist')));
    providerCreate.setAttribute('aria-label', t('web-new-provider-playlist'));
    providerCreate.setAttribute('title', t('web-new-provider-playlist'));
    providerCreate.addEventListener('click', () => openNewProviderPlaylistDialog());
    heading.append(providerCreate);
  }
  if (state.features.folder_edits) {
    const folderCreate = el('button', 'pill');
    folderCreate.type = 'button';
    folderCreate.append(icon('folder-plus'), el('span', null, t('web-new-folder')));
    folderCreate.setAttribute('aria-label', t('web-create-folder'));
    folderCreate.setAttribute('title', t('web-create-folder'));
    folderCreate.addEventListener('click', () => openNewFolderDialog());
    heading.append(folderCreate);
  }
  page.append(heading);

  const topFolders = outlineEntries().filter((entry) => entry.type === 'folder');
  const insideFolders = new Set();
  for (const folder of topFolders) {
    collectOutlinePlaylistIds(folder.entries || [], insideFolders);
  }
  const topPlaylists = state.playlists.filter(
    (playlist) => !insideFolders.has(playlist.id),
  );
  if (topFolders.length === 0 && topPlaylists.length === 0) {
    page.append(emptyNode('web-empty-playlists'));
    return page;
  }
  if (topFolders.length > 0) {
    page.append(
      section('web-playlist-folders', [cardGrid(topFolders.map(folderCard))]),
    );
  }
  if (topPlaylists.length === 0) {
    return page;
  }
  const key = 'playlists';
  const playlists = filterAndSort(key, topPlaylists, {
    search: (playlist) => playlist.name,
    favorite: (playlist) => isPinned('playlist', playlist.id),
    sort: (playlist) => playlist.name,
  });
  page.append(
    listToolbar(key, [
      { value: 'default', labelKey: 'web-sort-default' },
      { value: 'name', labelKey: 'web-sort-name' },
    ]),
  );
  page.append(
    playlists.length === 0 ? emptyNode('web-no-results') : cardGrid(playlists.map(playlistCard)),
  );
  return page;
}

function renderPlaylist(id) {
  const playlist = state.playlistById.get(id);
  if (!playlist) {
    return pageNode('web-playlists', [emptyNode('web-no-results')]);
  }
  let tracks = playlistTracks(playlist);
  if (
    tracks.length === 0 &&
    playlist.source !== 'local' &&
    (!state.playlistDetail || state.playlistDetail.playlistId !== id)
  ) {
    state.playlistDetail = { playlistId: id, loading: true, error: false };
    fetchPlaylistDetail(id);
  }
  tracks = playlistTracks(state.playlistById.get(id) || playlist);
  const key = coverKey(playlist.name);
  const cover = playlist.cover || (tracks[0] ? tracks[0].cover : null);
  const page = el('div', 'page');
  const head = el('div', 'detail-head');
  coverColor(head, key);
  head.append(coverEl('cover-detail', key, cover));
  const info = el('div', 'detail-info');
  const editable = playlistEditable(playlist);
  info.append(
    el(
      'p',
      'eyebrow',
      playlist.source === 'youtube' ? t('web-source-youtube') : t('web-playlist-label'),
    ),
  );
  info.append(el('h2', 'detail-title', playlist.name));
  const actions = el('div', 'actions');
  actions.append(
    playPill('web-playlist-play', tracks),
    shuffleButton(tracks),
    radioButton('playlist', playlist.id),
  );
  if (playlistHasMenu(playlist)) {
    actions.append(menuButton(() => openPlaylistMenu(playlist), 'action-button'));
  }
  info.append(actions);
  head.append(info);
  page.append(head);
  if (tracks.length === 0) {
    const detail = state.playlistDetail;
    if (detail && detail.playlistId === id && detail.loading) {
      page.append(el('p', 'song-note', t('web-loading')));
    } else {
      page.append(emptyNode('web-empty-playlist'));
    }
  } else {
    const key = `playlist:${id}`;
    const shown = filterAndSort(key, tracks, trackListAccessors());
    page.append(listToolbar(key, TRACK_SORT_OPTIONS, { explicit: true }));
    if (shown.length === 0) {
      page.append(emptyNode('web-no-results'));
    } else {
      page.append(
        trackTable(
          shown,
          { ids: shown.map((track) => track.id) },
          {
            playlist: editable ? playlist : null,
            playlistIndex: (track) => playlist.track_ids.indexOf(track.id),
          },
        ),
      );
    }
  }
  return page;
}

async function fetchPlaylistDetail(id) {
  const request = (state.playlistDetailRequest = (state.playlistDetailRequest || 0) + 1);
  try {
    const res = await api(`/api/playlist?item=${encodeURIComponent(id)}`);
    if (request !== state.playlistDetailRequest || !state.playlistDetail || state.playlistDetail.playlistId !== id) {
      return;
    }
    if (!res.ok) {
      state.playlistDetail = { playlistId: id, loading: false, error: true };
    } else {
      const data = await res.json();
      const tracks = (Array.isArray(data.tracks) ? data.tracks : []).map(normalizeTrack);
      tracks.forEach((track) => {
        if (track.id) {
          state.trackById.set(track.id, track);
        }
      });
      const existing = state.playlistById.get(id);
      const merged = {
        ...(existing || {}),
        ...normalizePlaylist(data.playlist || {}),
        id,
        track_ids: tracks.map((track) => track.id),
      };
      state.playlistById.set(id, merged);
      const index = state.playlists.findIndex((playlist) => playlist.id === id);
      if (index >= 0) {
        state.playlists[index] = merged;
      } else {
        state.playlists.push(merged);
      }
      state.playlistDetail = { playlistId: id, loading: false, error: false };
    }
  } catch (error) {
    if (request !== state.playlistDetailRequest || !state.playlistDetail || state.playlistDetail.playlistId !== id) {
      return;
    }
    state.playlistDetail = { playlistId: id, loading: false, error: true };
  }
  const route = parseRoute();
  if (route.name === 'playlist' && route.key === id) {
    const scroll = viewNode.scrollTop;
    renderView();
    viewNode.scrollTop = scroll;
  }
}

let searchRefs = null;

function applyRemoteSearchResults(data) {
  const tracks = (Array.isArray(data.tracks) ? data.tracks : [])
    .map(normalizeTrack)
    .filter((track) => track.id);
  const albums = (Array.isArray(data.albums) ? data.albums : [])
    .map(normalizeAlbum)
    .filter((album) => album.id);
  const artists = (Array.isArray(data.artists) ? data.artists : [])
    .map(normalizeArtist)
    .filter((artist) => artist.id);
  const playlists = (Array.isArray(data.playlists) ? data.playlists : [])
    .map(normalizePlaylist)
    .filter((playlist) => playlist.id);
  for (const track of tracks) {
    state.trackById.set(track.id, { ...(state.trackById.get(track.id) || {}), ...track });
  }
  for (const album of albums) {
    const existing = state.albumById.get(album.id);
    state.albumById.set(
      album.id,
      existing
        ? { ...existing, ...album, saved: existing.saved || album.saved }
        : album,
    );
  }
  for (const artist of artists) {
    const existing = state.artistById.get(artist.id);
    state.artistById.set(
      artist.id,
      existing
        ? { ...existing, ...artist, followed: existing.followed || artist.followed }
        : artist,
    );
  }
  for (const playlist of playlists) {
    const existing = state.playlistById.get(playlist.id);
    state.playlistById.set(
      playlist.id,
      existing
        ? {
            ...existing,
            ...playlist,
            track_ids: existing.track_ids.length ? existing.track_ids : playlist.track_ids,
          }
        : playlist,
    );
  }
  return { tracks, albums, artists, playlists };
}

function localSearchResults(needle) {
  const matches = (value) => String(value || '').toLowerCase().includes(needle);
  return {
    tracks: state.tracks.filter(
      (track) =>
        matches(track.title) || matches(track.artists) || matches(track.album),
    ),
    albums: state.albums.filter(
      (album) => matches(album.name) || matches(album.artists),
    ),
    artists: state.artists.filter((artist) => matches(artist.name)),
    playlists: state.playlists.filter((playlist) => matches(playlist.name)),
  };
}

function uniqueSearchItems(primary, secondary, keyOf) {
  const seen = new Set();
  const out = [];
  for (const item of [...primary, ...secondary]) {
    const key = keyOf(item);
    if (!key || seen.has(key)) {
      continue;
    }
    seen.add(key);
    out.push(item);
  }
  return out;
}

function combinedSearchResults(query) {
  const needle = query.trim().toLowerCase();
  const local = localSearchResults(needle);
  const remote =
    state.features.search && state.searchRemote.query === query.trim()
      ? state.searchRemote
      : {
          tracks: [],
          albums: [],
          artists: [],
          playlists: [],
          loading: false,
          error: false,
          loaded: false,
        };
  return {
    tracks: uniqueSearchItems(
      local.tracks,
      remote.tracks,
      (track) => track.id || `${track.title}|${track.artists}`,
    ),
    albums: uniqueSearchItems(
      local.albums,
      remote.albums,
      (album) => album.id || `${album.name}|${album.artists}`,
    ),
    artists: uniqueSearchItems(
      local.artists,
      remote.artists,
      (artist) => artist.id || artist.name,
    ),
    playlists: uniqueSearchItems(
      local.playlists,
      remote.playlists,
      (playlist) => playlist.id || playlist.name,
    ),
    loading: Boolean(remote.loading),
    error: Boolean(remote.error),
    loaded: Boolean(remote.loaded),
  };
}

function renderSearchResults(container, query) {
  container.replaceChildren();
  const needle = query.trim();
  if (!needle) {
    renderGenreBrowse(container);
    return;
  }
  const results = combinedSearchResults(needle);
  const filter = state.searchFilter;
  const tracks = filter === 'all' || filter === 'songs' ? results.tracks : [];
  const albums = filter === 'all' || filter === 'albums' ? results.albums : [];
  const artists = filter === 'all' || filter === 'artists' ? results.artists : [];
  const playlists =
    filter === 'all' || filter === 'playlists' ? results.playlists : [];
  if (
    tracks.length === 0 &&
    albums.length === 0 &&
    artists.length === 0 &&
    playlists.length === 0
  ) {
    if (results.loading) {
      container.append(el('p', 'song-note', t('web-loading')));
    } else {
      container.append(
        emptyNode(results.error ? 'web-search-failed' : 'web-no-results'),
      );
    }
    return;
  }
  if (tracks.length > 0) {
    container.append(section('web-songs', [trackTable(tracks, null)]));
  }
  if (albums.length > 0) {
    container.append(section('web-albums', [cardGrid(albums.map(albumCard))]));
  }
  if (artists.length > 0) {
    container.append(section('web-artists', [cardGrid(artists.map(artistCard))]));
  }
  if (playlists.length > 0) {
    container.append(
      section('web-playlists', [cardGrid(playlists.map(playlistCard))]),
    );
  }
}

function searchSuggestionItems(results) {
  const items = [];
  for (const track of results.tracks.slice(0, 3)) {
    items.push({
      title: track.title,
      sub: track.artists,
      cover: track.cover,
      key: track.album || track.title,
      kind: t('web-song-label'),
      open: () => playFromList(null, track.id),
    });
  }
  for (const album of results.albums.slice(0, 2)) {
    items.push({
      title: album.name,
      sub: album.artists,
      cover: album.cover,
      key: album.name,
      kind: t('web-album-label'),
      open: () => navigate(`#/album/${encodeURIComponent(album.id)}`),
    });
  }
  for (const artist of results.artists.slice(0, 2)) {
    items.push({
      title: artist.name,
      sub: t('web-artist-label'),
      cover: artist.cover,
      key: artist.name,
      kind: t('web-artist-label'),
      open: () => navigate(`#/artist/${encodeURIComponent(artist.id)}`),
    });
  }
  for (const playlist of results.playlists.slice(0, 2)) {
    items.push({
      title: playlist.name,
      sub: t('web-playlist-label'),
      cover: playlist.cover,
      key: playlist.name,
      kind: t('web-playlist-label'),
      open: () => navigate(`#/playlist/${encodeURIComponent(playlist.id)}`),
    });
  }
  return items;
}

function renderSearchSuggestions(container, results, query) {
  container.replaceChildren();
  const needle = query.trim();
  if (!state.searchSuggestionsOpen || !needle || !state.features.search) {
    container.hidden = true;
    return;
  }
  const items = searchSuggestionItems(results);
  if (items.length === 0) {
    container.hidden = true;
    return;
  }
  container.hidden = false;
  for (const item of items) {
    const button = el('button', 'search-suggestion');
    button.type = 'button';
    button.setAttribute('role', 'option');
    button.append(coverEl('cover-row', coverKey(item.key || item.title), item.cover));
    const meta = el('div', 'suggestion-meta');
    meta.append(el('span', 'suggestion-title', item.title));
    if (item.sub) {
      meta.append(el('span', 'suggestion-sub', item.sub));
    }
    button.append(meta, el('span', 'suggestion-kind', item.kind));
    button.addEventListener('click', (event) => {
      event.preventDefault();
      state.searchSuggestionsOpen = false;
      item.open();
      updateSearchUi();
    });
    container.append(button);
  }
}

function updateSearchUi() {
  if (!searchRefs || !searchRefs.input.isConnected) {
    return;
  }
  const { input, filters, results, suggestions } = searchRefs;
  filters.querySelectorAll('.filter-chip').forEach((chip) => {
    chip.setAttribute(
      'aria-pressed',
      chip.dataset.searchFilter === state.searchFilter ? 'true' : 'false',
    );
  });
  const combined = combinedSearchResults(state.searchQuery.trim());
  renderSearchResults(results, state.searchQuery);
  renderSearchSuggestions(suggestions, combined, state.searchQuery);
  input.setAttribute(
    'aria-expanded',
    suggestions.hidden ? 'false' : 'true',
  );
}

async function fetchRemoteSearch(query, request) {
  let data = null;
  let failed = false;
  try {
    const res = await api(`/api/search?q=${encodeURIComponent(query)}`);
    if (res.status === 401) {
      showToken();
      failed = true;
    } else if (!res.ok) {
      failed = true;
    } else {
      data = await res.json();
    }
  } catch (error) {
    failed = true;
  }
  if (
    request !== state.searchRemote.request ||
    state.searchRemote.query !== query
  ) {
    return;
  }
  if (failed || !data) {
    state.searchRemote = {
      ...state.searchRemote,
      loading: false,
      loaded: false,
      error: true,
    };
  } else {
    const normalized = applyRemoteSearchResults(data);
    state.searchRemote = {
      query,
      loading: false,
      loaded: true,
      error: false,
      request,
      ...normalized,
    };
  }
  updateSearchUi();
}

function launchRemoteSearch(trimmed, immediate = false) {
  if (
    state.searchRemote.query === trimmed &&
    state.searchRemote.loaded
  ) {
    return;
  }
  if (
    state.searchRemote.query === trimmed &&
    state.searchRemote.loading
  ) {
    if (!immediate) {
      return;
    }
    clearTimeout(state.searchTimer);
    const request = (state.searchRemote.request || 0) + 1;
    state.searchRemote = { ...state.searchRemote, request };
    fetchRemoteSearch(trimmed, request);
    return;
  }
  clearTimeout(state.searchTimer);
  const request = (state.searchRemote.request || 0) + 1;
  if (!trimmed || !state.features.search || trimmed.length < 2) {
    state.searchRemote = {
      query: trimmed,
      loading: false,
      loaded: false,
      error: false,
      request,
      tracks: [],
      albums: [],
      artists: [],
      playlists: [],
    };
    return;
  }
  state.searchRemote = {
    query: trimmed,
    loading: true,
    loaded: false,
    error: false,
    request,
    tracks: [],
    albums: [],
    artists: [],
    playlists: [],
  };
  if (immediate) {
    fetchRemoteSearch(trimmed, request);
  } else {
    state.searchTimer = setTimeout(
      () => fetchRemoteSearch(trimmed, request),
      280,
    );
  }
}

function renderSearch() {
  const page = el('div', 'page');
  page.append(el('h1', 'page-title', t('web-search')));
  const wrapper = el('div', 'search-field-wrap');
  const field = el('div', 'search-field');
  field.append(icon('search'));
  const input = el('input');
  input.id = 'search-input';
  input.type = 'search';
  input.autocomplete = 'off';
  input.spellcheck = false;
  input.setAttribute('aria-label', t('web-search'));
  input.setAttribute('aria-autocomplete', 'list');
  input.setAttribute('aria-controls', 'search-suggestions');
  input.placeholder = t('web-search-placeholder');
  input.value = state.searchQuery;
  field.append(input);
  const suggestions = el('div', 'search-suggestions');
  suggestions.id = 'search-suggestions';
  suggestions.hidden = true;
  suggestions.setAttribute('role', 'listbox');
  suggestions.setAttribute('aria-label', t('web-search-suggestions'));
  wrapper.append(field, suggestions);
  const filters = el('div', 'filter-row');
  filters.setAttribute('role', 'group');
  filters.setAttribute('aria-label', t('web-filter-label'));
  const results = el('div');
  results.id = 'search-results';
  for (const [key, value] of [
    ['web-all', 'all'],
    ['web-songs', 'songs'],
    ['web-albums', 'albums'],
    ['web-artists', 'artists'],
    ['web-playlists', 'playlists'],
  ]) {
    const chip = el('button', 'filter-chip', t(key));
    chip.type = 'button';
    chip.dataset.searchFilter = value;
    chip.setAttribute('aria-pressed', state.searchFilter === value ? 'true' : 'false');
    chip.addEventListener('click', () => {
      state.searchFilter = value;
      updateSearchUi();
    });
    filters.append(chip);
  }
  searchRefs = { input, filters, results, suggestions };
  input.addEventListener('input', () => {
    state.searchQuery = input.value;
    state.searchSuggestionsOpen = Boolean(input.value.trim());
    launchRemoteSearch(input.value.trim(), false);
    updateSearchUi();
  });
  input.addEventListener('focus', () => {
    if (state.searchQuery.trim() && state.features.search) {
      state.searchSuggestionsOpen = true;
      updateSearchUi();
    }
  });
  input.addEventListener('keydown', (event) => {
    if (event.key === 'Escape') {
      state.searchSuggestionsOpen = false;
      updateSearchUi();
    } else if (event.key === 'Enter') {
      event.preventDefault();
      state.searchSuggestionsOpen = false;
      launchRemoteSearch(state.searchQuery.trim(), true);
      updateSearchUi();
    }
  });
  wrapper.addEventListener('focusout', (event) => {
    if (!wrapper.contains(event.relatedTarget)) {
      state.searchSuggestionsOpen = false;
      updateSearchUi();
    }
  });
  page.append(wrapper, filters, results);
  if (state.searchQuery.trim() && state.features.search) {
    launchRemoteSearch(state.searchQuery.trim(), false);
  }
  updateSearchUi();
  if (window.matchMedia('(min-width: 740px)').matches) {
    requestAnimationFrame(() => input.focus());
  }
  return page;
}

function playPill(labelKey, tracks) {
  const button = el('button', 'pill');
  button.type = 'button';
  button.append(icon('play'), el('span', null, t('web-play')));
  const label = t(labelKey);
  button.setAttribute('aria-label', label);
  button.setAttribute('title', label);
  button.addEventListener('click', () => playCollection(tracks));
  return button;
}

function shuffleButton(tracks) {
  const button = el('button', 'action-button');
  button.type = 'button';
  button.append(icon('shuffle'));
  const label = t('web-shuffle-play');
  button.setAttribute('aria-label', label);
  button.setAttribute('title', label);
  button.addEventListener('click', () => shufflePlayCollection(tracks));
  return button;
}

function renderAlbum(id) {
  const album = state.albumById.get(id);
  if (!album) {
    return pageNode('web-albums', [emptyNode('web-no-results')]);
  }
  let tracks = state.albumTracksById.get(id) || [];
  if (tracks.length === 0 && (!state.albumDetail || state.albumDetail.albumId !== id)) {
    state.albumDetail = { albumId: id, loading: true, error: false };
    fetchAlbumDetail(id);
  }
  tracks = state.albumTracksById.get(id) || [];
  const coverKeyName = coverKey(album.name);
  const page = el('div', 'page');
  const head = el('div', 'detail-head');
  coverColor(head, coverKeyName);
  head.append(coverEl('cover-detail', coverKeyName, album.cover));
  const info = el('div', 'detail-info');
  info.append(el('p', 'eyebrow', t('web-album-label')));
  info.append(el('h2', 'detail-title', album.name));
  const meta = [album.artists, album.year ? String(album.year) : ''].filter(Boolean).join(' · ');
  if (meta) {
    info.append(el('p', 'detail-meta', meta));
  }
  const actions = el('div', 'actions');
  actions.append(
    playPill('web-play-album', tracks),
    shuffleButton(tracks),
    radioButton('album', album.id),
    menuButton(() => openAlbumMenu(album), 'action-button'),
  );
  info.append(actions);
  head.append(info);
  page.append(head);
  if (tracks.length === 0) {
    const detail = state.albumDetail;
    if (detail && detail.albumId === id && detail.loading) {
      page.append(el('p', 'song-note', t('web-loading')));
    } else {
      page.append(emptyNode('web-empty-album'));
    }
  } else {
    const key = `album:${id}`;
    const shown = filterAndSort(key, tracks, trackListAccessors());
    page.append(
      listToolbar(key, TRACK_SORT_OPTIONS, { explicit: true }),
    );
    if (shown.length === 0) {
      page.append(emptyNode('web-no-results'));
    } else {
      const ids = shown.map((track) => track.id);
      page.append(trackTable(shown, { ids }, { showAlbum: false, trackNumbers: true }));
    }
  }
  return page;
}

async function fetchAlbumDetail(id) {
  const request = (state.albumDetailRequest = (state.albumDetailRequest || 0) + 1);
  try {
    const res = await api(`/api/album?item=${encodeURIComponent(id)}`);
    if (request !== state.albumDetailRequest || !state.albumDetail || state.albumDetail.albumId !== id) {
      return;
    }
    if (!res.ok) {
      state.albumDetail = { albumId: id, loading: false, error: true };
    } else {
      const data = await res.json();
      const tracks = (Array.isArray(data.tracks) ? data.tracks : []).map(normalizeTrack);
      tracks.forEach((track) => {
        if (track.id) {
          state.trackById.set(track.id, track);
        }
      });
      const existing = state.albumById.get(id);
      const merged = { ...(existing || {}), ...normalizeAlbum(data.album || {}), id };
      state.albumById.set(id, merged);
      const index = state.albums.findIndex((album) => album.id === id);
      if (index >= 0) {
        state.albums[index] = merged;
      } else {
        state.albums.push(merged);
      }
      sortAlbumTracks(tracks);
      state.albumTracksById.set(id, tracks);
      state.albumDetail = { albumId: id, loading: false, error: false };
    }
  } catch (error) {
    if (request !== state.albumDetailRequest || !state.albumDetail || state.albumDetail.albumId !== id) {
      return;
    }
    state.albumDetail = { albumId: id, loading: false, error: true };
  }
  const route = parseRoute();
  if (route.name === 'album' && route.key === id) {
    const scroll = viewNode.scrollTop;
    renderView();
    viewNode.scrollTop = scroll;
  }
}

function renderArtist(id) {
  const artist = state.artistById.get(id);
  if (!artist) {
    return pageNode('web-artists', [emptyNode('web-no-results')]);
  }
  const tracks = state.artistTracksById.get(id) || [];
  const albums = state.albums.filter((album) => album.artist_ids.includes(id));
  const page = el('div', 'page');
  const banner = el('div', 'artist-banner');
  const key = coverKey(artist.name);
  coverColor(banner, key);
  banner.append(coverEl('cover-avatar', key, artist.cover));
  const text = el('div', 'artist-banner-text');
  text.append(el('h2', 'artist-name', artist.name));
  text.append(el('p', 'artist-meta', t('web-artist-label')));
  banner.append(text);
  page.append(banner);
  const actions = el('div', 'actions');
  actions.append(
    playPill('web-play-artist', tracks),
    shuffleButton(tracks),
    radioButton('artist', artist.id),
    menuButton(() => openArtistMenu(artist), 'action-button'),
  );
  page.append(actions);
  if (tracks.length > 0) {
    const ids = tracks.map((track) => track.id);
    page.append(section('web-popular', [trackTable(tracks, { ids })]));
  }
  if (albums.length > 0) {
    page.append(section('web-albums', [cardGrid(albums.map(albumCard))]));
  }
  return page;
}

function creditSectionOrder() {
  return [
    ['performance', 'web-credits-performance'],
    ['writing', 'web-credits-writing'],
    ['production', 'web-credits-production'],
    ['source', 'web-credits-sources'],
  ];
}

function creditSectionKey(section) {
  const value = String(section || '').toLowerCase();
  const match = creditSectionOrder().find(([name]) => name === value);
  return match ? match[1] : 'web-credits-performance';
}

function groupCredits(credits) {
  const groups = new Map();
  const entries = Array.isArray(credits) ? credits : [];
  for (const credit of entries) {
    if (!credit || !credit.name) {
      continue;
    }
    const sectionKey = creditSectionKey(credit.section);
    if (!groups.has(sectionKey)) {
      groups.set(sectionKey, new Map());
    }
    const people = groups.get(sectionKey);
    const personKey = `${credit.id || ''}\u0000${credit.name}`;
    const existing = people.get(personKey);
    const role = String(credit.role || '').trim();
    if (existing) {
      if (role && !existing.roles.includes(role)) {
        existing.roles.push(role);
      }
    } else {
      people.set(personKey, {
        name: String(credit.name),
        id: credit.id ? String(credit.id) : '',
        roles: role ? [role] : [],
      });
    }
  }
  const ordered = [];
  for (const [, key] of creditSectionOrder()) {
    if (groups.has(key)) {
      ordered.push({ key, people: [...groups.get(key).values()] });
    }
  }
  return ordered;
}

function renderCredits(detail, failed = false) {
  const body = el('div', 'song-credits');
  if (!detail) {
    body.append(failed ? emptyNode('web-song-credits-empty') : el('p', 'song-note', t('web-loading')));
    return body;
  }
  const groups = groupCredits(detail.credits);
  if (groups.length === 0) {
    body.append(emptyNode('web-song-credits-empty'));
    return body;
  }
  for (const group of groups) {
    const block = el('div', 'credit-group');
    block.append(el('h3', 'credit-heading', t(group.key)));
    const list = el('div', 'credit-list');
    for (const person of group.people) {
      const row = el('div', 'credit-row');
      const artist = person.id ? state.artistById.get(person.id) : null;
      if (artist) {
        const link = el('a', 'credit-name', artist.name);
        link.href = `#/artist/${encodeURIComponent(artist.id)}`;
        row.append(link);
      } else {
        row.append(el('span', 'credit-name', person.name));
      }
      if (person.roles.length > 0) {
        row.append(el('span', 'credit-role', person.roles.join(', ')));
      }
      list.append(row);
    }
    block.append(list);
    body.append(block);
  }
  return body;
}

function songFact(facts, labelKey, value) {
  if (value == null || value === '') {
    return;
  }
  const row = el('div', 'song-fact');
  row.append(el('dt', 'song-fact-label', t(labelKey)));
  const dd = el('dd', 'song-fact-value');
  if (value instanceof Node) {
    dd.append(value);
  } else {
    dd.textContent = String(value);
  }
  row.append(dd);
  facts.append(row);
}

function songFactLink(text, href) {
  const link = el('a', 'inline-link', text);
  link.href = href;
  return link;
}

function songArtistLine(track) {
  const line = el('p', 'detail-meta');
  const artists = Array.isArray(track.artist_ids) ? track.artist_ids : [];
  if (artists.length > 0) {
    artists.forEach((artistId, index) => {
      if (index > 0) {
        line.append(el('span', 'meta-separator', ' · '));
      }
      const artist = state.artistById.get(artistId);
      line.append(
        songFactLink(
          artist ? artist.name : track.artists || t('web-artist-label'),
          `#/artist/${encodeURIComponent(artistId)}`,
        ),
      );
    });
  } else if (track.artists) {
    line.textContent = track.artists;
  }
  return line;
}

function renderSong(id) {
  const track = state.trackById.get(id);
  if (!track) {
    return pageNode('web-songs', [emptyNode('web-no-results')]);
  }
  let needsFetch = false;
  if (!state.songDetail || state.songDetail.trackId !== id) {
    state.songDetail = { trackId: id, loading: true, data: null, error: false };
    needsFetch = true;
  }
  const songState = state.songDetail;
  if (needsFetch) {
    fetchSongDetail(id);
  }
  const detail = songState.data;
  const info = detail && detail.track ? { ...track, ...normalizeTrack(detail.track) } : track;
  const coverKeyName = coverKey(info.album || info.title);
  const page = el('div', 'page song-page');
  const head = el('div', 'detail-head song-head');
  coverColor(head, coverKeyName);
  head.append(coverEl('cover-detail', coverKeyName, info.cover));
  const infoNode = el('div', 'detail-info');
  infoNode.append(el('p', 'eyebrow', t('web-song-label')));
  infoNode.append(el('h2', 'detail-title', info.title || ''));
  infoNode.append(songArtistLine(info));
  const actions = el('div', 'actions');
  actions.append(playPill('web-play-song', [track]), shuffleButton([track]));
  const pinned = isPinned('track', track.id);
  const pinButton = el('button', 'action-button');
  pinButton.type = 'button';
  pinButton.append(icon(pinned ? 'heart-filled' : 'heart'));
  pinButton.setAttribute('aria-label', t(pinned ? 'web-unpin' : 'web-pin'));
  pinButton.setAttribute('title', t(pinned ? 'web-unpin' : 'web-pin'));
  pinButton.addEventListener('click', () => setPin('track', track.id, !pinned));
  if (isLocalTrackId(track.id)) {
    const tagButton = el('button', 'action-button');
    tagButton.type = 'button';
    tagButton.append(icon('pencil'));
    tagButton.setAttribute('aria-label', t('web-tag-edit-title'));
    tagButton.setAttribute('title', t('web-tag-edit-title'));
    tagButton.addEventListener('click', () => openTagEditor(track));
    actions.append(tagButton);
  }
  actions.append(pinButton, menuButton(() => openTrackMenu(track), 'action-button'));
  infoNode.append(actions);
  head.append(infoNode);
  page.append(head);

  const facts = el('dl', 'song-facts');
  if (info.album && info.album_id) {
    songFact(
      facts,
      'web-album-label',
      songFactLink(info.album, `#/album/${encodeURIComponent(info.album_id)}`),
    );
  } else if (info.album) {
    songFact(facts, 'web-album-label', info.album);
  }
  if (info.album_artist && info.album_artist !== info.artists) {
    songFact(facts, 'web-album-artist-label', info.album_artist);
  }
  if (info.release_date) {
    songFact(facts, 'web-release-date-label', info.release_date);
  } else if (info.year) {
    songFact(facts, 'web-release-date-label', String(info.year));
  }
  if (info.duration_ms > 0) {
    songFact(facts, 'web-duration-label', durationLabel(info));
  }
  if (info.disc_number > 1) {
    songFact(facts, 'web-disc-label', String(info.disc_number));
  }
  if (info.track_number > 0) {
    songFact(facts, 'web-track-label', String(info.track_number));
  }
  if (info.explicit) {
    songFact(facts, 'web-explicit-label', t('web-explicit-value'));
  }
  if (info.isrc) {
    songFact(facts, 'web-isrc-label', info.isrc);
  }
  if (info.bpm) {
    songFact(facts, 'web-bpm-label', `${Math.round(info.bpm)} BPM`);
  }
  if (info.languages.length > 0) {
    songFact(facts, 'web-language-label', info.languages.join(', '));
  }
  const chips = [...new Set([...info.genres, ...info.moods, ...info.tags])].filter(Boolean);
  if (chips.length > 0) {
    const chipWrap = el('div', 'song-chips');
    chips.forEach((chip) => chipWrap.append(el('span', 'song-chip', chip)));
    songFact(facts, 'web-tags-label', chipWrap);
  }
  if (facts.childElementCount > 0) {
    const factsCard = el('section', 'song-card');
    factsCard.append(el('h3', 'song-card-title', t('web-details')), facts);
    page.append(factsCard);
  }
  const creditsSection = section('web-credits-title', [renderCredits(detail, songState.error)]);
  creditsSection.classList.add('song-section');
  page.append(creditsSection);
  const similarBody = el('div', 'song-similar');
  if (!detail) {
    similarBody.append(
      songState.error ? emptyNode('web-song-similar-empty') : el('p', 'song-note', t('web-loading')),
    );
  } else if (!Array.isArray(detail.similar) || detail.similar.length === 0) {
    similarBody.append(emptyNode('web-song-similar-empty'));
  } else {
    const similar = detail.similar.map(normalizeTrack);
    const ids = similar.map((item) => item.id);
    similarBody.append(trackTable(similar, { ids }, { showAlbum: true }));
  }
  const similarSection = section('web-similar-title', [similarBody]);
  similarSection.classList.add('song-section');
  page.append(similarSection);
  return page;
}

async function fetchSongDetail(id) {
  const detailState = state.songDetail;
  if (!detailState || detailState.trackId !== id) {
    return;
  }
  const request = (state.songDetailRequest = (state.songDetailRequest || 0) + 1);
  try {
    const res = await api(`/api/song?track=${encodeURIComponent(id)}`);
    if (request !== state.songDetailRequest || !state.songDetail || state.songDetail.trackId !== id) {
      return;
    }
    if (!res.ok) {
      state.songDetail = { trackId: id, loading: false, data: null, error: true };
    } else {
      const data = await res.json();
      if (Array.isArray(data.similar)) {
        data.similar.forEach((raw) => {
          const normalized = normalizeTrack(raw);
          if (normalized.id) {
            state.trackById.set(normalized.id, normalized);
          }
        });
      }
      state.songDetail = { trackId: id, loading: false, data, error: false };
    }
  } catch (error) {
    if (request !== state.songDetailRequest || !state.songDetail || state.songDetail.trackId !== id) {
      return;
    }
    state.songDetail = { trackId: id, loading: false, data: null, error: true };
  }
  const route = parseRoute();
  if (route.name === 'song' && route.key === id) {
    const scroll = viewNode.scrollTop;
    renderView();
    viewNode.scrollTop = scroll;
  }
}

function renderView() {
  const route = parseRoute();
  markNav(route);
  viewNode.replaceChildren();
  let node;
  switch (route.name) {
    case 'search':
      node = renderSearch();
      break;
    case 'recents':
      node = renderRecents();
      break;
    case 'sources':
      node = renderSources();
      break;
    case 'settings':
      node = renderSettingsPage();
      break;
    case 'songs':
      node = renderSongs();
      break;
    case 'albums':
      node = renderAlbums();
      break;
    case 'artists':
      node = renderArtists();
      break;
    case 'playlists':
      node = renderPlaylists();
      break;
    case 'playlist':
      node = renderPlaylist(route.key);
      break;
    case 'playlist-folder':
      node = renderPlaylistFolder(route.key);
      break;
    case 'album':
      node = renderAlbum(route.key);
      break;
    case 'artist':
      node = renderArtist(route.key);
      break;
    case 'song':
      node = renderSong(route.key);
      break;
    case 'picks':
      node = renderPicksPage();
      break;
    case 'releases':
      node = renderReleasesPage();
      break;
    case 'radio':
      node = renderRadioPage();
      break;
    case 'genre':
      node = renderGenrePage(route.key);
      break;
    case 'folders':
      node = renderFoldersPage(route.key);
      break;
    case 'pins':
      node = renderPinsPage();
      break;
    case 'customize':
      node = renderCustomizePage();
      break;
    case 'user':
      node = renderUserPage(route.key);
      break;
    case 'account': {
      const account = state.account;
      node =
        account && account.page
          ? renderUserPage(account.id)
          : pageNode(null, [emptyNode('web-account-no-page')]);
      break;
    }
    default:
      node = renderHome();
      break;
  }
  viewNode.append(node);
  viewNode.scrollTop = 0;
  updateCurrentMarkers();
  updatePinUi();
  updateSelectionUi();
}

/* ---- queue ---- */

function queueRow(entry, upcomingIndex, playing, options = {}) {
  const isCurrent = upcomingIndex === null;
  const track = entry.id ? state.trackById.get(entry.id) : null;
  const cover = coverEl('cover-row', entryKey(entry), track ? track.cover : null);
  const meta = el('div', 'row-meta');
  meta.append(el('span', 'row-title', entry.name || ''));
  if (entry.artists) {
    meta.append(el('span', 'row-artist', entry.artists));
  }
  if (isCurrent) {
    const row = el('div', 'queue-row current');
    row.append(cover, meta);
    const end = el('span');
    if (playing) {
      const bars = el('span', 'playing-bars');
      bars.append(el('i'), el('i'), el('i'));
      end.append(bars);
    }
    row.append(end);
    return row;
  }
  const row = el('div', 'queue-row upcoming');
  row.dataset.trackId = entry.id || '';
  row.dataset.queueIndex = String(upcomingIndex);
  row.draggable = true;
  row.addEventListener('dragstart', (event) => {
    state.dragPayload = {
      kind: 'queue-move',
      fromIndex: upcomingIndex,
      uid: entry.uid,
      id: entry.id || '',
    };
    if (event.dataTransfer) {
      event.dataTransfer.effectAllowed = 'move';
      event.dataTransfer.setData('text/plain', entry.id ? String(entry.id) : '');
    }
    row.classList.add('dragging');
  });
  row.addEventListener('dragend', () => {
    state.dragPayload = null;
    row.classList.remove('dragging');
  });
  row.addEventListener('dragover', (event) => {
    if (state.dragPayload && state.dragPayload.kind === 'queue-move') {
      event.preventDefault();
    }
  });
  row.addEventListener('drop', (event) => {
    if (!state.dragPayload || state.dragPayload.kind !== 'queue-move') {
      return;
    }
    event.preventDefault();
    event.stopPropagation();
    const payload = state.dragPayload;
    state.dragPayload = null;
    if (payload.fromIndex !== upcomingIndex) {
      sendIntent({ kind: 'move_upcoming', from: payload.fromIndex, to: upcomingIndex });
    }
  });
  const pick = el('button', 'queue-pick');
  pick.type = 'button';
  pick.append(cover, meta);
  pick.addEventListener('click', () =>
    sendIntent({ kind: 'select', position: { part: 'upcoming', index: upcomingIndex } }),
  );
  row.append(pick);
  if (options.menu !== false) {
    const menu = el('button', 'icon-button queue-menu');
    menu.type = 'button';
    const label = t('web-more');
    menu.setAttribute('aria-label', label);
    menu.setAttribute('title', label);
    menu.append(icon('ellipsis'));
    menu.addEventListener('click', (event) => {
      event.stopPropagation();
      openQueueMenu(entry, upcomingIndex, options.total ?? upcomingIndex + 1);
    });
    row.append(menu);
  }
  return row;
}

function historyRow(entry, historyIndex, options = {}) {
  const id = entry.id ? String(entry.id) : '';
  const track = id ? state.trackById.get(id) : null;
  const cover = coverEl('cover-row', entryKey(entry), track ? track.cover : null);
  const meta = el('div', 'row-meta');
  meta.append(el('span', 'row-title', entry.name || ''));
  if (entry.artists) {
    meta.append(el('span', 'row-artist', entry.artists));
  }
  const row = el('div', 'queue-row upcoming history');
  row.dataset.trackId = id;
  row.draggable = Boolean(id);
  row.addEventListener('dragstart', (event) => {
    if (!id) {
      event.preventDefault();
      return;
    }
    state.dragPayload = { kind: 'tracks', ids: [id], trackId: id };
    if (event.dataTransfer) {
      event.dataTransfer.effectAllowed = 'copy';
      event.dataTransfer.setData('text/plain', id);
    }
    row.classList.add('dragging');
  });
  row.addEventListener('dragend', () => {
    state.dragPayload = null;
    row.classList.remove('dragging');
  });
  const pick = el('button', 'queue-pick');
  pick.type = 'button';
  const label = t('web-play');
  pick.setAttribute('aria-label', label);
  pick.setAttribute('title', label);
  pick.append(cover, meta);
  pick.addEventListener('click', () =>
    sendIntent({ kind: 'select', position: { part: 'past', index: historyIndex } }),
  );
  row.append(pick);
  if (options.menu !== false) {
    const menu = el('button', 'icon-button queue-menu');
    menu.type = 'button';
    const menuLabel = t('web-more');
    menu.setAttribute('aria-label', menuLabel);
    menu.setAttribute('title', menuLabel);
    menu.append(icon('ellipsis'));
    menu.addEventListener('click', (event) => {
      event.stopPropagation();
      openHistoryMenu(entry, historyIndex);
    });
    row.append(menu);
  }
  return row;
}

function renderQueue() {
  const snapshot = state.snapshot;
  const panel = $('queue-content');
  const hero = $('now-queue');
  panel.replaceChildren();
  hero.replaceChildren();
  if (!snapshot) {
    panel.append(el('p', 'queue-empty', t('web-connecting')));
    hero.append(el('li', 'queue-empty', t('web-connecting')));
    return;
  }
  const past = snapshot.past || [];
  const current = snapshot.current;
  const upcoming = snapshot.upcoming || [];

  if (past.length > 0) {
    panel.append(el('h3', 'queue-heading', t('web-queue-history')));
    past.forEach((entry, index) => panel.append(historyRow(entry, index)));
  }

  panel.append(el('h3', 'queue-heading', t('web-now-playing')));
  if (current) {
    panel.append(queueRow(current, null, snapshot.playing));
  } else {
    panel.append(el('p', 'queue-empty', t('web-nothing-playing')));
  }

  panel.append(el('h3', 'queue-heading', t('web-queue')));
  if (upcoming.length === 0) {
    panel.append(el('p', 'queue-empty', t('web-queue-empty')));
  } else {
    upcoming.forEach((entry, index) =>
      panel.append(queueRow(entry, index, false, { total: upcoming.length })),
    );
  }
  const clear = $('queue-clear');
  clear.disabled = upcoming.length === 0;

  if (past.length > 0) {
    hero.append(el('li', 'queue-heading', t('web-queue-history')));
    past.forEach((entry, index) => {
      const item = el('li');
      item.append(historyRow(entry, index, { menu: false }));
      hero.append(item);
    });
  }
  if (upcoming.length === 0) {
    hero.append(el('li', 'queue-empty', t('web-queue-empty')));
  } else {
    upcoming.forEach((entry, index) => {
      const item = el('li');
      item.append(queueRow(entry, index, false, { menu: false }));
      hero.append(item);
    });
  }
  updateCurrentMarkers();
}

/* ---- lyrics ---- */

function lyricTime() {
  const snapshot = state.snapshot;
  if (!snapshot) {
    return 0;
  }
  if (ownsPlayback(snapshot)) {
    return player.currentTime || 0;
  }
  return (Number(snapshot.position_ms) || 0) / 1000;
}

function syncLyricsForTrack(current) {
  const id = current && current.id ? current.id : null;
  if (state.lyrics.trackId === id) {
    return;
  }
  state.lyrics = {
    trackId: id,
    status: id ? 'idle' : 'empty',
    sheets: [],
    selected: 0,
    request: state.lyrics.request + 1,
  };
  renderLyrics();
  if (id && state.nowOpen && state.nowPanel === 'lyrics') {
    fetchLyrics(id);
  }
}

function ensureLyrics() {
  const current = state.snapshot ? state.snapshot.current : null;
  if (!current || !current.id) {
    renderLyrics();
    return;
  }
  if (state.lyrics.trackId !== current.id) {
    state.lyrics = {
      trackId: current.id,
      status: 'idle',
      sheets: [],
      selected: 0,
      request: state.lyrics.request + 1,
    };
  }
  if (state.lyrics.status === 'idle') {
    fetchLyrics(current.id);
  } else {
    renderLyrics();
  }
}

async function fetchLyrics(trackId) {
  state.lyrics.trackId = trackId;
  state.lyrics.status = 'loading';
  state.lyrics.sheets = [];
  state.lyrics.selected = 0;
  const request = ++state.lyrics.request;
  renderLyrics();
  try {
    const res = await api(`/api/lyrics?track=${encodeURIComponent(trackId)}`);
    if (request !== state.lyrics.request || state.lyrics.trackId !== trackId) {
      return;
    }
    if (res.status === 401) {
      showToken();
      return;
    }
    if (!res.ok) {
      state.lyrics.status = 'failed';
      renderLyrics();
      return;
    }
    const data = await res.json();
    if (request !== state.lyrics.request || state.lyrics.trackId !== trackId) {
      return;
    }
    state.lyrics.sheets = Array.isArray(data.sheets) ? data.sheets : [];
    state.lyrics.status = state.lyrics.sheets.length
      ? 'ready'
      : data.status === 'instrumental'
        ? 'instrumental'
        : data.status === 'failed'
          ? 'failed'
          : 'missing';
    renderLyrics();
  } catch (error) {
    if (request === state.lyrics.request) {
      state.lyrics.status = 'failed';
      renderLyrics();
    }
  }
}

function seekLyricsTo(milliseconds) {
  const snapshot = state.snapshot;
  if (!snapshot || !snapshot.current || !ownsPlayback(snapshot)) {
    return;
  }
  try {
    player.currentTime = Math.max(0, Number(milliseconds) / 1000);
    updateProgress();
    beat();
  } catch (error) {
    /* the stream may still refuse an early seek */
  }
}

function lyricsSheetNode(sheet) {
  const lines = [];
  if (sheet.synced && Array.isArray(sheet.lines)) {
    for (const line of sheet.lines) {
      const node = el('p', 'lyric-line');
      node.dataset.start = String(Number(line.start_ms) || 0);
      if (Array.isArray(line.words) && line.words.length > 0) {
        const words = el('span', 'lyric-words');
        for (const word of line.words) {
          const span = el('span', 'lyric-word', word.text || '');
          span.dataset.start = String(Number(word.start_ms) || 0);
          span.dataset.end = String(Number(word.end_ms) || 0);
          words.append(span);
        }
        node.append(words);
      } else {
        node.append(document.createTextNode(line.text || ''));
      }
      if (line.romanized) {
        node.append(el('span', 'lyric-romanized', line.romanized));
      }
      if (Array.isArray(line.secondary)) {
        for (const lane of line.secondary) {
          if (lane.text) {
            node.append(el('span', 'lyric-secondary', lane.text));
          }
          if (lane.romanized) {
            node.append(el('span', 'lyric-romanized', lane.romanized));
          }
        }
      }
      node.addEventListener('click', () => seekLyricsTo(node.dataset.start));
      lines.push(node);
    }
  } else {
    const plain = el('div', 'lyric-plain');
    const textLines = String(sheet.plain || '').split('\n');
    const romanLines = sheet.plain_romanized
      ? String(sheet.plain_romanized).split('\n')
      : [];
    textLines.forEach((text, index) => {
      const line = el('p');
      line.append(document.createTextNode(text));
      if (romanLines[index]) {
        line.append(el('span', 'lyric-romanized', romanLines[index]));
      }
      plain.append(line);
    });
    lines.push(plain);
  }
  return lines;
}

function renderLyrics() {
  const content = $('lyrics-content');
  const select = $('lyrics-source');
  if (!content || !select) {
    return;
  }
  content.replaceChildren();
  select.replaceChildren();
  select.hidden = true;
  const current = state.snapshot ? state.snapshot.current : null;
  const lyrics = state.lyrics;
  if (!current || current.id !== lyrics.trackId) {
    content.append(el('p', 'lyric-note', t('web-lyrics-nothing')));
    return;
  }
  switch (lyrics.status) {
    case 'idle':
    case 'loading':
      content.append(el('p', 'lyric-note', t('web-lyrics-loading')));
      return;
    case 'instrumental':
      content.append(el('p', 'lyric-note', t('web-lyrics-instrumental')));
      return;
    case 'missing':
      content.append(el('p', 'lyric-note', t('web-lyrics-missing')));
      return;
    case 'failed':
      content.append(el('p', 'lyric-note', t('web-lyrics-failed')));
      return;
    default:
      break;
  }
  if (lyrics.sheets.length === 0) {
    content.append(el('p', 'lyric-note', t('web-lyrics-missing')));
    return;
  }
  const selected = Math.min(lyrics.selected, lyrics.sheets.length - 1);
  if (lyrics.sheets.length > 1) {
    select.hidden = false;
    lyrics.sheets.forEach((sheet, index) => {
      const option = el('option', null, sheet.source || '');
      option.value = String(index);
      select.append(option);
    });
    select.value = String(selected);
  }
  const sheet = lyrics.sheets[selected];
  for (const node of lyricsSheetNode(sheet)) {
    content.append(node);
  }
  if (sheet.credit && sheet.credit.name) {
    const credit = el('p', 'lyric-credit');
    credit.append(document.createTextNode(`${t('web-lyrics-from')} `));
    const link = el('a', null, sheet.credit.name);
    link.href = sheet.credit.url;
    link.target = '_blank';
    link.rel = 'noopener';
    credit.append(link);
    content.append(credit);
  }
  if (sheet.attribution && sheet.attribution.page) {
    const credit = el('p', 'lyric-credit');
    const link = el('a', null, sheet.attribution.submitter && sheet.attribution.submitter.name
      ? sheet.attribution.submitter.name
      : sheet.source || '');
    link.href = sheet.attribution.page;
    link.target = '_blank';
    link.rel = 'noopener';
    credit.append(link);
    content.append(credit);
  }
  content.scrollTop = 0;
  updateLyricsProgress();
}

function updateLyricsProgress() {
  if (!state.nowOpen || state.nowPanel !== 'lyrics') {
    return;
  }
  const content = $('lyrics-content');
  if (!content) {
    return;
  }
  const lines = content.querySelectorAll('.lyric-line');
  if (lines.length === 0) {
    return;
  }
  const at = lyricTime() * 1000;
  let active = -1;
  for (let index = 0; index < lines.length; index++) {
    if (Number(lines[index].dataset.start) <= at) {
      active = index;
    } else {
      break;
    }
  }
  lines.forEach((line, index) => {
    const isActive = index === active;
    line.classList.toggle('active', isActive);
    if (isActive) {
      if (line.dataset.active !== '1') {
        line.dataset.active = '1';
        const contentRect = content.getBoundingClientRect();
        const lineRect = line.getBoundingClientRect();
        const target =
          content.scrollTop +
          (lineRect.top - contentRect.top) -
          content.clientHeight / 2 +
          lineRect.height / 2;
        const maxScroll = Math.max(0, content.scrollHeight - content.clientHeight);
        content.scrollTo({
          top: Math.max(0, Math.min(maxScroll, target)),
          behavior: window.matchMedia('(prefers-reduced-motion: reduce)').matches
            ? 'auto'
            : 'smooth',
        });
      }
      const words = line.querySelectorAll('.lyric-word');
      words.forEach((word) => {
        const start = Number(word.dataset.start) || 0;
        const end = Number(word.dataset.end) || 0;
        word.classList.toggle('sung', at >= end);
      });
    } else {
      delete line.dataset.active;
    }
  });
}

/* ---- now playing overlay ---- */

function setNowPanel(panel) {
  const previous = state.nowPanel;
  const next = ['queue', 'lyrics'].includes(panel) ? panel : 'artwork';
  state.nowPanel = next;
  localStorage.setItem(NOW_PANEL_KEY, next);
  $('now-view').dataset.panel = next;
  const layout = document.querySelector('.now-layout');
  if (layout && previous !== next) {
    layout.classList.remove('panel-enter');
    void layout.offsetWidth;
    layout.classList.add('panel-enter');
  }
  document.querySelectorAll('.now-tab').forEach((tab) => {
    const selected = tab.dataset.nowPanel === next;
    tab.setAttribute('aria-selected', selected ? 'true' : 'false');
    tab.tabIndex = selected ? 0 : -1;
  });
  if (next === 'queue') {
    renderQueue();
  }
  if (next === 'lyrics') {
    ensureLyrics();
    renderLyrics();
  }
}

function setNowOpen(open) {
  const view = $('now-view');
  clearTimeout(state.nowCloseTimer);
  if (open) {
    state.nowOpen = true;
    view.hidden = false;
    view.classList.remove('now-closing');
    void view.offsetWidth;
    view.classList.add('now-open');
    setNowPanel(state.nowPanel);
    closeNav();
    if (document.body) {
      document.body.style.overflow = 'hidden';
    }
    return;
  }
  if (!state.nowOpen) {
    view.hidden = true;
    view.classList.remove('now-open');
    return;
  }
  state.nowOpen = false;
  view.classList.remove('now-open');
  if (document.body) {
    document.body.style.overflow = '';
  }
  const finish = () => {
    clearTimeout(state.nowCloseTimer);
    state.nowCloseTimer = 0;
    view.hidden = true;
    view.classList.remove('now-closing');
  };
  if (window.matchMedia('(prefers-reduced-motion: reduce)').matches) {
    finish();
    return;
  }
  view.classList.add('now-closing');
  const onEnd = (event) => {
    if (event.target !== view) {
      return;
    }
    view.removeEventListener('animationend', onEnd);
    finish();
  };
  view.addEventListener('animationend', onEnd);
  state.nowCloseTimer = setTimeout(finish, 280);
}

/* ---- event wiring ---- */

function registerPlayer() {
  registerPlaybackUnlock();
  player.addEventListener('playing', hideTapNotice);
  player.addEventListener('pause', hideTapNotice);
  player.addEventListener('timeupdate', updateProgress);
  player.addEventListener('loadedmetadata', () => {
    applyPendingSeek();
    updateProgress();
  });
  player.addEventListener('durationchange', updateProgress);
  player.addEventListener('playing', () => {
    updateProgress();
    updateFade();
    beat();
  });
  player.addEventListener('ended', () => {
    const current = state.snapshot ? state.snapshot.current : null;
    if (current && current.id && ownsPlayback(state.snapshot)) {
      sendIntent({ kind: 'ended', id: current.id });
    }
  });
  player.addEventListener('error', () => {
    if (state.snapshot && state.snapshot.current && player.getAttribute('src')) {
      toast('web-error');
    }
  });
  setInterval(beat, 5000);
  setInterval(updateFade, 50);
}

function registerControls() {
  document.querySelectorAll('[data-action]').forEach((button) => {
    button.addEventListener('click', () => {
      const action = button.dataset.action;
      if (action === 'toggle') {
        togglePlayback();
      } else if (action === 'previous') {
        sendIntent({ kind: 'previous' });
      } else if (action === 'next') {
        sendIntent({ kind: 'next' });
      } else if (action === 'shuffle') {
        const snapshot = state.snapshot;
        if (snapshot) {
          sendIntent({ kind: 'set_shuffle', on: !snapshot.shuffle });
        }
      } else if (action === 'repeat') {
        cycleRepeat();
      }
    });
  });

  document.querySelectorAll('[data-seek]').forEach((input) => {
    const seek = () => {
      if (!ownsPlayback(state.snapshot)) {
        return;
      }
      if (!Number.isFinite(player.duration) || player.duration <= 0) {
        return;
      }
      const ratio = Number(input.value) / 1000;
      player.currentTime = ratio * player.duration;
      updateProgress();
    };
    input.addEventListener('input', seek);
    input.addEventListener('change', () => {
      if (!ownsPlayback(state.snapshot)) {
        return;
      }
      seek();
      beat();
    });
  });

  $('like-button').addEventListener('click', () => {
    const current = state.snapshot ? state.snapshot.current : null;
    if (current && current.id) {
      setPin('track', current.id, !isPinned('track', current.id));
    }
  });

  $('volume').addEventListener('input', () => {
    setVolume(Number($('volume').value) / 100);
  });

  let lastVolume = state.masterVolume > 0 ? state.masterVolume : 1;
  $('mute').addEventListener('click', () => {
    if (state.masterVolume > 0) {
      lastVolume = state.masterVolume;
      setVolume(0);
    } else {
      setVolume(lastVolume);
    }
  });
}

function registerChrome() {
  $('menu-toggle').addEventListener('click', () => {
    state.navOpen = !state.navOpen;
    appNode.classList.toggle('nav-open', state.navOpen);
    updateScrim();
  });
  $('scrim').addEventListener('click', () => {
    closeNav();
    if (state.queueOpen) {
      setQueueOpen(false);
    }
  });
  document.querySelectorAll('.nav-row').forEach((row) => {
    row.addEventListener('click', () => {
      closeNav();
      if (state.nowOpen) {
        setNowOpen(false);
      }
    });
  });
  $('queue-close').addEventListener('click', () => setQueueOpen(false));
  $('queue-clear').addEventListener('click', () => sendIntent({ kind: 'clear_upcoming' }));
  $('sheet-scrim').addEventListener('click', closeSheet);
  $('dialog-scrim').addEventListener('click', closeDialog);
  $('dialog-cancel').addEventListener('click', closeDialog);
  $('dialog-form').addEventListener('submit', (event) => {
    event.preventDefault();
    const submit = state.dialogSubmit;
    const extraInputs = [...$('dialog-extra').querySelectorAll('[data-field]')];
    const value = extraInputs.length
      ? Object.fromEntries(
          extraInputs.map((input) => [
            input.dataset.field,
            input.type === 'checkbox' ? input.checked : input.value.trim(),
          ]),
        )
      : $('dialog-input').value.trim();
    closeDialog();
    if (submit) {
      Promise.resolve(submit(value));
    }
  });
  $('sessions-button').addEventListener('click', openSessionsSheet);
  $('toggle-queue').addEventListener('click', () => setQueueOpen(!state.queueOpen));
  $('open-queue').addEventListener('click', () => setQueueOpen(!state.queueOpen));
  $('toggle-now-playing').addEventListener('click', () => setNowOpen(true));
  $('expand').addEventListener('click', () => setNowOpen(true));
  $('now-button').addEventListener('click', () => setNowOpen(true));
  $('now-close').addEventListener('click', () => setNowOpen(false));
  $('lyrics-source').addEventListener('change', (event) => {
    state.lyrics.selected = Number(event.target.value) || 0;
    renderLyrics();
  });
  const nowTabs = [...document.querySelectorAll('.now-tab')];
  nowTabs.forEach((tab, index) => {
    tab.addEventListener('click', () => setNowPanel(tab.dataset.nowPanel));
    tab.addEventListener('keydown', (event) => {
      if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) {
        return;
      }
      event.preventDefault();
      const next =
        event.key === 'Home'
          ? 0
          : event.key === 'End'
            ? nowTabs.length - 1
            : (index + (event.key === 'ArrowRight' ? 1 : -1) + nowTabs.length) %
              nowTabs.length;
      const target = nowTabs[next];
      setNowPanel(target.dataset.nowPanel);
      target.focus();
    });
  });
  setNowPanel(state.nowPanel);

  $('nav-back').addEventListener('click', () => history.back());
  $('nav-forward').addEventListener('click', () => history.forward());
  $('refresh').addEventListener('click', refreshLibrary);

  $('token-form').addEventListener('submit', (event) => {
    event.preventDefault();
    const value = $('token').value.trim();
    if (value) {
      localStorage.setItem(TOKEN_KEY, value);
    } else {
      localStorage.removeItem(TOKEN_KEY);
    }
    $('token').value = '';
    hideToken();
    connect();
  });

  window.addEventListener('hashchange', routeChanged);
  window.addEventListener('popstate', routeChanged);
  document.addEventListener('click', (event) => {
    if (
      event.defaultPrevented ||
      event.button > 0 ||
      event.metaKey ||
      event.ctrlKey ||
      event.shiftKey ||
      event.altKey
    ) {
      return;
    }
    const link =
      event.target instanceof Element ? event.target.closest('a[href^="#/"]') : null;
    if (!link || link.hasAttribute('download')) {
      return;
    }
    const href = link.getAttribute('href');
    if (!href) {
      return;
    }
    event.preventDefault();
    navigate(href);
  });
  window.addEventListener('resize', () => {
    updateScrim();
    if (window.innerWidth >= 740) {
      closeNav();
    }
  });
  window.addEventListener('offline', () => toast('web-offline'));
  window.addEventListener('online', () => connect());
  window.addEventListener('pagehide', () => {
    beat();
    leaveClient();
  });
  document.addEventListener('visibilitychange', () => {
    if (!document.hidden) {
      registerClient();
      beat();
      updateProgress();
    }
  });

  document.addEventListener('keydown', (event) => {
    if (event.key === 'Escape') {
      if (!$('sheet-layer').hidden) {
        closeSheet();
        return;
      }
      if (!$('dialog-layer').hidden) {
        closeDialog();
        return;
      }
      closeNav();
      if (state.queueOpen) {
        setQueueOpen(false);
      }
      if (state.nowOpen) {
        setNowOpen(false);
      }
      return;
    }
    if (
      event.target.closest &&
      event.target.closest('input, textarea, select, button, a, [role="button"], [contenteditable]')
    ) {
      return;
    }
    if (event.key === ' ' && state.snapshot && state.snapshot.current) {
      event.preventDefault();
      togglePlayback();
    }
  });
}

function registerWorker() {
  if (!('serviceWorker' in navigator)) {
    return;
  }
  window.addEventListener('load', () => {
    navigator.serviceWorker.register('/sw.js').catch(() => {
      /* insecure contexts (plain http on a LAN address) cannot install a worker */
    });
  });
}

registerWorker();
registerMediaSession();
registerPlayer();
registerControls();
bindDropZones();
registerChrome();
loadOfflineTracks();
renderVolume();
applySettings();
if (window.matchMedia) {
  window.matchMedia('(prefers-color-scheme: dark)').addEventListener('change', () => {
    if (state.settings.theme === 'system') {
      applySettings();
    }
  });
}
loadStrings().then(connect);
