/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { afterEach, expect, test, vi } from "vitest";
import type { ClientActionEnvironment, RpcClient } from "@erpforall/client";
import { installed } from "../src/native.js";
import { LayoutStore } from "../src/store.js";

afterEach(() => {
  document.body.replaceChildren();
  vi.restoreAllMocks();
});

test("the existing report editor saves labels and whole item order without replacing ERP fields", async () => {
  for (const name of ["showModal", "close"] as const) {
    Object.defineProperty(HTMLDialogElement.prototype, name, {
      configurable: true,
      value(this: HTMLDialogElement) {
        this.open = name === "showModal";
        if (!this.open) this.dispatchEvent(new Event("close"));
      },
    });
  }
  const source = { name: "Delivery slip", model: "stock.picking", report: "stock.report_deliveryslip" };
  const parts = ["Source Document", "Scheduled Date", "o.name"].map((label, i) => ({
    id: String(i),
    label,
    text: i < 2,
    style: i === 2,
    kind: i < 2 ? "Label" : "Field",
    group: i < 2 ? "info" : null,
    source: "stock.picking_header",
  }));
  let saved: Record<string, unknown> | undefined;
  const call = vi.fn(async (model: string, method: string, params: Record<string, unknown>) => {
    expect(model).toBe("report.design");
    expect(params["context"]).toEqual({ allowed_company_ids: [8] });
    switch (method) {
      case "erp_installed_reports":
        return [source];
      case "erp_template_parts":
        return { ...source, parts, series: "51", digest: "source-version" };
      case "search_read":
        return saved ? [{ ...saved, id: 3 }] : [];
      case "create":
        saved = (params["vals_list"] as Record<string, unknown>[])[0];
        return [3];
      default:
        throw new Error(method);
    }
  });
  const rpc = { call } as unknown as RpcClient;
  let work: Promise<void> | undefined;
  const env = {
    rpc,
    run: (f: () => Promise<void>) => {
      work = f();
    },
  } as unknown as ClientActionEnvironment;
  await installed(env, new LayoutStore(rpc, 8));
  const click = (selector: string) => document.querySelector<HTMLButtonElement>(selector)!.click();
  click(".rd-library button");
  await work;
  const text = document.querySelector<HTMLInputElement>('.rd-native input[aria-label="Printed text"]')!;
  text.value = "Order reference";
  text.dispatchEvent(new Event("input"));
  click('.rd-native-order button[aria-label$=" down"]');
  click('.rd-native-parts button[aria-label="o.name"]');
  expect(document.querySelector('.rd-native input[aria-label="Printed text"]')).toBeNull();
  const size = document.querySelector<HTMLInputElement>('.rd-native input[type="range"]')!;
  size.value = "14";
  size.dispatchEvent(new Event("input"));
  click('.rd-native [aria-label="Save draft"]');
  await vi.waitFor(() => expect(saved).toBeDefined());
  expect(saved).toMatchObject({
    series: "51",
    revision: 1,
    company_id: 8,
    state: "draft",
    target: "ir.actions.report",
  });
  expect(JSON.parse(String(saved!["layout"]))).toEqual({
    schema: 1,
    digest: "source-version",
    changes: { "0": { text: "Order reference" }, "2": { size: 14 } },
    order: { info: ["1", "0"] },
  });
});
