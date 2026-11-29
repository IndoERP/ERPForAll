/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { createServer } from "node:http";

export function createReportDpiServer({ origin, cookies, js, css }) {
  return createServer(async (request, response) => {
    if (request.url.startsWith("/erp/json/2/")) {
      try {
        let body = "";
        for await (const chunk of request) body += chunk;
        const reply = await fetch(origin + request.url, { method: "POST", headers: {
          cookie: cookies, "content-type": "application/json", "sec-fetch-site": "same-origin",
        }, body });
        const payload = await reply.text();
        response.writeHead(reply.status, { "content-type": "application/json" });
        response.end(payload);
      } catch {
        response.writeHead(500, { "content-type": "text/plain; charset=utf-8" });
        response.end("Report settings fixture could not complete the ERP request.");
      }
      return;
    }
    if (request.url === "/fixture.js") { response.setHeader("Content-Type", "text/javascript"); response.end(js); return; }
    if (request.url === "/client.css") { response.setHeader("Content-Type", "text/css"); response.end(css); return; }
    response.setHeader("Content-Type", "text/html; charset=utf-8");
    response.end('<!doctype html><html lang="en" data-theme="light"><head><title>Report settings smoke</title><link rel="stylesheet" href="/client.css"></head><body><main><div id="notice" role="status"></div><div id="error" role="alert"></div><div id="host"></div></main><script type="module" src="/fixture.js"></script></body></html>');
  });
}
