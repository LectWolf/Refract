const cacheName = 'refract-offline-page-v2';
const page = '/refract-offline.html';
const script = '/refract-offline-view.js';
const logo = '/MCII-White-Icon.svg';

self.addEventListener('install', (event) => {
  event.waitUntil(caches.open(cacheName).then((cache) => cache.addAll([
    new Request(page, { cache: 'reload' }),
    new Request(script, { cache: 'reload' }),
    new Request(logo, { cache: 'reload' }),
  ])).then(() => self.skipWaiting()));
});

self.addEventListener('activate', (event) => {
  event.waitUntil((async () => {
    const names = await caches.keys();
    await Promise.all(names.filter((name) => name.startsWith('refract-offline-page-') && name !== cacheName)
      .map((name) => caches.delete(name)));
    await self.clients.claim();
  })());
});

async function navigate(request) {
  let response;
  try {
    response = await fetch(request);
    if (response.status < 500) return response;
  } catch {
    // Try the installed page when navigation cannot reach the origin.
  }
  const cache = await caches.open(cacheName);
  return (await cache.match(page)) ?? response ?? Response.error();
}

self.addEventListener('fetch', (event) => {
  const request = event.request;
  const url = new URL(request.url);
  if (request.method !== 'GET' || url.origin !== self.location.origin) return;

  if (url.pathname === script || url.pathname === logo) {
    event.respondWith(caches.open(cacheName).then(async (cache) => (await cache.match(request)) ?? fetch(request)));
  } else if (request.mode === 'navigate' &&
    (url.pathname === '/' || /^\/(?:models|docs|login|register|studio|portal|console)(?:\/|$)/.test(url.pathname))) {
    event.respondWith(navigate(request));
  }
});
