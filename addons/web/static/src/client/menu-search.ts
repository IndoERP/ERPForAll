/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
interface MenuNode {
  id: number; label: string; icon: string | null; action: number | null; children: readonly number[];
}
export interface MenuDestination {
  id: number; menu: number; action: number; root: number; label: string; parentPath: string; path: string; icon: string | null;
  labelKey: string; pathKey: string;
}
const fold = (value: string): string => value.normalize("NFKD").replace(/\p{M}+/gu, "").toLowerCase();

/** Build once from the session's validated navigation tree. A section opens its first reachable action. */
export function indexMenus(roots: readonly number[], menus: ReadonlyMap<number, MenuNode>): MenuDestination[] {
  const entries: MenuDestination[] = [];
  function visit(id: number, root: MenuNode, parentPath: string): MenuDestination | undefined {
    const node = menus.get(id)!;
    const path = parentPath ? parentPath + " / " + node.label : node.label;
    const start = entries.length;
    const entry = { id, root: root.id, label: node.label, parentPath, menu: id, action: node.action ?? 0, path, icon: node.icon ?? root.icon,
      labelKey: fold(node.label), pathKey: fold(path) };
    entries.push(entry);
    for (const child of node.children) {
      const destination = visit(child, root, path);
      if (!entry.action && destination) { entry.action = destination.action; entry.menu = destination.menu; }
    }
    if (entry.action) return entry;
    entries.length = start; // This entire branch has no destination.
    return undefined;
  }
  for (const root of roots) visit(root, menus.get(root)!, "");
  return entries;
}

export function searchMenus(entries: readonly MenuDestination[], query: string, roots?: ReadonlySet<number>): MenuDestination[] {
  const words = fold(query).split(/[\s/]+/u).filter(Boolean);
  const phrase = words.join(" ");
  const exact: MenuDestination[] = [], prefix: MenuDestination[] = [], direct: MenuDestination[] = [], descendants: MenuDestination[] = [];
  for (const entry of entries) {
    if (roots && !roots.has(entry.root)) continue;
    if (entry.labelKey === phrase) exact.push(entry);
    else if (entry.labelKey.startsWith(phrase)) prefix.push(entry);
    else if (words.every(word => entry.labelKey.includes(word))) direct.push(entry);
    else if (words.every(word => entry.pathKey.includes(word))) descendants.push(entry);
  }
  return exact.concat(prefix, direct, descendants);
}
