/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { expect, it, vi } from "vitest";
import type { ClientActionEnvironment } from "@erpforall/client";
import { workspace } from "../src/client.js";

it("opens an authorized folder with a bounded metadata query and loads version history only on selection", async () => {
  const host = document.createElement("div"),
    run = (job: () => Promise<void>) => void job(),
    calls: { model: string; args: Record<string, unknown> }[] = [];
  const rpc = {
    call: vi.fn(async (model, method, args) => {
      if (model === "ir.config.setting") return { wire_major: 1, values: [
        { key: "web.document_viewer_max_pages", value: 2000 }, { key: "web.document_viewer_print_max_pages", value: 100 },
      ] };
      if (method === "erp_favorites") return [];
      if (method === "erp_share_reader") return true;
      expect(method).toBe("web_search_read");
      calls.push({ model, args });
      if (model === "documents.folder")
        return {
          records: JSON.stringify(args.domain).includes('"parent_id","=",false')
            ? [{ id: 10, name: "Finance", private: true }]
            : [],
          length: 1,
        };
      if (model === "documents.version")
        return {
          records: [
            {
              id: 4,
              sequence: 1,
              attachment_id: 5,
              name: "Summary.pdf",
              mimetype: "application/pdf",
              file_size: 100,
            },
          ],
          length: 1,
        };
      return {
        records: [
          {
            id: 2,
            current_version_id: { id: 4, attachment_id: 5 },
            name: "Summary.pdf",
            mimetype: "application/pdf",
            file_size: 100,
          },
        ],
        length: 1,
      };
    }),
  };
  const env = {
    rpc,
    host,
    currentCompanyId: 7,
    editorLocale: { lang: "en_US" },
    run,
    notice: vi.fn(),
    open: vi.fn(),
  } as unknown as ClientActionEnvironment;
  const handle = await workspace(env);
  const button = (s: string) => [...host.querySelectorAll("button")].find((b) => b.textContent === s)!;
  expect(calls.map((c) => c.model)).not.toContain("documents.version");
  expect(host.querySelector('button[aria-label="Preview Summary.pdf"]')).not.toBeNull();
  button("Finance").click();
  await vi.waitFor(() =>
    expect(
      calls.some(
        (c) => c.model === "documents.document" && JSON.stringify(c.args.domain).includes('"folder_id","=",10'),
      ),
    ).toBe(true),
  );
  const sharing = host.querySelector("details")!;
  expect(sharing.hidden).toBe(false);
  const login = sharing.querySelector("input")!;
  login.value = "reader@example.test";
  button("Grant access").click();
  await vi.waitFor(() => expect(rpc.call).toHaveBeenCalledWith("documents.folder", "erp_share_reader", {
    ids: [10], login: "reader@example.test", enabled: true, context: { allowed_company_ids: [7], active_test: false },
  }, { write: true }));
  button("Summary.pdf").click();
  await vi.waitFor(() => expect(host.textContent).toContain("Version history"));
  expect(host.querySelector("a")?.getAttribute("href")).toBe("/erp/content/5?download=true");
  button("Open record").click();
  expect(env.open).toHaveBeenCalledWith({
    type: "ir.actions.act_window", name: "Document", res_model: "documents.document", res_id: 2,
    views: [[false, "form"]], target: "current",
  });
  button("Version details").click();
  expect(env.open).toHaveBeenCalledWith({
    type: "ir.actions.act_window", name: "Version details", res_model: "documents.version", res_id: 4,
    views: [[false, "form"]], target: "current",
  });
  expect(calls.every((c) => (c.args.limit as number) <= 60)).toBe(true);
  expect(rpc.call.mock.calls.filter(([model]) => model === "ir.config.setting")).toHaveLength(1);
  handle.dispose();
  expect(host.children.length).toBe(0);
});

it("opens a new file request in its folder and assigns an open request by account login", async () => {
  const host = document.createElement("div");
  const open = vi.fn(), openAction = vi.fn();
  let pending = Promise.resolve();
  const call = vi.fn(async (model, method, args) => {
    if (method === "erp_assign_user") return true;
    if (model === "documents.folder" && JSON.stringify(args.domain).includes('"parent_id","=",false'))
      return { records: [{ id: 12, name: "Intake" }], length: 1 };
    if (model === "documents.request") return { records: [{ id: 19, name: "Proof", state: "open" }], length: 1 };
    return { records: [], length: 0 };
  });
  const handle = await workspace({
    rpc: { call }, host, open, openAction, currentCompanyId: 7, editorLocale: { lang: "en_US" },
    run: (job: () => Promise<void>) => { pending = job(); }, notice: vi.fn(),
  } as unknown as ClientActionEnvironment);
  const action = (label: string) => [...host.querySelectorAll("button")].find((item) => item.textContent === label)!;
  action("Intake").click();
  const mode = host.querySelector<HTMLSelectElement>('[aria-label="File status"]')!;
  mode.value = "requests";
  mode.dispatchEvent(new Event("change"));
  await vi.waitFor(() => expect(host.textContent).toContain("Proof"));
  action("Request a file").click();
  await pending;
  expect(openAction).toHaveBeenCalledWith({
    xmlId: "documents.request_action", viewMode: "form", domain: [], context: { default_folder_id: 12 },
  });
  action("Proof").click();
  await pending;
  expect(open).toHaveBeenCalledWith({
    type: "ir.actions.act_window", name: "File request", res_model: "documents.request", res_id: 19,
    views: [[false, "form"]], target: "current",
  });
  host.querySelector<HTMLInputElement>("tbody details input")!.value = "records@example.test";
  action("Assign").click();
  await pending;
  await vi.waitFor(() => expect(call).toHaveBeenCalledWith("documents.request", "erp_assign_user", expect.objectContaining({
    ids: [19], login: "records@example.test",
  }), { write: true }));
  handle.dispose();
});
