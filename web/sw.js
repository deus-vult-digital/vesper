// Versioned network-first service worker for the Vesper Guardian Console PWA.
// Bump CACHE_NAME on UI releases so mobile PWAs drop stale assets automatically.
const CACHE_NAME = "vesper-shell-v0.18.35";
const SHELL_ASSETS = ["/", "/app.css", "/app.js", "/icon.svg", "/manifest.webmanifest"];

self.addEventListener("install", (event) => {
  event.waitUntil(
    caches
      .open(CACHE_NAME)
      .then((cache) => cache.addAll(SHELL_ASSETS).catch(() => {}))
      .then(() => self.skipWaiting())
  );
});

self.addEventListener("activate", (event) => {
  event.waitUntil(
    caches
      .keys()
      .then((keys) =>
        Promise.all(keys.filter((k) => k !== CACHE_NAME).map((k) => caches.delete(k)))
      )
      .then(() => self.clients.claim())
  );
});

self.addEventListener("fetch", (event) => {
  const url = new URL(event.request.url);
  // Never cache live API, SSE, auth, or export endpoints.
  if (event.request.method !== "GET" || url.pathname.startsWith("/api/")) {
    return;
  }
  event.respondWith(
    fetch(event.request)
      .then((resp) => {
        if (resp && resp.ok && url.origin === self.location.origin) {
          const clone = resp.clone();
          caches.open(CACHE_NAME).then((c) => c.put(event.request, clone)).catch(() => {});
        }
        return resp;
      })
      .catch(() => caches.match(event.request))
  );
});

// Alerts from the Hub. Every push must show something, or the phone turns alerts off.
self.addEventListener("push", (event) => {
  let alert = {};
  try { alert = event.data.json(); } catch (_) {}
  event.waitUntil(
    self.registration.showNotification(alert.title || "Vesper", {
      body: alert.body || "Open Vesper to see what's new.",
      icon: "/icon.svg",
      data: { route: alert.route || "overview" },
    })
  );
});

self.addEventListener("notificationclick", (event) => {
  event.notification.close();
  const url = new URL(`/#${event.notification.data.route}`, self.location.origin).href;
  event.waitUntil((async () => {
    const [open] = await self.clients.matchAll({ type: "window" });
    if (open) {
      try { await ((await open.navigate(url)) || open).focus(); return; } catch (_) {}
    }
    await self.clients.openWindow(url);
  })());
});
