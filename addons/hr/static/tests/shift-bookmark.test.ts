/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { expect, test, vi } from "vitest";
import { clientActions, clientActionRedirects, type ClientActionRedirectEnvironment } from "../../../web/static/src/client/registry.js";

test("a saved roster bookmark resolves its authorized native Gantt in the same menu and companies", async () => {
  await import("../src/client.js");
  const call = vi.fn().mockResolvedValue({ id: 83, wire_major: 1, target: "current" });
  const environment = {
    route: { action: "82", menu: "91", cids: ["4"], debug: "1" },
    context: { allowed_company_ids: [4] }, signal: new AbortController().signal, rpc: { call },
  } as unknown as ClientActionRedirectEnvironment;
  expect(clientActions.has("hr.shift_roster")).toBe(false);
  const redirect = clientActionRedirects.get("hr.shift_roster");
  await expect(redirect(environment)).resolves.toEqual({ action: "83", menu: "91", cids: ["4"], debug: "1", view_type: "gantt" });
  expect(call).toHaveBeenCalledWith("ir.actions.act_window", "erp_load_web_action_ref", {
    xml_id: "hr.shift_window", context: environment.context,
  }, { signal: environment.signal });
  call.mockRejectedValueOnce(new Error("Access denied"));
  await expect(redirect(environment)).rejects.toThrow("Access denied");
});
