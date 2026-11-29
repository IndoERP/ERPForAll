/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
/**
 * The portal shell: what a portal user (outside `base.group_user`) sees of the web client.
 *
 * The server sends a portal bootstrap (`identity.internal: false` and `portal_actions`) only to a portal user who may
 * read at least one portal-capable client action. The shell is a minimal header (product name, one tab per portal
 * action, the user menu with Sign out) over the open action's screen: no menus, no apps, no company switcher. It opens
 * only the listed actions, each through the ordinary `erp_load_web_client_action` call, which the server authorizes
 * again; a screen asking to open anything else is refused.
 */
import { actionResult } from "./actions.js";
import { decodeEditorLocale, type EditorLocale } from "./datetime-values.js";
import { choose, el, errorMessage } from "./dom.js";
import { MessageServices } from "./messages.js";
import { array, integer, object, text } from "./metadata.js";
import { productName } from "./product-name.js";
import { clientActions, type ClientActionHandle } from "./registry.js";
import { clearProtectedTabState } from "./session-boundary.js";
import { setClientLanguage, t } from "./translate.js";
import { ClientError, RpcClient } from "./transport.js";

/** One client action the portal user may open, as the bootstrap lists it. */
export interface PortalAction { readonly id: number; readonly name: string; readonly tag: string }

const ACTION_ADDRESS = /^\/erp\/action-(\d+)$/;

/** Whether `value` is a portal user's bootstrap (it lists portal actions); the internal shell takes every other one. */
export function isPortalBootstrap(value: unknown): boolean {
  return value !== null && typeof value === "object" && !Array.isArray(value) && "portal_actions" in value;
}

/** The validated portal actions of a portal bootstrap: a non-empty list of distinct, well-formed actions. */
export function readPortalActions(bootstrap: Record<string, unknown>): PortalAction[] {
  const actions = array(bootstrap["portal_actions"], "portal actions").map(raw => {
    const action = object(raw, "portal action");
    return { id: integer(action["id"], "portal action id"), name: text(action["name"], "portal action name"), tag: text(action["tag"], "portal action tag") };
  });
  if (!actions.length || new Set(actions.map(action => action.id)).size !== actions.length) {
    throw new ClientError("server", "Invalid portal actions.");
  }
  return actions;
}

export interface PortalOptions {
  /** The RPC client; the page's own by default. */
  rpc?: RpcClient;
  /** Reload after the session expired; the login page, back to this address, by default. */
  expire?: () => void;
  /** Ask the user a question with `choices`; the page's dialog by default (tests answer it themselves). */
  choose?: (title: string, message: string, choices: readonly string[]) => Promise<string | null>;
}

/** The query members a portal address carries over (the company choice and the debug switch), as `?…` or "". */
export function portalQuery(search: string): string {
  const source = new URLSearchParams(search), kept = new URLSearchParams();
  for (const key of PORTAL_QUERY_KEYS) {
    const value = source.get(key);
    if (value !== null) kept.set(key, value);
  }
  const query = kept.toString();
  return query ? `?${query}` : "";
}

const PORTAL_QUERY_KEYS = ["cids", "debug"] as const;

/** The sign-in address after the session expired at `location`: back to the same screen, company choice and debug switch. */
export function portalLoginAddress(location: Pick<Location, "pathname" | "search">): string {
  return `/erp/login?redirect=${encodeURIComponent(location.pathname + portalQuery(location.search))}`;
}
const PANEL_ID = "portal-panel";

export class PortalApp {
  readonly actions: readonly PortalAction[];
  private readonly rpc: RpcClient;
  private readonly context: Record<string, unknown>;
  private readonly editorLocale: EditorLocale;
  private readonly userId: number;
  private readonly companyId: number;
  private readonly csrf: string;
  private readonly messages: MessageServices;
  private readonly ask: (title: string, message: string, choices: readonly string[]) => Promise<string | null>;
  private readonly tabs = new Map<number, HTMLButtonElement>();
  private readonly content: HTMLElement;
  private current: { id: number; handle: ClientActionHandle } | undefined;
  private generation = 0;
  private switching = false;
  /** A save of the open screen had an unknown outcome: it is never retried, and the screen is not left. */
  private uncertainSave = false;

  constructor(host: HTMLElement, bootstrapValue: unknown, options: PortalOptions = {}) {
    const bootstrap = object(bootstrapValue, "bootstrap");
    if (bootstrap["wire_major"] !== 1) throw new ClientError("unsupported", "Unsupported application version. Reload the page.");
    const identity = object(bootstrap["identity"], "identity"), locale = object(bootstrap["locale"], "locale");
    if (identity["internal"] !== false) throw new ClientError("server", "A portal bootstrap must name a portal user.");
    this.actions = readPortalActions(bootstrap);
    this.userId = integer(identity["uid"], "user id");
    this.companyId = integer(bootstrap["current_company_id"], "current company id");
    const active = array(bootstrap["active_company_ids"], "active companies").map(id => integer(id, "company id"));
    if (!active.includes(this.companyId)) throw new ClientError("server", "Invalid company context.");
    this.editorLocale = decodeEditorLocale(locale);
    setClientLanguage(this.editorLocale.lang, locale["direction"]);
    this.context = { allowed_company_ids: active, lang: locale["lang"], tz: text(locale["tz"], "timezone") };
    this.csrf = text(object(bootstrap["csrf"], "csrf")["logout"], "session token");
    // The way back after a sign-in keeps the screen, the company choice and the debug switch.
    const expire = options.expire ?? (() => window.location.assign(portalLoginAddress(window.location)));
    this.rpc = options.rpc ?? new RpcClient(window.fetch.bind(window), expire);

    const header = el("header", undefined, "portal-header");
    const brand = el("strong", productName(host.ownerDocument), "portal-brand");
    const nav = el("nav", undefined, "portal-tabs");
    nav.setAttribute("aria-label", t("Portal"));
    nav.setAttribute("role", "tablist");
    this.actions.forEach((action, index) => {
      const tab = el("button", action.name, "portal-tab");
      tab.type = "button";
      tab.id = `portal-tab-${action.id}`;
      tab.tabIndex = index === 0 ? 0 : -1;
      tab.setAttribute("role", "tab");
      tab.setAttribute("aria-selected", "false");
      tab.setAttribute("aria-controls", PANEL_ID);
      tab.dataset["portalAction"] = String(action.id);
      tab.addEventListener("click", () => { void this.open(action.id).catch(error => this.report(error)); });
      tab.addEventListener("keydown", event => this.onTabKey(event, index));
      this.tabs.set(action.id, tab);
      nav.append(tab);
    });
    header.append(brand, nav, this.userMenu(text(identity["name"], "user name")));
    this.content = el("main", undefined, "portal-content");
    this.content.id = PANEL_ID;
    this.content.setAttribute("role", "tabpanel");
    this.content.tabIndex = 0;
    const notices = el("div", undefined, "client-notice");
    host.replaceChildren(header, this.content, notices);
    this.messages = new MessageServices(notices, error => this.report(error));
    this.ask = options.choose ?? ((title, message, choices) => choose(title, message, choices, undefined, this.messages.dialogs));
  }

  /** Open the action the address names when it is listed, the first one otherwise. */
  async start(): Promise<void> {
    const named = ACTION_ADDRESS.exec(window.location.pathname)?.[1];
    const listed = this.actions.find(action => String(action.id) === named);
    await this.open((listed ?? this.actions[0]!).id);
  }

  /**
   * Open listed action `id` in place of the current one; any other id is refused. The open action is a no-op, and
   * leaving one goes through its unsaved-change checks first (Save, Discard or Cancel; a busy screen stays).
   */
  async open(id: number): Promise<void> {
    if (!this.tabs.has(id)) throw new ClientError("permission", t("This screen is not available in the portal."));
    if (this.current?.id === id || this.switching) return;
    if (!await this.leave()) { this.selectTab(this.current?.id, false); return; }
    const generation = ++this.generation;
    this.closeCurrent();
    this.selectTab(id, false);
    const stage = el("div", undefined, "portal-screen");
    const panel = el("div", undefined, "portal-panel"), controls = el("div", undefined, "portal-controls");
    stage.append(panel, controls);
    this.content.replaceChildren(stage);
    try {
      const result = actionResult(await this.rpc.call("ir.actions.client", "erp_load_web_client_action", { ids: [id], wire_major: 1, context: this.context }));
      if (generation !== this.generation) return;
      if (result.kind !== "client" || result.id !== id) throw new ClientError("server", "Mismatched client action.");
      if (!clientActions.has(result.tag)) throw new ClientError("unsupported", t("This screen is not available on this page. Reload the page."));
      const handle = await clientActions.get(result.tag).create({
        host: stage, panel, controls, rpc: this.rpc, companies: [], messages: this.messages, editorLocale: this.editorLocale,
        // A job of this screen that fails late is reported as a notice, and only while the screen is still open: it
        // never replaces the screen, nor a screen opened since.
        run: job => { void job().catch(error => { if (generation === this.generation) this.report(error); }); },
        notice: message => { if (generation === this.generation) this.messages.notifications.add(message); },
        userId: this.userId, currentCompanyId: this.companyId, csrfToken: this.csrf,
        action: { id: result.id, name: result.name, tag: result.tag, params: result.params },
        restored: null,
        open: async () => { throw new ClientError("permission", t("This screen cannot open other screens in the portal.")); },
      });
      if (generation !== this.generation) { handle.dispose(); return; }
      this.current = { id, handle };
      const address = `/erp/action-${id}${portalQuery(window.location.search)}`;
      if (window.location.pathname + window.location.search !== address) history.replaceState(history.state, "", address);
    } catch (error) {
      if (generation === this.generation) this.showError(error);
    }
  }

  dispose(): void {
    this.generation++;
    this.closeCurrent();
  }

  /** [`canLeave`], once at a time, with any failure reported instead of left unhandled: the screen then stays. */
  private async leave(): Promise<boolean> {
    if (this.switching) return false;
    this.switching = true;
    try {
      return await this.canLeave();
    } catch (error) {
      this.report(error);
      return false;
    } finally { this.switching = false; }
  }

  /**
   * Whether the open screen may be left: not while it is busy; with unsaved changes, after Save or Discard. A save
   * whose outcome is unknown keeps the draft, says how to check it in a message that stays, and is never retried:
   * the screen is not left until the page is reloaded.
   */
  private async canLeave(): Promise<boolean> {
    if (this.uncertainSave) { this.warnUncertainSave(); return false; }
    const edits = this.current?.handle.edits;
    if (!edits) return true;
    if (edits.busy()) {
      this.messages.notifications.add(t("Wait for the current operation to finish."), { level: "warning" });
      return false;
    }
    if (!edits.dirty()) return true;
    const save = t("Save"), discard = t("Discard");
    const choice = await this.ask(t("Unsaved changes"), t("Save your changes before leaving this page?"), [save, discard, t("Cancel")]);
    if (choice === discard) { edits.discard(); return true; }
    if (choice !== save) return false;
    try {
      await edits.save();
      return true;
    } catch (error) {
      if (error instanceof ClientError && error.kind === "ambiguous") {
        this.uncertainSave = true;
        this.messages.network.set("offline");
        this.warnUncertainSave();
        return false;
      }
      return this.messages.saveFailure(error, { discard: () => edits.discard() });
    }
  }

  private warnUncertainSave(): void {
    this.messages.notifications.add(
      t("Your changes may or may not have been saved. They are kept on this screen. Open this page again in another tab to check what was saved before you save again."),
      { level: "danger", sticky: true, title: t("Save outcome unknown") },
    );
  }

  /** Mark the tab of `id` selected (roving tab stop) and name it as the panel's label. */
  private selectTab(id: number | undefined, focus: boolean): void {
    for (const [tabId, tab] of this.tabs) {
      const selected = tabId === id;
      tab.setAttribute("aria-selected", String(selected));
      tab.tabIndex = selected ? 0 : -1;
    }
    if (id === undefined) return;
    this.content.setAttribute("aria-labelledby", `portal-tab-${id}`);
    if (focus) this.tabs.get(id)!.focus();
  }

  /** Left/Right move to the previous/next tab (wrapping), Home/End to the first/last, and open it. */
  private onTabKey(event: KeyboardEvent, index: number): void {
    const count = this.actions.length;
    const target = event.key === "ArrowRight" ? (index + 1) % count : event.key === "ArrowLeft" ? (index + count - 1) % count
      : event.key === "Home" ? 0 : event.key === "End" ? count - 1 : undefined;
    if (target === undefined) return;
    event.preventDefault();
    const id = this.actions[target]!.id;
    // Focus moves with a switch that happened; a declined one leaves it on the open screen's tab.
    void this.open(id).then(() => this.selectTab(this.current?.id ?? id, true), error => this.report(error));
  }

  private closeCurrent(): void {
    const current = this.current;
    this.current = undefined;
    current?.handle.dispose();
  }

  /** A failure outside opening a screen: a notice, the screen stays. */
  private report(error: unknown): void {
    this.messages.notifications.add(errorMessage(error), { level: "danger" });
  }

  /** A screen that could not open: the error in its place. */
  private showError(error: unknown): void {
    const alert = el("p", errorMessage(error), "portal-error");
    alert.setAttribute("role", "alert");
    this.content.replaceChildren(alert);
  }

  private userMenu(name: string): HTMLElement {
    const menu = el("details", undefined, "portal-user-menu");
    const summary = el("summary", name);
    const form = el("form");
    form.method = "post";
    form.action = "/erp/session/logout";
    const token = el("input");
    token.type = "hidden";
    token.name = "csrf_token";
    token.value = this.csrf;
    const signOut = el("button", t("Sign out"));
    signOut.type = "submit";
    // Signing out leaves the open screen: the same unsaved-change checks as a tab change.
    form.addEventListener("submit", event => {
      event.preventDefault();
      void this.leave().then(leave => {
        if (!leave) return;
        clearProtectedTabState();
        form.submit();
      });
    });
    form.append(token, signOut);
    menu.append(summary, form);
    return menu;
  }
}
