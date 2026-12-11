/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { expect, test, vi } from "vitest";
import type { ClientActionEnvironment } from "@erpforall/client";
import { quotations } from "../src/portal.js";

test("a customer follows the email link, reviews the offer and confirms once", async () => {
  history.replaceState({}, "", "/erp/action-71?cids=2&active_id=42");
  const quote = { id: 42, name: "Q42", state: "sent", lines: [], currency: "IDR", total: "100",
    untaxed: "100", tax: "0", terms: "<p>Payment on delivery</p>", customer: "Demo Buyer", revision: "reviewed", online_signature: true };
  let accepted = false;
  const call = vi.fn(async (_model, method, args) => {
    expect(args.order_id).toBe(42);
    if (method === "portal_quotation") return accepted ? { ...quote, state: "sale", signed_by: "Demo Buyer" } : quote;
    expect(method).toBe("portal_accept_quotation");
    expect(args).toMatchObject({ revision: "reviewed", accept_terms: true, context: { allowed_company_ids: [2] } });
    accepted = true;
  });
  let job: Promise<void> | undefined;
  const env = { host: document.createElement("main"), rpc: { call }, action: { id: 71 }, currentCompanyId: 2,
    run: (run: () => Promise<void>) => { job = run(); } } as unknown as ClientActionEnvironment;
  const screen = await quotations(env);
  expect(env.host.textContent).toContain("Payment on delivery");
  const form = env.host.querySelector("form")!;
  form.dispatchEvent(new Event("submit", { cancelable: true }));
  expect(call).toHaveBeenCalledTimes(1);
  form.querySelector("input")!.checked = true;
  form.dispatchEvent(new Event("submit", { cancelable: true }));
  await job;
  expect(call).toHaveBeenCalledTimes(3);
  expect(env.host.textContent).toContain("Accepted · Demo Buyer");
  expect(env.host.querySelector("form")).toBeNull();
  screen.dispose();
  history.replaceState({}, "", "/");
});
