/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { el } from "./dom.js";
import { array, integer, object, text } from "./metadata.js";
import { registerFieldWidget, type WidgetEnvironment, type WidgetHandle } from "./registry.js";
import { registerTranslations, t } from "./translate.js";

registerTranslations("id", {
  "Select a company to view access rights.": "Pilih perusahaan untuk melihat hak akses.",
  "Loading access rights…": "Memuat hak akses…",
  "Access rights could not be loaded.": "Hak akses gagal dimuat.",
});

interface Application { id: number; name: string; sequence: number }
interface Privilege extends Application { placeholder: string; application?: Application }
interface Group extends Application { privilege?: Privilege; implied: Set<number>; disjoint: Set<number> }

function relationId(value: unknown): number {
  return integer(typeof value === "number" ? value : object(value)["id"], "group id");
}

function named(row: Record<string, unknown>): Application {
  return { id: relationId(row), name: text(row["name"], "name"), sequence: Number(row["sequence"] || 0) };
}

function group(value: unknown): Group {
  const row = object(value);
  const privilege = row["privilege_id"] && object(row["privilege_id"]);
  const result: Group = { ...named(row),
    implied: new Set(array(row["all_implied_ids"], "implied groups").map(relationId)),
    disjoint: new Set(array(row["disjoint_ids"], "disjoint groups").map(relationId)),
  };
  if (privilege) {
    const p = object(privilege);
    result.privilege = { ...named(p), placeholder: p["placeholder"] ? text(p["placeholder"], "placeholder") : t("None") };
    if (p["category_id"]) result.privilege.application = named(object(p["category_id"]));
  }
  return result;
}

const order = (a: Application, b: Application) => a.sequence - b.sequence || a.name.localeCompare(b.name) || a.id - b.id;

/** A fork or implication cycle is not a single ladder of access levels. */
export function isAccessLadder(groups: readonly { id: number; implied: ReadonlySet<number> }[]): boolean {
  return groups.every((a, i) => groups.slice(i + 1).every(b => a.implied.has(b.id) !== b.implied.has(a.id)));
}

async function accessChoices(env: WidgetEnvironment, signal: AbortSignal): Promise<Group[]> {
  const result: Group[] = [];
  const application = { fields: { name: {}, sequence: {} } };
  const privilege = { fields: { name: {}, sequence: {}, placeholder: {}, category_id: application } };
  for (let offset = 0; ; offset += 200) {
    const page = object(await env.rpc.call("res.groups", "web_search_read", {
      domain: [], order: "id", limit: 200, offset, context: env.context,
      specification: { name: {}, sequence: {}, privilege_id: privilege, all_implied_ids: {}, disjoint_ids: {} },
    }, { signal, background: true }));
    const rows = array(page["records"], "groups");
    result.push(...rows.map(group));
    if (rows.length < 200) return result;
  }
}

function renderRights(env: WidgetEnvironment): WidgetHandle {
  const node = el("div", undefined, "user-access-rights");
  if (!env.values?.["company_id"]) {
    node.append(el("p", t("Select a company to view access rights."), "access-rights-status"));
    return { node, dispose() {} };
  }
  const controller = new AbortController();
  const signal = env.signal ? AbortSignal.any([env.signal, controller.signal]) : controller.signal;
  const values = env.value ? array(env.value, "direct groups") : [];
  const direct = new Map(values.map(value => [relationId(value), value] as const));
  const readonly = env.field.readonly || env.mode === "read";

  node.setAttribute("aria-busy", "true");
  const status = el("p", t("Loading access rights…"), "access-rights-status");
  status.setAttribute("role", "status");
  node.append(status);

  async function load(): Promise<void> {
    if (signal.aborted) return;
    const groups = await accessChoices(env, signal);
    if (signal.aborted) return;
    const effective = new Set(direct.keys());
    for (const g of groups) if (direct.has(g.id)) for (const id of g.implied) effective.add(id);
    if (groups.some(g => effective.has(g.id) && [...g.disjoint].some(id => effective.has(id)))) {
      const alert = el("p", t("The selected access rights include incompatible user types."));
      alert.setAttribute("role", "alert");
      node.append(alert);
    }

    const sections = new Map<number, { app: Application; privileges: Map<number, Group[]> }>();
    const other = { id: 0, name: t("Other"), sequence: Number.MAX_SAFE_INTEGER };
    for (const g of groups) {
      const app = g.privilege?.application ?? other;
      const section = sections.get(app.id) ?? { app, privileges: new Map<number, Group[]>() };
      sections.set(app.id, section);
      const key = g.privilege?.id ?? 0;
      const siblings = section.privileges.get(key) ?? [];
      siblings.push(g);
      section.privileges.set(key, siblings);
    }
    function change(removed: readonly Group[], added?: Group): void {
      for (const g of removed) direct.delete(g.id);
      if (added) direct.set(added.id, { id: added.id, display_name: added.name });
      env.change([...direct.values()]);
    }
    for (const { app, privileges } of [...sections.values()].sort((a, b) => order(a.app, b.app))) {
      const section = el("fieldset", undefined, "access-rights-section");
      if (app === other) section.classList.add("access-rights-other");
      section.append(el("legend", app.name));
      const families = [...privileges.values()].sort((a, b) => order(a[0]!.privilege ?? other, b[0]!.privilege ?? other));
      for (const siblings of families) {
        const privilege = siblings[0]!.privilege;
        siblings.sort(order);
        if (privilege && isAccessLadder(siblings)) {
          const label = el("label", undefined, "access-rights-level");
          label.append(el("span", privilege.name));
          const select = el("select");
          select.disabled = readonly;
          const levels = siblings.toSorted((a, b) => a.id === b.id ? 0 : a.implied.has(b.id) ? 1 : -1);
          select.append(new Option(privilege.placeholder, ""));
          for (const g of levels) select.append(new Option(g.name, String(g.id)));
          const selected = levels.filter(g => direct.has(g.id)).at(-1);
          select.value = selected ? String(selected.id) : "";
          select.addEventListener("change", () => change(siblings, levels.find(g => String(g.id) === select.value)));
          label.append(select);
          const inherited = levels.filter(g => !direct.has(g.id) && effective.has(g.id));
          if (inherited.length) label.append(el("small", t("Inherited: {groups}", { groups: inherited.map(g => g.name).join(", ") })));
          section.append(label);
        } else {
          const holder = el("fieldset", undefined, "access-rights-options");
          if (privilege) holder.append(el("legend", privilege.name));
          for (const g of siblings) {
            const label = el("label");
            const input = el("input");
            input.type = "checkbox";
            input.checked = direct.has(g.id);
            input.disabled = readonly;
            input.addEventListener("change", () => change([g], input.checked ? g : undefined));
            const inherited = !input.checked && effective.has(g.id);
            label.append(input, el("span", inherited ? t("{name} (inherited)", { name: g.name }) : g.name));
            holder.append(label);
          }
          section.append(holder);
        }
      }
      node.append(section);
    }
    status.remove();
    node.removeAttribute("aria-busy");
  }
  // Initial reads must also run while the form is navigating or applying a company onchange.
  void load().catch(error => {
    if (signal.aborted) return;
    node.removeAttribute("aria-busy");
    status.textContent = t("Access rights could not be loaded.");
    env.report(error);
  });
  return { node, dispose: () => controller.abort() };
}

registerFieldWidget("web.user_access_rights", { kinds: ["many2many"], render: renderRights });
