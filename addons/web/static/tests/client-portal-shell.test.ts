/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { isPortalBootstrap, PortalApp, portalLoginAddress, portalQuery, readPortalActions, type PortalOptions } from "../src/client/portal-shell.js";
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
/** When set, the editor's save waits for it. */
let editorSaveGate: Promise<void> | undefined;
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
          if (editorSaveGate) await editorSaveGate;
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
/** The page fetch of the shell (error reports): answers 204 and records the paths. */
const reported: string[] = [];
const fetcher = vi.fn(async (input: RequestInfo | URL) => { reported.push(String(input)); return new Response(null, { status: 204 }); });
/** A portal shell on the test fetch. */
const created: PortalApp[] = [];
function portal(root: HTMLElement, value: unknown, options: PortalOptions = {}): PortalApp {
  const app = new PortalApp(root, value, { fetcher, ...options });
  created.push(app);
  return app;
}
/** Every dialog's text: the shell's dialogs stack in the document. */
const dialogText = (): string => [...document.querySelectorAll("dialog")].map(dialog => dialog.textContent ?? "").join("\n");
function host(): HTMLElement {
  const node = document.createElement("div");
  document.body.append(node);
  return node;
}
const tabs = (root: HTMLElement): HTMLButtonElement[] => [...root.querySelectorAll<HTMLButtonElement>(".portal-tab")];
const flush = async (): Promise<void> => { for (let i = 0; i < 10; i++) await Promise.resolve(); };

// jsdom has no modal dialogs: the shell's dialogs (error, save failure) open as in the other client tests.
const showModal = Object.getOwnPropertyDescriptor(HTMLDialogElement.prototype, "showModal");
const closeDialog = Object.getOwnPropertyDescriptor(HTMLDialogElement.prototype, "close");
beforeEach(() => {
  Object.defineProperty(HTMLDialogElement.prototype, "showModal", { configurable: true, value(this: HTMLDialogElement) { this.open = true; } });
  Object.defineProperty(HTMLDialogElement.prototype, "close", { configurable: true, value(this: HTMLDialogElement) { this.open = false; } });
});

afterEach(() => {
  // A failed test leaves its shell behind; its page listeners must not reach the next test.
  // Disposing a second time is allowed and must not throw. (Before the dialog polyfill goes: dispose closes dialogs.)
  for (const app of created.splice(0)) app.dispose();
  if (showModal) Object.defineProperty(HTMLDialogElement.prototype, "showModal", showModal);
  else Reflect.deleteProperty(HTMLDialogElement.prototype, "showModal");
  if (closeDialog) Object.defineProperty(HTMLDialogElement.prototype, "close", closeDialog);
  else Reflect.deleteProperty(HTMLDialogElement.prototype, "close");
  mounted.length = 0;
  disposed.length = 0;
  saved.length = 0;
  editorBusy = false;
  saveFailure = undefined;
  editorSaveGate = undefined;
  saveAttempts = 0;
  reported.length = 0;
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
  const app = portal(root, bootstrap(), { rpc: fakeRpc(calls) });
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
  const app = portal(root, bootstrap(), { rpc: fakeRpc(calls) });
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
  const app = portal(root, bootstrap(), { rpc: fakeRpc(calls) });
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
  const app = portal(root, bootstrap({ portal_actions: withEditor }), {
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
  const app = portal(root, bootstrap({ portal_actions: withEditor }), { rpc: fakeRpc([]), choose: async () => "Discard" });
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
  const app = portal(root, bootstrap(), { rpc: fakeRpc([]) });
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
  // The internal shell's error boundary: the error dialog over the screen, and a report to the server.
  // An unexpected error is shown without its internals, as in the internal shell.
  await vi.waitFor(() => expect(document.querySelector("dialog.client-error-dialog")?.textContent).toContain("Unable to complete the operation"));
  expect(reported).toEqual(["/erp/client-error"]);
  app.dispose();
});

test("the company choice and the debug switch follow tab changes, reloads and the sign-in after expiry", async () => {
  history.replaceState(null, "", "/erp/action-11?cids=3%2C1&debug=1");
  const app = portal(host(), bootstrap(), { rpc: fakeRpc([]) });
  await app.start();
  await app.open(12);
  expect(window.location.pathname + window.location.search).toBe("/erp/action-12?cids=3%2C1&debug=1");
  app.dispose();

  // A reload of the second tab opens it again, with the same companies.
  document.body.replaceChildren();
  mounted.length = 0;
  const reloaded = portal(host(), bootstrap(), { rpc: fakeRpc([]) });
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
  const app = portal(host(), bootstrap(), { rpc: fakeRpc([]) });
  await app.start();
  expect(mounted.map(entry => entry.tag)).toEqual([TASKS]);
  app.dispose();
});

test("the tabs are one tab stop, moved with the arrow keys, Home and End", async () => {
  const three = [...actions, { id: 13, name: "My orders", tag: TASKS }];
  const root = host();
  const app = portal(root, bootstrap({ portal_actions: three }), { rpc: fakeRpc([], three) });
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
  const app = portal(root, bootstrap(), { rpc });
  await app.start();
  const alert = root.querySelector(".portal-content [role=alert]");
  expect(alert?.textContent).toContain("You may not read this client action.");
  expect(mounted).toEqual([]);
  app.dispose();
});

test("the portal shell's own texts follow the user's language", async () => {
  registerTranslations("id", { "Sign out": "Keluar", "Portal": "Portal" });
  const root = host();
  const app = portal(root, bootstrap({ locale: { ...bootstrap()["locale"] as object, lang: "id_ID" } }), { rpc: fakeRpc([]) });
  await app.start();
  expect(root.querySelector(".portal-user-menu button")?.textContent).toBe("Keluar");
  app.dispose();
});

/** The editor with a draft, whose save answers with an unknown outcome; the user chose Save. */
async function ambiguousEditor(): Promise<{ root: HTMLElement; app: PortalApp; input: HTMLInputElement; asked: () => number }> {
  let asked = 0;
  const root = host();
  const app = portal(root, bootstrap({ portal_actions: withEditor }), { rpc: fakeRpc([]), choose: async () => { asked++; return "Save"; } });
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
  expect(root.querySelector<HTMLElement>(".client-network-status")?.dataset["state"]).toBe("offline");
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
  const app = portal(root, bootstrap({ portal_actions: withEditor }), { rpc: fakeRpc([]), choose: async () => "Cancel" });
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

const clickDialog = (label: string): void => [...document.querySelectorAll<HTMLButtonElement>("dialog button")].find(button => button.textContent === label)!.click();

test("an ambiguous save from the screen's own Save latches like a tab switch: no prompt, no retry", async () => {
  let asked = 0;
  const root = host();
  const app = portal(root, bootstrap({ portal_actions: withEditor }), { rpc: fakeRpc([]), choose: async () => { asked++; return "Save"; } });
  await app.start();
  const input = root.querySelector<HTMLInputElement>("input[name=note]")!;
  input.value = "draft text";
  mounted[0]!.env.run(async () => { throw new ClientError("ambiguous", "The server returned an error after the request was sent."); });
  await flush();
  expectUncertainSaveFeedback(root, input);
  expect(document.querySelector("dialog.client-error-dialog")).toBeNull();
  tabs(root)[1]!.click();
  await flush();
  expect(asked).toBe(0);
  expect(saveAttempts).toBe(0);
  expectUncertainSaveFeedback(root, input);
  app.dispose();
});

const unloadAsks = (): boolean => { const event = new Event("beforeunload", { cancelable: true }); window.dispatchEvent(event); return event.defaultPrevented; };
const typeInto = (input: HTMLInputElement, value: string): void => { input.value = value; input.dispatchEvent(new Event("input", { bubbles: true })); };

test("the unknown-outcome latch clears once the screen dropped the draft", async () => {
  const { root, input } = await ambiguousEditor();
  tabs(root)[1]!.click();
  await flush();
  expect(saveAttempts).toBe(1);
  expect(unloadAsks()).toBe(true);
  // The user checked in another tab and used the screen's own Discard: the draft is gone.
  typeInto(input, "");
  expect(root.querySelector(".client-notice")?.textContent).not.toContain("may or may not have been saved");
  expect(unloadAsks()).toBe(false);
  tabs(root)[1]!.click();
  await flush();
  expect(mounted.map(entry => entry.tag)).toEqual([EDITOR, TASKS]);
  expect(saveAttempts).toBe(1);
});

test("a new draft after a cleared unknown outcome gets the usual checks again", async () => {
  const { root, input, asked } = await ambiguousEditor();
  tabs(root)[1]!.click();
  await flush();
  typeInto(input, "");
  typeInto(input, "second draft");
  saveFailure = undefined;
  tabs(root)[1]!.click();
  await flush();
  expect(asked()).toBe(2);
  expect(saved).toEqual(["second draft"]);
  expect(mounted.map(entry => entry.tag)).toEqual([EDITOR, TASKS]);
});

test("after a discard no unload prompt and no lost-draft alert remain", async () => {
  const { root, app, input } = await ambiguousEditor();
  tabs(root)[1]!.click();
  await flush();
  typeInto(input, "");
  expect(unloadAsks()).toBe(false);
  app.expire();
  expect(root.querySelector("h1")?.textContent).toBe("Session expired");
  expect(root.querySelector("[role=alert]")).toBeNull();
});

test("an ambiguous job on a clean screen is an ordinary failure, not an unknown save", async () => {
  const root = host();
  const app = portal(root, bootstrap({ portal_actions: withEditor }), { rpc: fakeRpc([]) });
  await app.start();
  mounted[0]!.env.run(async () => { throw new ClientError("ambiguous", "The refresh answer was lost."); });
  await vi.waitFor(() => expect(document.querySelector("dialog.client-error-dialog")?.textContent).toContain("The refresh answer was lost."));
  expect(root.querySelector(".client-notice")?.textContent).not.toContain("may or may not have been saved");
  // A further leave is not blocked by a latch.
  tabs(root)[1]!.click();
  await flush();
  expect(mounted.map(entry => entry.tag)).toEqual([EDITOR, TASKS]);
});

test("a shell disposed while a leave check waits opens nothing", async () => {
  const calls: unknown[][] = [];
  let release!: () => void;
  const root = host();
  const app = portal(root, bootstrap({ portal_actions: withEditor }), { rpc: fakeRpc(calls), choose: async () => "Save" });
  await app.start();
  typeInto(root.querySelector<HTMLInputElement>("input[name=note]")!, "draft");
  saveFailure = undefined;
  const pending = new Promise<void>(resolve => { release = resolve; });
  editorSaveGate = pending;
  const opening = app.open(11);
  await flush();
  app.dispose();
  release();
  await opening;
  expect(calls).toHaveLength(1);
  expect(mounted.map(entry => entry.tag)).toEqual([EDITOR]);
});

test("a declined click returns focus to the open tab", async () => {
  const root = host();
  const app = portal(root, bootstrap({ portal_actions: withEditor }), { rpc: fakeRpc([]), choose: async () => "Cancel" });
  await app.start();
  typeInto(root.querySelector<HTMLInputElement>("input[name=note]")!, "draft");
  const [first, second] = tabs(root);
  second!.focus();
  second!.click();
  await flush();
  expect(document.activeElement).toBe(first);
  expect(tabs(root).map(tab => tab.getAttribute("aria-selected"))).toEqual(["true", "false", "false"]);
  app.dispose();
});

test("a second click on a tab that is still loading starts no second load", async () => {
  const calls: unknown[][] = [];
  let answer!: () => void;
  const slow = fakeRpc(calls);
  const call = slow.call.bind(slow);
  const root = host();
  const app = portal(root, bootstrap(), { rpc: { call: async (...args: Parameters<RpcClient["call"]>) => {
    if ((args[2]["ids"] as number[])[0] === 12) await new Promise<void>(resolve => { answer = resolve; });
    return call(...args);
  } } as unknown as RpcClient });
  await app.start();
  tabs(root)[1]!.click();
  await flush();
  tabs(root)[1]!.click();
  await flush();
  answer();
  await flush();
  expect(calls.map(entry => (entry[2] as { ids: number[] }).ids[0])).toEqual([11, 12]);
  expect(mounted.map(entry => entry.tag)).toEqual([TASKS, INVOICES]);
  app.dispose();
});

test("with the page's own transport: a 401 shows the sign-in page, a lost connection the offline status", async () => {
  const envelope = (id: number, name: string, tag: string): Response => new Response(
    JSON.stringify({ wire_major: 1, result: { kind: "client", id, name, tag, params: {} } }),
    { status: 200, headers: { "Content-Type": "application/json" } });
  let mode: "online" | "down" | "expired" = "online";
  const page = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const path = String(input);
    if (path === "/erp/client-error") { reported.push(path); return new Response(null, { status: 204 }); }
    if (mode === "down") throw new TypeError("Failed to fetch");
    if (mode === "expired") return new Response("", { status: 401 });
    const id = (JSON.parse(String(init?.body)) as { ids: number[] }).ids[0]!;
    const action = actions.find(entry => entry.id === id)!;
    return envelope(id, action.name, action.tag);
  });
  const root = host();
  const app = new PortalApp(root, bootstrap(), { fetcher: page });
  created.push(app);
  await app.start();
  const status = (): string | undefined => root.querySelector<HTMLElement>(".client-network-status")?.dataset["state"];
  expect(status()).toBe("online");
  mode = "down";
  await app.open(12);
  expect(status()).toBe("offline");
  expect(root.querySelector(".portal-content [role=alert]")?.textContent).toContain("Unable to connect");
  mode = "online";
  await app.open(11);
  expect(status()).not.toBe("offline");
  expect(mounted.at(-1)!.tag).toBe(TASKS);
  mode = "expired";
  await app.open(12);
  expect(root.querySelector("h1")?.textContent).toBe("Session expired");
  expect(document.querySelector("dialog.client-error-dialog")).toBeNull();
  expect(reported).toEqual([]);
});

test("an unhandled rejection reaches the error boundary once, without a loop", async () => {
  const root = host();
  const app = portal(root, bootstrap(), { rpc: fakeRpc([]) });
  await app.start();
  const event = new Event("unhandledrejection") as PromiseRejectionEvent;
  Object.defineProperty(event, "reason", { value: new Error("rejected boom") });
  window.dispatchEvent(event);
  await vi.waitFor(() => expect(document.querySelector("dialog.client-error-dialog")?.textContent).toContain("Unable to complete the operation"));
  await flush();
  expect(reported).toEqual(["/erp/client-error"]);
  expect(document.querySelectorAll("dialog.client-error-dialog")).toHaveLength(1);
  app.dispose();
});

test("a failed save that is not ambiguous gets the save-failure dialog; Remain keeps the screen and the draft", async () => {
  for (const failure of [new ClientError("network", "The connection was lost."), new ClientError("validation", "The note is too long.")]) {
    const root = host();
    const app = portal(root, bootstrap({ portal_actions: withEditor }), { rpc: fakeRpc([]), choose: async () => "Save" });
    await app.start();
    const input = root.querySelector<HTMLInputElement>("input[name=note]")!;
    input.value = "draft text";
    saveFailure = failure;
    saveAttempts = 0;
    const opening = app.open(11);
    await vi.waitFor(() => expect(dialogText()).toContain("Changes could not be saved"));
    expect(dialogText()).toContain(failure.message);
    clickDialog("Remain");
    await opening;
    expect(saveAttempts).toBe(1);
    expect(input.value).toBe("draft text");
    expect(mounted.map(entry => entry.tag)).toEqual([EDITOR]);
    app.dispose();
    mounted.length = 0;
    document.body.replaceChildren();
  }
});

test("a session that ends during a screen job shows the sign-in page, not an error", async () => {
  const root = host();
  const app = portal(root, bootstrap({ portal_actions: withEditor }), { rpc: fakeRpc([]), choose: async () => "Save" });
  await app.start();
  root.querySelector<HTMLInputElement>("input[name=note]")!.value = "draft text";
  const ended = vi.fn();
  window.addEventListener("erp:session-ended", ended, { once: true });
  // The transport ends the session (401) first, then the screen's save rejects with the session error.
  mounted[0]!.env.run(async () => { app.expire(); throw new ClientError("session", "Your session has expired."); });
  await flush();
  expect(ended).toHaveBeenCalledTimes(1);
  expect(root.querySelector("h1")?.textContent).toBe("Session expired");
  expect(root.querySelector("[role=alert]")?.textContent).toContain("Unsaved changes on this page were lost.");
  expect(document.querySelector("dialog.client-error-dialog")).toBeNull();
});

test("session expiry clears protected tab state and links back to the screen with its companies", async () => {
  history.replaceState(null, "", "/erp/action-12?cids=3&menu=4");
  window.sessionStorage.setItem("erp.session.portal", "secret");
  window.sessionStorage.setItem("other", "kept");
  const root = host();
  const app = portal(root, bootstrap(), { rpc: fakeRpc([]) });
  await app.start();
  app.expire();
  expect(window.sessionStorage.getItem("erp.session.portal")).toBeNull();
  expect(window.sessionStorage.getItem("other")).toBe("kept");
  expect(root.querySelector("h1")?.textContent).toBe("Session expired");
  expect(root.querySelector("[role=alert]")).toBeNull();
  expect(root.querySelector<HTMLAnchorElement>("a")?.getAttribute("href")).toBe(portalLoginAddress({ pathname: "/erp/action-12", search: "?cids=3" }));
  expect(disposed).toEqual([INVOICES]);
  window.sessionStorage.clear();
});

test("dispose releases the screen, the page listeners and the message services", async () => {
  const root = host();
  const app = portal(root, bootstrap({ portal_actions: withEditor }), { rpc: fakeRpc([]) });
  await app.start();
  root.querySelector<HTMLInputElement>("input[name=note]")!.value = "draft text";
  const before = new Event("beforeunload", { cancelable: true });
  window.dispatchEvent(before);
  expect(before.defaultPrevented).toBe(true);
  const env = mounted[0]!.env;
  app.dispose();
  expect(disposed).toEqual([EDITOR]);
  const after = new Event("beforeunload", { cancelable: true });
  window.dispatchEvent(after);
  expect(after.defaultPrevented).toBe(false);
  expect(() => env.messages.notifications.add("late")).toThrow();
  env.run(async () => { throw new Error("after dispose"); });
  await flush();
  expect(reported).toEqual([]);
});

test("leaving the page asks only while the screen holds work", async () => {
  const root = host();
  const app = portal(root, bootstrap({ portal_actions: withEditor }), { rpc: fakeRpc([]) });
  await app.start();
  const unload = (): boolean => { const event = new Event("beforeunload", { cancelable: true }); window.dispatchEvent(event); return event.defaultPrevented; };
  expect(unload()).toBe(false);
  editorBusy = true;
  expect(unload()).toBe(true);
  editorBusy = false;
  root.querySelector<HTMLInputElement>("input[name=note]")!.value = "x";
  expect(unload()).toBe(true);
  app.dispose();
});

test("script errors and unhandled rejections reach the error boundary", async () => {
  const root = host();
  const app = portal(root, bootstrap(), { rpc: fakeRpc([]) });
  await app.start();
  window.dispatchEvent(new ErrorEvent("error", { error: new Error("script boom") }));
  await vi.waitFor(() => expect(document.querySelector("dialog.client-error-dialog")?.textContent).toContain("Unable to complete the operation"));
  expect(reported).toEqual(["/erp/client-error"]);
  app.dispose();
});

test("a lost connection while opening a screen shows the error in place and the status offline", async () => {
  const root = host();
  const rpc = { call: vi.fn(async () => { throw new ClientError("network", "The server could not be reached."); }) } as unknown as RpcClient;
  const app = portal(root, bootstrap(), { rpc });
  await app.start();
  expect(root.querySelector(".portal-content [role=alert]")?.textContent).toContain("The server could not be reached.");
  expect(root.querySelector<HTMLElement>(".client-network-status")?.dataset["state"]).toBe("offline");
  expect(reported).toEqual([]);
  app.dispose();
});
