/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
// @vitest-environment node
import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";
import { describe, expect, it, vi } from "vitest";

const worker = readFileSync(new URL("../../crates/erp-server/src/web/shell-worker.js", import.meta.url), "utf8");
const origin = "https://erp.example.test";

function harness(fetch: ReturnType<typeof vi.fn>) {
  type RequestInfo = { method: string; mode: string; url: string };
  type Handler = (event: { request: RequestInfo; respondWith: (response: Promise<Response>) => void }) => void;
  let handle: Handler;
  runInNewContext(worker, { URL, Response, fetch, self: {
    location: { origin },
    addEventListener(name: string, listener: Handler) { if (name === "fetch") handle = listener; },
  } });
  return (path: string, mode = "navigate", method = "GET") => {
    const request = { url: new URL(path, origin).href, mode, method };
    let response: Promise<Response> | undefined;
    handle({ request, respondWith(result) { response = result; } });
    return response;
  };
}

describe("the workspace worker", () => {
  it("leaves assets, attachments, login, mutations and unrelated pages to the browser", () => {
    const network = vi.fn(), navigate = harness(network);
    for (const path of ["/erp/login", "/erp/session/logout", "/erp/content/42", "/erp/assets/abc.js", "/erp/json/2/x/read", "/erp/sign/abc", "/erp-other", "https://elsewhere.example/erp"]) {
      expect(navigate(path)).toBeUndefined();
    }
    expect(navigate("/erp", "cors")).toBeUndefined();
    expect(navigate("/erp", "navigate", "POST")).toBeUndefined();
    expect(network).not.toHaveBeenCalled();
  });
  it("forwards every online status and returns a fresh anonymous page on network failure", async () => {
    const denied = new Response("Sign in again", { status: 403 });
    const network = vi.fn().mockResolvedValueOnce(denied).mockRejectedValue(new TypeError("offline"));
    const navigate = harness(network);
    expect(await navigate("/erp")).toBe(denied);
    for (const path of ["/erp", "/erp/action-20", "/erp/sales-orders-12/private-record-7?cids=9"]) {
      const offline = await navigate(path);
      expect(offline?.status).toBe(503);
      expect(offline?.headers.get("Cache-Control")).toBe("no-store");
      const html = await offline?.text();
      expect(html).toContain("Try again");
      expect(html).not.toMatch(/private-record|cids=9|Sign in again/);
    }
    expect(network).toHaveBeenCalledTimes(4);
  });
});
