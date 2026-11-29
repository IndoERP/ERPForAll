/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { button, el } from "./dom.js";
import { icon } from "./icons.js";
import type { RpcClient } from "./transport.js";

export interface WorkspaceRecord extends Record<string, unknown> {
  id: number;
}
export interface WorkspaceQuery {
  model: string;
  domain: unknown[];
  fields: string[] | Record<string, unknown>;
  order: string;
  offset?: number;
  limit: number;
  context: Record<string, unknown>;
  signal?: AbortSignal;
}
/** Bounded projection for client actions which navigate a hierarchy or display a file collection. */
export async function workspacePage(
  rpc: RpcClient,
  query: WorkspaceQuery,
): Promise<{ records: WorkspaceRecord[]; total: number }> {
  const { fields, signal, ...args } = query;
  const data = await rpc.call(
    query.model,
    "web_search_read",
    {
      domain: args.domain,
      context: args.context,
      limit: args.limit,
      offset: args.offset ?? 0,
      order: args.order,
      specification: Array.isArray(fields) ? Object.fromEntries(fields.map((name) => [name, {}])) : fields,
    },
    signal ? { signal } : {},
  );
  if (
    !data ||
    typeof data !== "object" ||
    !("records" in data) ||
    !Array.isArray(data.records) ||
    !("length" in data) ||
    typeof data.length !== "number" ||
    !Number.isSafeInteger(data.length) ||
    data.records.length > query.limit ||
    !data.records.every((row) => row && Number.isSafeInteger(row.id) && row.id > 0)
  ) {
    throw new Error("Invalid record page.");
  }
  return { records: data.records, total: data.length };
}
export function relatedId(value: unknown): number | undefined {
  const id = Array.isArray(value)
    ? value[0]
    : value && typeof value === "object" && "id" in value
      ? value.id
      : value;
  return typeof id === "number" && Number.isSafeInteger(id) && id > 0 ? id : undefined;
}

export interface FolderEntry {
  id: number;
  name: string;
}
export interface FolderPanelOptions {
  title: string;
  rootLabel: string;
  moreLabel: string;
  children(parent: number | null, offset: number): Promise<{ items: FolderEntry[]; total: number }>;
  select(id: number | null): void;
  report(error: unknown): void;
}
/** Load only the current level; the path lets keyboard and touch users return to any ancestor. */
export function createFolderPanel(options: FolderPanelOptions) {
  const element = el("nav", undefined, "erp-folder-panel");
  element.setAttribute("aria-label", options.title);
  let path: FolderEntry[] = [],
    offset = 0,
    generation = 0;
  const list = el("div"),
    trail = el("div", undefined, "erp-folder-trail");
  element.append(el("h2", options.title), trail, list);
  function navigate(next: FolderEntry[]) {
    path = next;
    options.select(path.at(-1)?.id ?? null);
    void refresh().catch(options.report);
  }
  async function load(append: boolean) {
    const ticket = ++generation;
    const page = await options.children(path.at(-1)?.id ?? null, append ? offset : 0);
    if (ticket !== generation) return;
    if (!append) list.replaceChildren();
    list.querySelector("[data-more]")?.remove();
    for (const entry of page.items) {
      const item = button(entry.name, () => navigate([...path, entry]), "erp-folder-entry");
      item.prepend(icon("folder"));
      list.append(item);
    }
    offset = (append ? offset : 0) + page.items.length;
    if (offset < page.total && page.items.length) {
      const more = button(options.moreLabel, () => void load(true).catch(options.report), "erp-button");
      more.dataset["more"] = "true";
      list.append(more);
    }
  }
  async function refresh() {
    trail.replaceChildren(button(options.rootLabel, () => navigate([]), "erp-folder-entry"));
    path.forEach((entry, i) =>
      trail.append(button(entry.name, () => navigate(path.slice(0, i + 1)), "erp-folder-entry")),
    );
    trail.lastElementChild?.setAttribute("aria-current", "location");
    list.replaceChildren();
    await load(false);
  }
  return {
    element,
    refresh,
    current: (): Readonly<FolderEntry> | undefined => path.at(-1),
    home: () => navigate([]),
    dispose() {
      generation++;
      element.remove();
    },
  };
}
