// Minimal service worker so mobile browsers treat Vesper as an installable PWA.
self.addEventListener("install", () => self.skipWaiting());
self.addEventListener("activate", (event) => event.waitUntil(self.clients.claim()));
self.addEventListener("fetch", (event) => {
  // Always go straight to the Tailscale-served vesperd backend for fresh state.
  if (event.request.url.includes("/api/")) return;
  event.respondWith(fetch(event.request));
});
