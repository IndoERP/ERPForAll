/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { expect, it, vi } from "vitest";
import type { ClientActionEnvironment } from "@erpforall/client";
import { editor } from "../src/client.js";

it("keeps unsaved recipients in the draft and sends only after saving their ordered roles", async () => {
  const root = document.createElement("div"),
    jobs: Promise<void>[] = [];
  const rpc = {
    call: vi.fn(async (_model, _method, args) => {
      if (_method === "web_search_read") return { length: 0, records: [] };
      return null;
    }),
  };
  const open = vi.fn(),
    env = {
      host: root,
      action: { params: { request: 6 } },
      currentCompanyId: 2,
      editorLocale: { lang: "en" },
      rpc,
      run: (job: () => Promise<void>) => jobs.push(job()),
      open,
    } as unknown as ClientActionEnvironment;
  const handle = await editor(env);
  const button = (s: string) => [...root.querySelectorAll("button")].find((b) => b.textContent === s)!;
  button("Add recipient").click();
  for (const [label, value] of [
    ["Full name", "Nadia"],
    ["Email", "nadia@example.invalid"],
  ]) {
    const field = root.querySelector<HTMLInputElement>('input[aria-label="' + label + '"]')!;
    field.value = value!;
    field.dispatchEvent(new Event("input"));
  }
  expect(handle.edits?.dirty()).toBe(true);
  button("Send for signature").click();
  await Promise.all(jobs);
  expect(rpc.call.mock.calls.slice(-2).map((c) => c[1])).toEqual(["erp_set_recipients", "action_send"]);
  expect(rpc.call.mock.calls.at(-2)?.[2].recipients).toEqual([
    { name: "Nadia", email: "nadia@example.invalid", role: "signer", sequence: 1 },
  ]);
  expect(open).toHaveBeenCalledWith({
    type: "ir.actions.act_window", name: "Signing request", res_model: "sign.request", res_id: 6,
    views: [[false, "form"]], target: "current",
  });
  expect(handle.edits?.dirty()).toBe(false);
  handle.dispose();
});

it("groups pasted spreadsheet recipients into independent requests and rejects malformed rows", async () => {
  const { batchFromRows } = await import("../src/batch.js");
  const rows =
    "Agreement A\tA\ta@example.invalid\tbuyer\t1\nAgreement A\tB\tb@example.invalid\tseller\t2\nAgreement B\tC\tc@example.invalid\tbuyer\t1";
  const items = batchFromRows(rows, 7);
  expect(items.map((r) => [r.name, r.recipients.length])).toEqual([
    ["Agreement A", 2],
    ["Agreement B", 1],
  ]);
  expect(() => batchFromRows("A\tB", 7)).toThrow("row 1");
  expect(() => batchFromRows(rows, 0)).toThrow("Validity");
});
