/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
// @vitest-environment node
import { once } from "node:events";
import type { AddressInfo } from "node:net";
import { expect, test, vi } from "vitest";
import { createReportDpiServer } from "../scripts/browser-report-dpi-server.mjs";

test("report fixture sends a fixed error when reading the upstream response fails", async () => {
  const request = globalThis.fetch;
  const upstream = vi.fn().mockResolvedValueOnce(new Response('{"status":"saved"}', { status: 201 }))
    .mockResolvedValueOnce({ status: 200, text: async () => { throw new Error("internal failure details"); } });
  vi.stubGlobal("fetch", upstream);
  const server = createReportDpiServer({
    origin: "http://127.0.0.1:8000", cookies: "", js: Buffer.alloc(0), css: Buffer.alloc(0),
  });
  server.listen(0, "127.0.0.1");
  try {
    await once(server, "listening");
    const url = `http://127.0.0.1:${(server.address() as AddressInfo).port}/erp/json/2/model/method`;
    const forwarded = await request(url, { method: "POST", body: "{}" });
    expect(forwarded.status).toBe(201);
    expect(await forwarded.json()).toEqual({ status: "saved" });

    const failed = await request(url, { method: "POST", body: "{}" });
    expect(failed.status).toBe(500);
    expect(failed.headers.get("content-type")).toBe("text/plain; charset=utf-8");
    expect(await failed.text()).toBe("Report settings fixture could not complete the ERP request.");
  } finally {
    vi.unstubAllGlobals();
    await new Promise<void>((resolve, reject) => server.close(error => error ? reject(error) : resolve()));
  }
});
