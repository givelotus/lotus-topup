const cacheName = 'top-up-public-assets-1';

self.addEventListener('activate', (event) => {
  event.waitUntil(caches.keys().then((names) => Promise.all(
    names.filter((name) => name.startsWith('top-up-public-assets-') && name !== cacheName)
      .map((name) => caches.delete(name)),
  )));
});

self.addEventListener('fetch', (event) => {
  const { request } = event;
  const url = new URL(request.url);
  if (request.method !== 'GET' || url.origin !== self.location.origin || url.search) return;
  if (!url.pathname.startsWith('/assets/') && !/^\/icon-(192|512)\.png$/.test(url.pathname)) return;
  event.respondWith(caches.open(cacheName).then(async (cache) => {
    const existing = await cache.match(request);
    if (existing) return existing;
    const response = await fetch(request);
    if (response.ok && !response.headers.get('Cache-Control')?.includes('no-store')) {
      await cache.put(request, response.clone());
    }
    return response;
  }));
});
