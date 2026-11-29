/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { expect, test, vi } from "vitest";
import type { ClientActionEnvironment } from "@erpforall/client";
import { conversation, tickets } from "../src/portal.js";

const item = { id: 19, name: "Replacement", reference: "HD-19", state: "open" };
const detail = { ...item, owner: "Repair Team", next_action: "Collect the parcel", next_update_at: "2025-01-01 10:00:00",
  actor: "support", can_reply: false, agent: false, rating: 0, events: [], before_event: 0,
  milestones: [{ kind: "return", body: "Return received", reference: "RET-47", at: "2025-01-01 09:00:00" }] };
function mount(tag: string) {
  const call = vi.fn(async (_model: string, method: string) => method === "portal_index" ? { tickets: [item], teams: [], before_id: 0 } : detail);
  const env = { host: document.createElement("div"), controls: document.createElement("div"),
    editorLocale: { lang: "en_US", tz: "Asia/Jakarta" }, action: { tag, params: { ticket_id: 19 } },
    rpc: { call }, run: (f: () => Promise<void>) => void f(), notice: vi.fn(),
  } as unknown as ClientActionEnvironment;
  return { env, call };
}
test("a supervisor contact can read the owner, promise and released reference on one screen", async () => {
  const { env } = mount("helpdesk.my_tickets");
  const screen = await tickets(env);
  const link = [...env.host.querySelectorAll("button")].find(b => b.textContent?.includes("HD-19"));
  expect(link).toBeDefined(); link!.click();
  await vi.waitFor(() => expect(env.host.textContent).toContain("RET-47"));
  expect(env.host.textContent).toContain("Repair Team");
  expect(env.host.textContent).toContain("Collect the parcel");
  expect(env.host.textContent).toContain("Overdue");
  expect(env.host.querySelector("textarea")).toBeNull();
  screen.dispose();
});
test("internal conversation requests the selected ticket through an authorized detail method", async () => {
  const { env, call } = mount("helpdesk.public_conversation");
  const screen = await conversation(env);
  expect(call).toHaveBeenCalledWith("helpdesk.ticket", "agent_detail", expect.objectContaining({ ticket_id: 19 }), expect.anything());
  screen.dispose();
});
