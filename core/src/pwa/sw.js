const cache = "molo-share-pwa-0218";
const shell = ["/app/", ...["app.css", "app.js", "media.js", "transfers.js", "optical.js", "nearby.js", "storage-worker.js", "qr-libs.js",
  "manifest.webmanifest", "icon-180.png", "icon-192.png", "icon-512.png"].map(name => "/app/" + name)];
self.addEventListener("install", event => {
  event.waitUntil(caches.open(cache).then(store => store.addAll(shell)).then(() => self.skipWaiting()));
});
self.addEventListener("activate", event => {
  event.waitUntil(caches.keys().then(keys => Promise.all(keys
    .filter(key => key.startsWith("molo-share-pwa-") && key !== cache)
    .map(key => caches.delete(key)))).then(() => self.clients.claim()));
});
self.addEventListener("fetch", event => {
  const url = new URL(event.request.url);
  if (event.request.method !== "GET" || url.origin !== self.location.origin || !shell.includes(url.pathname)) return;
  event.respondWith(caches.open(cache).then(async store => {
    const saved = await store.match(url.pathname);
    if (event.request.mode !== "navigate" && saved) return saved;
    try {
      return await fetch(event.request);
    } catch (error) {
      if (saved) return saved;
      throw error;
    }
  }));
});
self.addEventListener("notificationclick", event => {
  event.notification.close();
  event.waitUntil(self.clients.matchAll({ type: "window" }).then(async clients => {
    const target = clients.find(client => new URL(client.url).pathname === "/app/");
    if (target) {
      await target.focus();
      target.postMessage({ type: "open-file", id: event.notification.data?.id });
    } else {
      await self.clients.openWindow("/app/#file=" + encodeURIComponent(event.notification.data?.id ?? ""));
    }
  }));
});
