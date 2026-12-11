// SPDX-License-Identifier: MIT OR Apache-2.0
// The browser owns the cache of immutable release assets. Never save session documents,
// RPC results or attachments. A new worker takes over on the normal browser lifecycle.
self.addEventListener("activate", (event) => event.waitUntil(self.clients.claim()));

self.addEventListener("fetch", (event) => {
  const request = event.request;
  if (request.method !== "GET" || request.mode !== "navigate") return;
  const url = new URL(request.url);
  if (url.origin !== self.location.origin) return;
  if (url.pathname !== "/erp" && !/^\/erp\/(?:[a-z0-9]+-)+[0-9]+(?:\/[^/]+)?$/.test(url.pathname)) return;

  event.respondWith(fetch(request).catch(() => new Response(
    '<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Offline</title>' +
    '<style>:root{color-scheme:light dark;font:1rem/1.6 system-ui,sans-serif}body{min-height:90vh;margin:0;display:grid;place-items:center}main{max-width:29rem;padding:2rem}h1{font-size:1.7rem;line-height:1.2}a{display:inline-block;padding:.5rem 0}</style>' +
    '<main><h1>You’re offline</h1><p>Reconnect to open your workspace.</p><a href="">Try again</a></main></html>',
    { status: 503, headers: {
      "Content-Type": "text/html; charset=utf-8", "Cache-Control": "no-store",
      "Content-Security-Policy": "default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
      "Referrer-Policy": "no-referrer", "X-Content-Type-Options": "nosniff",
    } },
  )));
});
