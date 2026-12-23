// Hantera service worker. Served from /sw.js with __VERSION__ replaced by the build's asset
// hash, so every deploy installs a fresh worker and drops the previous caches.
const VERSION = "__VERSION__";
const STATIC = `hantera-static-${VERSION}`;
const PAGES = "hantera-pages";
const SHELL = [
  `/static/app.css?v=${VERSION}`,
  `/static/js/htmx.min.js?v=${VERSION}`,
  `/static/js/sortable.min.js?v=${VERSION}`,
  `/static/js/app.js?v=${VERSION}`,
  `/static/js/emoji.js?v=${VERSION}`,
  "/static/icons/icon-192.png",
  "/offline",
];

self.addEventListener("install", (e) => {
  e.waitUntil(caches.open(STATIC).then((c) => c.addAll(SHELL)).then(() => self.skipWaiting()));
});

self.addEventListener("activate", (e) => {
  e.waitUntil(
    caches.keys()
      .then((keys) => Promise.all(keys.filter((k) => k.startsWith("hantera-static-") && k !== STATIC).map((k) => caches.delete(k))))
      .then(() => self.clients.claim()),
  );
});

self.addEventListener("message", (e) => {
  // Signing out: forget every page this device kept for offline use.
  if (e.data === "signed-out") e.waitUntil(caches.delete(PAGES));
});

self.addEventListener("fetch", (e) => {
  const req = e.request;
  const url = new URL(req.url);
  if (req.method !== "GET" || url.origin !== location.origin) return;

  // Versioned static files never change: cache first.
  if (url.pathname.startsWith("/static/")) {
    e.respondWith(
      caches.match(req).then((hit) => hit || fetch(req).then((res) => {
        if (res.ok && url.searchParams.has("v")) { const copy = res.clone(); caches.open(STATIC).then((c) => c.put(req, copy)); }
        return res;
      })),
    );
    return;
  }

  // Pages: always the network; the last good copy (or the offline page) only when it's down.
  if (req.mode === "navigate") {
    e.respondWith(
      fetch(req)
        .then((res) => {
          if (res.ok && res.headers.get("content-type")?.startsWith("text/html")) {
            const copy = res.clone();
            caches.open(PAGES).then((c) => c.put(req, copy));
          }
          return res;
        })
        .catch(() => caches.match(req, { cacheName: PAGES }).then((hit) => hit || caches.match("/offline"))),
    );
  }
});

// ── Push ─────────────────────────────────────────────────────────────────

self.addEventListener("push", (e) => {
  let msg = {};
  try { msg = e.data ? e.data.json() : {}; } catch { msg = { title: "Hantera", body: e.data ? e.data.text() : "" }; }
  const title = msg.title || "Hantera";
  e.waitUntil(
    self.registration.showNotification(title, {
      body: msg.body || "",
      tag: msg.tag || undefined,
      renotify: Boolean(msg.tag),
      icon: "/static/icons/icon-192.png",
      badge: "/static/icons/favicon-64.png",
      data: { url: safePath(msg.url), id: msg.id ?? null },
      // Done / Later / Skip today on smart reminders. Phones show the first two or three.
      actions: Array.isArray(msg.actions) ? msg.actions.map((a) => ({ action: String(a.action), title: String(a.title) })) : [],
      timestamp: Date.now(),
    }),
  );
});

function safePath(p) {
  return typeof p === "string" && p.startsWith("/") && !p.startsWith("//") ? p : "/";
}

self.addEventListener("notificationclick", (e) => {
  e.notification.close();
  const id = e.notification.data?.id;
  if (["done", "later", "skip"].includes(e.action) && Number.isInteger(id)) {
    // Answered from the notification itself: no need to open Hantera.
    e.waitUntil(fetch(`/nudges/${id}/${e.action}`, { method: "POST", credentials: "same-origin" }));
    return;
  }
  const target = new URL(safePath(e.notification.data?.url), location.origin).href;
  e.waitUntil(
    self.clients.matchAll({ type: "window", includeUncontrolled: true }).then(async (wins) => {
      for (const w of wins) {
        if (new URL(w.url).origin === location.origin) {
          await w.focus();
          return w.navigate ? w.navigate(target) : undefined;
        }
      }
      return self.clients.openWindow(target);
    }),
  );
});

// The push service rotated this device's subscription: register the new one, proving
// it's the same device with the old endpoint (there's no page here to carry a CSRF token).
self.addEventListener("pushsubscriptionchange", (e) => {
  e.waitUntil((async () => {
    const old = e.oldSubscription;
    let sub = e.newSubscription;
    if (!sub) {
      const key = await fetch("/push/key", { credentials: "same-origin" }).then((r) => r.ok ? r.text() : null);
      if (!key) return;
      sub = await self.registration.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: key });
    }
    await fetch("/push/renew", {
      method: "POST",
      credentials: "same-origin",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ old_endpoint: old ? old.endpoint : null, subscription: sub.toJSON() }),
    });
  })());
});
