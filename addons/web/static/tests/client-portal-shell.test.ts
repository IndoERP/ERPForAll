/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { afterEach, expect, test, vi } from "vitest";
import { isPortalBootstrap, PortalApp, portalLoginAddress, portalQuery, readPortalActions } from "../src/client/portal-shell.js";
import { registerClientAction, type ClientActionEnvironment } from "../src/client/registry.js";
import { registerTranslations, resetTranslations } from "../src/client/translate.js";
import { ClientError, type RpcClient } from "../src/client/transport.js";

const TASKS = "test_portal.tasks", INVOICES = "test_portal.invoices", EDITOR = "test_portal.editor";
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
/** An editable screen: one input, dirty while it holds text; `busy` while a save is pending. */
let editorBusy = false;
let saveFailure: Error | undefined;
let saveAttempts = 0;
const saved: string[] = [];
registerClientAction(EDITOR, {
  async create(env) {
    mounted.push({ tag: EDITOR, env });
    const input = Object.assign(document.createElement("input"), { name: "note" });
    env.host.append(input);
    return {
      dispose: () => { disposed.push(EDITOR); },
      edits: {
        dirty: () => input.value !== "",
        busy: () => editorBusy,
        save: async () => {
          saveAttempts++;
          if (saveFailure) throw saveFailure;
          saved.push(input.value); input.value = "";
        },
        discard: () => { input.value = ""; },
      },
    };
  },
});

const actions = [{ id: 11, name: "My tasks", tag: TASKS }, { id: 12, name: "My invoices", tag: INVOICES }];
const withEditor = [{ id: 10, name: "My note", tag: EDITOR }, ...actions];
function bootstrap(overrides: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    wire_major: 1, registry_version: "1", asset_version: "a", identity: { uid: 7, name: "Pat Portal", internal: false },
    companies: [], current_company_id: 1, allowed_company_ids: [1, 3], active_company_ids: [1, 3],
    locale: { lang: "en_US", tz: "UTC", direction: "ltr", decimal_point: ".", thousands_sep: ",", grouping: [3, 0], date_format: "%m/%d/%Y", time_format: "%H:%M:%S" },
    csrf: { logout: "token-1" }, renderers: [], attachment_limits: null, rpc_body_bytes: null, thread_reconnect_ms: null,
    portal_actions: actions, ...overrides,
  };
}
/** A fake RPC that answers `erp_load_web_client_action` for `listed`, recording every call. */
function fakeRpc(calls: unknown[][], listed = withEditor): RpcClient {
  return {
    call: vi.fn(async (model: string, method: string, args: Record<string, unknown>) => {
      calls.push([model, method, args]);
      const id = (args["ids"] as number[])[0]!;
      const action = listed.find(entry => entry.id === id)!;
      return { wire_major: 1, result: { kind: "client", id, name: action.name, tag: action.tag, params: {} } };
    }),
  } as unknown as RpcClient;
}
function host(): HTMLElement {
  const node = document.createElement("div");
  document.body.append(node);
  return node;
}
const tabs = (root: HTMLElement): HTMLButtonElement[] => [...root.querySelectorAll<HTMLButtonElement>(".portal-tab")];
const flush = async (): Promise<void> => { for (let i = 0; i < 10; i++) await Promise.resolve(); };

afterEach(() => {
  mounted.length = 0;
  disposed.length = 0;
  saved.length = 0;
  editorBusy = false;
  saveFailure = undefined;
  saveAttempts = 0;
  resetTranslations();
  vi.restoreAllMocks();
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
  expect(tabs(root).map(tab => tab.textContent)).toEqual(["My tasks", "My invoices"]);
  expect(tabs(root).map(tab => tab.getAttribute("aria-selected"))).toEqual(["true", "false"]);
  // No internal navigation: no app menu, no company switcher.
  expect(root.querySelector("[data-client-navigation], .app-navigation, .company-selector")).toBeNull();
  const form = root.querySelector<HTMLFormElement>(".portal-user-menu form")!;
  expect(root.querySelector(".portal-user-menu summary")?.textContent).toBe("Pat Portal");
  expect(form.getAttribute("action")).toBe("/erp/session/logout");
  expect(form.method).toBe("post");
  expect(form.querySelector<HTMLInputElement>("input[name=csrf_token]")?.value).toBe("token-1");
  expect(form.querySelector("button")?.textContent).toBe("Sign out");

  expect(calls).toEqual([["ir.actions.client", "erp_load_web_client_action", { ids: [11], wire_major: 1, context: { allowed_company_ids: [1, 3], lang: "en_US", tz: "UTC" } }]]);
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
  expect(tabs(root).map(tab => tab.getAttribute("aria-selected"))).toEqual(["true", "false"]);

  await expect(app.open(99)).rejects.toThrow("This screen is not available in the portal.");
  // A screen may not navigate elsewhere from the portal.
  await expect(mounted[1]!.env.open({ kind: "window" })).rejects.toThrow("This screen cannot open other screens in the portal.");
  expect(calls).toHaveLength(2);
  app.dispose();
});

test("selecting the active tab is a no-op", async () => {
  const calls: unknown[][] = [];
  const root = host();
  const app = new PortalApp(root, bootstrap(), { rpc: fakeRpc(calls) });
  await app.start();
  tabs(root)[0]!.click();
  await app.open(11);
  await flush();
  expect(calls).toHaveLength(1);
  expect(disposed).toEqual([]);
  expect(mounted.map(entry => entry.tag)).toEqual([TASKS]);
  app.dispose();
});

test("leaving a screen with unsaved changes asks first: Cancel keeps the screen and its value", async () => {
  const asked: string[][] = [];
  let answer: string | null = "Cancel";
  const root = host();
  const app = new PortalApp(root, bootstrap({ portal_actions: withEditor }), {
    rpc: fakeRpc([]),
    choose: async (title, _message, choices) => { asked.push([title, ...choices]); return answer; },
  });
  await app.start();
  const input = root.querySelector<HTMLInputElement>("input[name=note]")!;
  input.value = "draft text";

  await app.open(11);
  expect(asked).toEqual([["Unsaved changes", "Save", "Discard", "Cancel"]]);
  expect(root.querySelector<HTMLInputElement>("input[name=note]")).toBe(input);
  expect(input.value).toBe("draft text");
  expect(disposed).toEqual([]);
  expect(tabs(root).map(tab => tab.getAttribute("aria-selected"))).toEqual(["true", "false", "false"]);

  // Sign out goes through the same check: declined, the form is not sent.
  const submit = vi.spyOn(HTMLFormElement.prototype, "submit").mockImplementation(() => {});
  root.querySelector<HTMLFormElement>(".portal-user-menu form")!.dispatchEvent(new Event("submit", { cancelable: true }));
  await flush();
  expect(submit).not.toHaveBeenCalled();
  expect(input.value).toBe("draft text");

  // Save, then leave.
  answer = "Save";
  await app.open(11);
  expect(saved).toEqual(["draft text"]);
  expect(mounted.map(entry => entry.tag)).toEqual([EDITOR, TASKS]);
  app.dispose();
});

test("a busy screen is not left, and Discard drops the change", async () => {
  const root = host();
  const app = new PortalApp(root, bootstrap({ portal_actions: withEditor }), { rpc: fakeRpc([]), choose: async () => "Discard" });
  await app.start();
  editorBusy = true;
  await app.open(11);
  expect(mounted.map(entry => entry.tag)).toEqual([EDITOR]);
  expect(root.querySelector(".client-notice")?.textContent).toContain("Wait for the current operation to finish.");
  editorBusy = false;
  root.querySelector<HTMLInputElement>("input[name=note]")!.value = "x";
  await app.open(11);
  expect(saved).toEqual([]);
  expect(mounted.map(entry => entry.tag)).toEqual([EDITOR, TASKS]);
  app.dispose();
});

test("a job of a screen that was left fails silently, and a failing job of the open screen leaves it in place", async () => {
  const root = host();
  const app = new PortalApp(root, bootstrap(), { rpc: fakeRpc([]) });
  await app.start();
  let reject!: (error: Error) => void;
  mounted[0]!.env.run(() => new Promise<void>((_resolve, fail) => { reject = fail; }));
  await app.open(12);
  reject(new Error("late failure of tasks"));
  await flush();
  expect(root.querySelector(".portal-content")?.textContent).toContain(`screen ${INVOICES}`);
  expect(root.querySelector(".portal-content [role=alert]")).toBeNull();
  expect(root.textContent).not.toContain("late failure of tasks");

  mounted[1]!.env.run(async () => { throw new Error("invoices job failed"); });
  await flush();
  expect(root.querySelector(".portal-content")?.textContent).toContain(`screen ${INVOICES}`);
  expect(root.querySelector(".client-notice")?.textContent).toContain("invoices job failed");
  app.dispose();
});

test("the company choice and the debug switch follow tab changes, reloads and the sign-in after expiry", async () => {
  history.replaceState(null, "", "/erp/action-11?cids=3%2C1&debug=1");
  const app = new PortalApp(host(), bootstrap(), { rpc: fakeRpc([]) });
  await app.start();
  await app.open(12);
  expect(window.location.pathname + window.location.search).toBe("/erp/action-12?cids=3%2C1&debug=1");
  app.dispose();

  // A reload of the second tab opens it again, with the same companies.
  document.body.replaceChildren();
  mounted.length = 0;
  const reloaded = new PortalApp(host(), bootstrap(), { rpc: fakeRpc([]) });
  await reloaded.start();
  expect(mounted.map(entry => entry.tag)).toEqual([INVOICES]);
  expect(window.location.search).toBe("?cids=3%2C1&debug=1");
  reloaded.dispose();

  expect(portalQuery("?menu=4&cids=3&model=x&debug=1")).toBe("?cids=3&debug=1");
  expect(portalQuery("?menu=4")).toBe("");
  expect(portalLoginAddress({ pathname: "/erp/action-12", search: "?cids=3&menu=1" }))
    .toBe(`/erp/login?redirect=${encodeURIComponent("/erp/action-12?cids=3")}`);
});

test("an address naming an unlisted action opens the first listed one", async () => {
  history.replaceState(null, "", "/erp/action-99");
  const app = new PortalApp(host(), bootstrap(), { rpc: fakeRpc([]) });
  await app.start();
  expect(mounted.map(entry => entry.tag)).toEqual([TASKS]);
  app.dispose();
});

test("the tabs are one tab stop, moved with the arrow keys, Home and End", async () => {
  const three = [...actions, { id: 13, name: "My orders", tag: TASKS }];
  const root = host();
  const app = new PortalApp(root, bootstrap({ portal_actions: three }), { rpc: fakeRpc([], three) });
  await app.start();
  const panel = root.querySelector<HTMLElement>("[role=tabpanel]")!;
  const [first, second, third] = tabs(root);
  expect(tabs(root).map(tab => tab.tabIndex)).toEqual([0, -1, -1]);
  expect(tabs(root).every(tab => tab.getAttribute("aria-controls") === panel.id)).toBe(true);
  expect(panel.getAttribute("aria-labelledby")).toBe(first!.id);

  const key = async (tab: HTMLElement, name: string): Promise<void> => {
    tab.dispatchEvent(new KeyboardEvent("keydown", { key: name, bubbles: true, cancelable: true }));
    await flush();
  };
  first!.focus();
  await key(first!, "ArrowRight");
  expect(document.activeElement).toBe(second);
  expect(tabs(root).map(tab => tab.tabIndex)).toEqual([-1, 0, -1]);
  expect(panel.getAttribute("aria-labelledby")).toBe(second!.id);
  expect(mounted.at(-1)!.env.action.id).toBe(12);
  await key(second!, "End");
  expect(document.activeElement).toBe(third);
  await key(third!, "ArrowRight");
  expect(document.activeElement).toBe(first);
  await key(first!, "ArrowLeft");
  expect(document.activeElement).toBe(third);
  await key(third!, "Home");
  expect(document.activeElement).toBe(first);
  expect(tabs(root).map(tab => tab.getAttribute("aria-selected"))).toEqual(["true", "false", "false"]);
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

/** The editor with a draft, whose save answers with an unknown outcome; the user chose Save. */
async function ambiguousEditor(): Promise<{ root: HTMLElement; app: PortalApp; input: HTMLInputElement; asked: () => number }> {
  let asked = 0;
  const root = host();
  const app = new PortalApp(root, bootstrap({ portal_actions: withEditor }), { rpc: fakeRpc([]), choose: async () => { asked++; return "Save"; } });
  await app.start();
  const input = root.querySelector<HTMLInputElement>("input[name=note]")!;
  input.value = "draft text";
  saveFailure = new ClientError("ambiguous", "The server returned an error after the request was sent.");
  return { root, app, input, asked: () => asked };
}
function expectUncertainSaveFeedback(root: HTMLElement, input: HTMLInputElement): void {
  expect(root.querySelector<HTMLInputElement>("input[name=note]")).toBe(input);
  expect(input.value).toBe("draft text");
  expect(root.querySelector(".client-notice")?.textContent).toContain("may or may not have been saved");
  expect(root.querySelector<HTMLElement>(".client-network-status")?.dataset["state"]).not.toBe("online");
  expect(mounted.map(entry => entry.tag)).toEqual([EDITOR]);
  expect(disposed).toEqual([]);
}

test("an ambiguous save through a tab switch keeps the draft, warns persistently and is attempted once", async () => {
  const { root, app, input, asked } = await ambiguousEditor();
  tabs(root)[1]!.click();
  await flush();
  expectUncertainSaveFeedback(root, input);
  expect(tabs(root).map(tab => tab.getAttribute("aria-selected"))).toEqual(["true", "false", "false"]);
  // No retry: another switch neither asks nor saves again.
  tabs(root)[2]!.click();
  await flush();
  expect(saveAttempts).toBe(1);
  expect(asked()).toBe(1);
  expectUncertainSaveFeedback(root, input);
  app.dispose();
});

test("an ambiguous save through sign-out keeps the draft, warns persistently and signs nobody out", async () => {
  const { root, app, input, asked } = await ambiguousEditor();
  const submit = vi.spyOn(HTMLFormElement.prototype, "submit").mockImplementation(() => {});
  const form = root.querySelector<HTMLFormElement>(".portal-user-menu form")!;
  form.dispatchEvent(new Event("submit", { cancelable: true }));
  await flush();
  expectUncertainSaveFeedback(root, input);
  form.dispatchEvent(new Event("submit", { cancelable: true }));
  await flush();
  expect(submit).not.toHaveBeenCalled();
  expect(saveAttempts).toBe(1);
  expect(asked()).toBe(1);
  app.dispose();
});

test("a declined keyboard switch leaves focus and selection on the open tab, and the draft in place", async () => {
  const root = host();
  const app = new PortalApp(root, bootstrap({ portal_actions: withEditor }), { rpc: fakeRpc([]), choose: async () => "Cancel" });
  await app.start();
  const input = root.querySelector<HTMLInputElement>("input[name=note]")!;
  input.value = "draft text";
  const [first, second] = tabs(root);
  first!.focus();
  first!.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true, cancelable: true }));
  await flush();
  expect(document.activeElement).toBe(first);
  expect(tabs(root).map(tab => tab.getAttribute("aria-selected"))).toEqual(["true", "false", "false"]);
  expect(tabs(root).map(tab => tab.tabIndex)).toEqual([0, -1, -1]);
  expect(second!.getAttribute("aria-selected")).toBe("false");
  expect(input.value).toBe("draft text");
  expect(mounted.map(entry => entry.tag)).toEqual([EDITOR]);
  app.dispose();
});
