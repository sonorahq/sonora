// Caches the shell's static files plus explicit offline downloads: the library snapshot falls
// back when offline, covers cache stale-while-revalidate, and tracks put in the offline cache play
// from there when the server cannot be reached. Live events and mutations never cache.

const VERSION = '__BUILD_VERSION__';
const CACHE = `sonora-shell-${VERSION}`;
const DATA_CACHE = 'sonora-data-v1';
const COVERS_CACHE = 'sonora-covers-v1';
const AUDIO_CACHE = 'sonora-audio-v1';
const SHELL = [
  '/',
  '/app.js?v=__BUILD_VERSION__',
  '/app.css?v=__BUILD_VERSION__',
  '/manifest.webmanifest',
  '/icon.svg',
  '/icon-180.png',
  '/icon-192.png',
  '/icon-512.png',
  '/icons/house.svg',
  '/icons/search.svg',
  '/icons/clock.svg',
  '/icons/plug.svg',
  '/icons/music.svg',
  '/icons/sparkles.svg',
  '/icons/bell.svg',
  '/icons/radio.svg',
  '/icons/folder.svg',
  '/icons/disc-3.svg',
  '/icons/user.svg',
  '/icons/settings.svg',
  '/icons/monitor.svg',
  '/icons/smartphone.svg',
  '/icons/tablet.svg',
  '/icons/list-music.svg',
  '/icons/list.svg',
  '/icons/heart.svg',
  '/icons/heart-filled.svg',
  '/icons/pin.svg',
  '/icons/play.svg',
  '/icons/pause.svg',
  '/icons/play-filled.svg',
  '/icons/pause-filled.svg',
  '/icons/skip-back.svg',
  '/icons/skip-forward.svg',
  '/icons/shuffle.svg',
  '/icons/repeat.svg',
  '/icons/repeat-one.svg',
  '/icons/volume.svg',
  '/icons/volume-x.svg',
  '/icons/maximize.svg',
  '/icons/minimize.svg',
  '/icons/panel-right-open.svg',
  '/icons/panel-left-open.svg',
  '/icons/refresh-cw.svg',
  '/icons/ellipsis.svg',
  '/icons/chevron-left.svg',
  '/icons/chevron-right.svg',
  '/icons/chevron-down.svg',
  '/icons/x.svg',
  '/icons/plus.svg',
];

self.addEventListener('install', (event) => {
  event.waitUntil(
    caches
      .open(CACHE)
      .then((cache) => cache.addAll(SHELL))
      .then(() => self.skipWaiting()),
  );
});

self.addEventListener('activate', (event) => {
  event.waitUntil(
    caches
      .keys()
      .then((keys) =>
        Promise.all(
          keys
            .filter((key) => key.startsWith('sonora-shell-') && key !== CACHE)
            .map((key) => caches.delete(key)),
        ),
      )
      .then(() => self.clients.claim()),
  );
});

self.addEventListener('fetch', (event) => {
  const request = event.request;
  if (request.method !== 'GET') {
    return;
  }
  const url = new URL(request.url);
  if (url.origin !== self.location.origin) {
    return;
  }
  if (url.pathname === '/api/library' || url.pathname === '/api/state') {
    const key = `${url.pathname}${url.search}`;
    event.respondWith(
      fetch(request)
        .then((response) => {
          if (!response.ok) {
            return response;
          }
          const copy = response.clone();
          const headers = new Headers(copy.headers);
          headers.delete('cache-control');
          const stored = new Response(copy.body, {
            status: response.status,
            statusText: response.statusText,
            headers,
          });
          return caches
            .open(DATA_CACHE)
            .then((cache) => cache.put(key, stored))
            .catch(() => {})
            .then(() => response);
        })
        .catch(() =>
          caches
            .open(DATA_CACHE)
            .then((cache) => cache.match(key))
            .then((hit) => hit || Response.error()),
        ),
    );
    return;
  }
  if (url.pathname.startsWith('/cover/')) {
    event.respondWith(
      caches.open(COVERS_CACHE).then((cache) =>
        cache.match(request).then((hit) =>
          hit ||
          fetch(request)
            .then((response) => {
              if (response.ok) {
                cache.put(request, response.clone());
              }
              return response;
            })
            .catch(() => Response.error()),
        ),
      ),
    );
    return;
  }
  if (url.pathname.startsWith('/stream/') || url.pathname.startsWith('/pcm/')) {
    event.respondWith(
      fetch(request).catch(() =>
        caches.open(AUDIO_CACHE).then((cache) =>
          cache.match(request, { ignoreVary: true }).then((hit) => hit || Response.error()),
        ),
      ),
    );
    return;
  }
  if (url.pathname.startsWith('/api/')) {
    return;
  }
  event.respondWith(
    caches.open(CACHE).then((cache) =>
      fetch(request)
        .then((response) => {
          if (response.ok) {
            cache.put(request, response.clone());
          }
          return response;
        })
        .catch(() =>
          cache.match(request).then((hit) => hit || cache.match('/')),
        ),
    ),
  );
});
