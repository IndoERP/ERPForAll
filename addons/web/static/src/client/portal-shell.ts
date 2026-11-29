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
import { el, errorMessage } from "./dom.js";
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
  /** Reload after the session expired; the login page by default. */
  expire?: () => void;
}

export class PortalApp {
  readonly actions: readonly PortalAction[];
  private readonly rpc: RpcClient;
  private readonly context: Record<string, unknown>;
  private readonly editorLocale: EditorLocale;
  private readonly userId: number;
  private readonly companyId: number;
  private readonly csrf: string;
  private readonly messages: MessageServices;
  private readonly tabs = new Map<number, HTMLButtonElement>();
  private readonly content: HTMLElement;
  private current: { id: number; handle: ClientActionHandle } | undefined;
  private generation = 0;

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
    const expire = options.expire ?? (() => window.location.assign(`/erp/login?redirect=${encodeURIComponent(window.location.pathname)}`));
    this.rpc = options.rpc ?? new RpcClient(window.fetch.bind(window), expire);

    const header = el("header", undefined, "portal-header");
    const brand = el("strong", productName(host.ownerDocument), "portal-brand");
    const nav = el("nav", undefined, "portal-tabs");
    nav.setAttribute("aria-label", t("Portal"));
    nav.setAttribute("role", "tablist");
    for (const action of this.actions) {
      const tab = el("button", action.name, "portal-tab");
      tab.type = "button";
      tab.setAttribute("role", "tab");
      tab.setAttribute("aria-selected", "false");
      tab.dataset["portalAction"] = String(action.id);
      tab.addEventListener("click", () => { void this.open(action.id); });
      this.tabs.set(action.id, tab);
      nav.append(tab);
    }
    header.append(brand, nav, this.userMenu(text(identity["name"], "user name")));
    this.content = el("main", undefined, "portal-content");
    this.content.setAttribute("role", "tabpanel");
    const notices = el("div", undefined, "client-notice");
    host.replaceChildren(header, this.content, notices);
    this.messages = new MessageServices(notices, error => this.showError(error));
  }

  /** Open the action the address names when it is listed, the first one otherwise. */
  async start(): Promise<void> {
    const named = ACTION_ADDRESS.exec(window.location.pathname)?.[1];
    const listed = this.actions.find(action => String(action.id) === named);
    await this.open((listed ?? this.actions[0]!).id);
  }

  /** Open listed action `id` in place of the current one; any other id is refused. */
  async open(id: number): Promise<void> {
    if (!this.tabs.has(id)) throw new ClientError("permission", t("This screen is not available in the portal."));
    const generation = ++this.generation;
    this.closeCurrent();
    for (const [tabId, tab] of this.tabs) tab.setAttribute("aria-selected", String(tabId === id));
    const stage = el("div", undefined, "portal-screen");
    const panel = el("div", undefined, "portal-panel"), controls = el("div", undefined, "portal-controls");
    stage.append(panel, controls);
    this.content.replaceChildren(stage);
    try {
      const result = actionResult(await this.rpc.call("ir.actions.client", "erp_load_web_client_action", { ids: [id], wire_major: 1, context: this.context }));
      if (result.kind !== "client" || result.id !== id) throw new ClientError("server", "Mismatched client action.");
      if (!clientActions.has(result.tag)) throw new ClientError("unsupported", t("This screen is not available on this page. Reload the page."));
      const handle = await clientActions.get(result.tag).create({
        host: stage, panel, controls, rpc: this.rpc, companies: [], messages: this.messages, editorLocale: this.editorLocale,
        run: job => { void job().catch(error => this.showError(error)); },
        notice: message => this.messages.notifications.add(message),
        userId: this.userId, currentCompanyId: this.companyId, csrfToken: this.csrf,
        action: { id: result.id, name: result.name, tag: result.tag, params: result.params },
        restored: null,
        open: async () => { throw new ClientError("permission", t("This screen cannot open other screens in the portal.")); },
      });
      if (generation !== this.generation) { handle.dispose(); return; }
      this.current = { id, handle };
      if (window.location.pathname !== `/erp/action-${id}`) history.replaceState(history.state, "", `/erp/action-${id}`);
    } catch (error) {
      if (generation === this.generation) this.showError(error);
    }
  }

  dispose(): void {
    this.generation++;
    this.closeCurrent();
  }

  private closeCurrent(): void {
    const current = this.current;
    this.current = undefined;
    current?.handle.dispose();
  }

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
    form.addEventListener("submit", () => clearProtectedTabState());
    form.append(token, signOut);
    menu.append(summary, form);
    return menu;
  }
}
