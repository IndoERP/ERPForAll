/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { afterEach, expect, test, vi } from "vitest";
import { isPortalBootstrap, PortalApp, readPortalActions } from "../src/client/portal-shell.js";
import { registerClientAction, type ClientActionEnvironment } from "../src/client/registry.js";
import { registerTranslations, resetTranslations } from "../src/client/translate.js";
import type { RpcClient } from "../src/client/transport.js";

const TASKS = "test_portal.tasks", INVOICES = "test_portal.invoices";
const mounted: { tag: string; env: ClientActionEnvironment }[] = [];
const disposed: string[] = [];
for (const tag of [TASKS, INVOICES]) {
  registerClientAction(tag, {
    async create(env) {
      mounted.push({ tag, env });
      env.host.append(Object.assign(document.createElement("p"), { textContent: `screen ${tag}` }));
      return { dispose: () => { disposed.push(tag); } };
    },
  });
}

const actions = [{ id: 11, name: "My tasks", tag: TASKS }, { id: 12, name: "My invoices", tag: INVOICES }];
function bootstrap(overrides: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    wire_major: 1, registry_version: "1", asset_version: "a", identity: { uid: 7, name: "Pat Portal", internal: false },
    companies: [], current_company_id: 1, allowed_company_ids: [1], active_company_ids: [1],
    locale: { lang: "en_US", tz: "UTC", direction: "ltr", decimal_point: ".", thousands_sep: ",", grouping: [3, 0], date_format: "%m/%d/%Y", time_format: "%H:%M:%S" },
    csrf: { logout: "token-1" }, renderers: [], attachment_limits: null, rpc_body_bytes: null, thread_reconnect_ms: null,
    portal_actions: actions, ...overrides,
  };
}
/** A fake RPC that answers `erp_load_web_client_action` for the listed actions, recording every call. */
function fakeRpc(calls: unknown[][]): RpcClient {
  return {
    call: vi.fn(async (model: string, method: string, args: Record<string, unknown>) => {
      calls.push([model, method, args]);
      const id = (args["ids"] as number[])[0]!;
      const action = actions.find(entry => entry.id === id)!;
      return { wire_major: 1, result: { kind: "client", id, name: action.name, tag: action.tag, params: {} } };
    }),
  } as unknown as RpcClient;
}
function host(): HTMLElement {
  const node = document.createElement("div");
  document.body.append(node);
  return node;
}

afterEach(() => {
  mounted.length = 0;
  disposed.length = 0;
  resetTranslations();
  document.body.replaceChildren();
  history.replaceState(null, "", "/");
});

test("only a bootstrap that lists portal actions is a portal bootstrap", () => {
  expect(isPortalBootstrap(bootstrap())).toBe(true);
  const internal = bootstrap({ identity: { uid: 7, name: "Ann", internal: true } });
  delete internal["portal_actions"];
  expect(isPortalBootstrap(internal)).toBe(false);
  expect(isPortalBootstrap(null)).toBe(false);
  expect(isPortalBootstrap([])).toBe(false);
});

test("malformed portal actions are refused by name", () => {
  expect(readPortalActions(bootstrap())).toEqual(actions);
  expect(() => readPortalActions(bootstrap({ portal_actions: [] }))).toThrow("Invalid portal actions.");
  expect(() => readPortalActions(bootstrap({ portal_actions: [actions[0], actions[0]] }))).toThrow("Invalid portal actions.");
  expect(() => readPortalActions(bootstrap({ portal_actions: [{ id: "11", name: "x", tag: TASKS }] }))).toThrow();
  expect(() => new PortalApp(host(), bootstrap({ identity: { uid: 7, name: "Ann", internal: true } }), { rpc: fakeRpc([]) }))
    .toThrow("A portal bootstrap must name a portal user.");
});

test("the portal shell shows the brand, one tab per portal action and a sign-out form, and opens the first action", async () => {
  const calls: unknown[][] = [];
  const root = host();
  const app = new PortalApp(root, bootstrap(), { rpc: fakeRpc(calls) });
  await app.start();

  expect(root.querySelector(".portal-brand")?.textContent).toBe("ERPForAll");
  const tabs = [...root.querySelectorAll<HTMLButtonElement>(".portal-tab")];
  expect(tabs.map(tab => tab.textContent)).toEqual(["My tasks", "My invoices"]);
  expect(tabs.map(tab => tab.getAttribute("aria-selected"))).toEqual(["true", "false"]);
  // No internal navigation: no app menu, no company switcher.
  expect(root.querySelector("[data-client-navigation], .app-navigation, .company-selector")).toBeNull();
  const form = root.querySelector<HTMLFormElement>(".portal-user-menu form")!;
  expect(root.querySelector(".portal-user-menu summary")?.textContent).toBe("Pat Portal");
  expect(form.getAttribute("action")).toBe("/erp/session/logout");
  expect(form.method).toBe("post");
  expect(form.querySelector<HTMLInputElement>("input[name=csrf_token]")?.value).toBe("token-1");
  expect(form.querySelector("button")?.textContent).toBe("Sign out");

  expect(calls).toEqual([["ir.actions.client", "erp_load_web_client_action", { ids: [11], wire_major: 1, context: { allowed_company_ids: [1], lang: "en_US", tz: "UTC" } }]]);
  expect(mounted.map(entry => entry.tag)).toEqual([TASKS]);
  expect(mounted[0]!.env.action).toEqual({ id: 11, name: "My tasks", tag: TASKS, params: {} });
  expect(mounted[0]!.env.companies).toEqual([]);
  expect(root.querySelector(".portal-content")?.textContent).toContain(`screen ${TASKS}`);
  expect(window.location.pathname).toBe("/erp/action-11");
  app.dispose();
  expect(disposed).toEqual([TASKS]);
});

test("a tab switches the screen, the address picks a listed action, and nothing else opens", async () => {
  history.replaceState(null, "", "/erp/action-12");
  const calls: unknown[][] = [];
  const root = host();
  const app = new PortalApp(root, bootstrap(), { rpc: fakeRpc(calls) });
  await app.start();
  expect(mounted.map(entry => entry.tag)).toEqual([INVOICES]);

  await app.open(11);
  expect(disposed).toEqual([INVOICES]);
  expect(mounted.map(entry => entry.tag)).toEqual([INVOICES, TASKS]);
  expect([...root.querySelectorAll(".portal-tab")].map(tab => tab.getAttribute("aria-selected"))).toEqual(["true", "false"]);

  await expect(app.open(99)).rejects.toThrow("This screen is not available in the portal.");
  // A screen may not navigate elsewhere from the portal.
  await expect(mounted[1]!.env.open({ kind: "window" })).rejects.toThrow("This screen cannot open other screens in the portal.");
  expect(calls).toHaveLength(2);
  app.dispose();
});

test("an address naming an unlisted action opens the first listed one", async () => {
  history.replaceState(null, "", "/erp/action-99");
  const app = new PortalApp(host(), bootstrap(), { rpc: fakeRpc([]) });
  await app.start();
  expect(mounted.map(entry => entry.tag)).toEqual([TASKS]);
  app.dispose();
});

test("a failed open shows the error in place of the screen", async () => {
  const rpc = { call: vi.fn(async () => { throw new Error("You may not read this client action."); }) } as unknown as RpcClient;
  const root = host();
  const app = new PortalApp(root, bootstrap(), { rpc });
  await app.start();
  const alert = root.querySelector(".portal-content [role=alert]");
  expect(alert?.textContent).toContain("You may not read this client action.");
  expect(mounted).toEqual([]);
  app.dispose();
});

test("the portal shell's own texts follow the user's language", async () => {
  registerTranslations("id", { "Sign out": "Keluar", "Portal": "Portal" });
  const root = host();
  const app = new PortalApp(root, bootstrap({ locale: { ...bootstrap()["locale"] as object, lang: "id_ID" } }), { rpc: fakeRpc([]) });
  await app.start();
  expect(root.querySelector(".portal-user-menu button")?.textContent).toBe("Keluar");
  app.dispose();
});
