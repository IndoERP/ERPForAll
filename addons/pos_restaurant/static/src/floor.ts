/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { el, t } from "@erpforall/client";

// Slots stay in the same row and column on every screen. Blank slots are aisles.
const columns = 5;
const limit = 600;
export type Positions = Map<number, number>;

export function positions(ids: readonly number[], saved: string): Positions {
  const available = new Set(ids);
  const result: Positions = new Map();
  const used = new Set<number>();
  if (saved) {
    const data: unknown = JSON.parse(saved);
    if (!Array.isArray(data) || data.length > 500) throw new Error(t("Invalid floor plan."));
    for (const entry of data) {
      if (!Array.isArray(entry) || entry.length !== 2) throw new Error(t("Invalid floor plan."));
      const [id, slot] = entry as unknown[];
      if (typeof id !== "number" || !Number.isSafeInteger(id) || typeof slot !== "number" ||
          !Number.isInteger(slot) || slot < 0 || slot >= limit || used.has(slot) || result.has(id)) {
        throw new Error(t("Invalid floor plan."));
      }
      if (!available.has(id)) continue;
      used.add(slot);
      result.set(id, slot);
    }
  }
  let next = 0;
  for (const id of ids) {
    if (result.has(id)) continue;
    while (used.has(next)) next++;
    result.set(id, next++);
  }
  return result;
}

export function moveTable(plan: Positions, id: number, slot: number): void {
  const from = plan.get(id);
  if (from === undefined || !Number.isInteger(slot) || slot < 0 || slot >= limit || from === slot) return;
  for (const [other, current] of plan) {
    if (current === slot) { plan.set(other, from); break; }
  }
  plan.set(id, slot);
}

export function placeTables(grid: HTMLElement, buttons: Map<number, HTMLButtonElement>,
  plan: Positions, editing: boolean, announce: (text: string) => void): void {
  grid.classList.add("pos-planned-floor");
  grid.classList.toggle("pos-arranging", editing);
  const slots: HTMLElement[] = [];
  let selected: number | null = null;
  function draw() {
    const last = Math.max(0, ...plan.values());
    const size = Math.min(limit, (Math.floor(last / columns) + (editing ? 3 : 1)) * columns);
    while (slots.length < size) {
      const cell = el("div", undefined, "pos-floor-cell");
      cell.dataset["slot"] = String(slots.length);
      slots.push(cell);
      grid.append(cell);
    }
    for (const [id, node] of buttons) {
      const index = plan.get(id)!;
      const cell = slots[index]!;
      if (node.parentElement !== cell) cell.append(node);
      if (editing) {
        node.setAttribute("aria-pressed", String(selected === id));
        node.title = t("Row {row}, column {column}", { row: Math.floor(index / columns) + 1, column: index % columns + 1 });
      }
    }
    while (slots.length > size) slots.pop()?.remove();
  }
  draw();
  if (!editing) return;
  function move(id: number, slot: number) {
    moveTable(plan, id, slot);
    selected = null;
    draw();
    const node = buttons.get(id)!;
    node.focus({ preventScroll: true });
    announce(node.title);
  }
  let drag: { pointer: number; id: number; x: number; y: number; moved: boolean } | null = null;
  let hover: HTMLElement | null = null;
  let skipClick = false;
  function reset() {
    if (drag) {
      const node = buttons.get(drag.id)!;
      node.classList.remove("pos-moving");
      node.style.removeProperty("transform");
    }
    hover?.classList.remove("pos-drop");
    hover = null;
    drag = null;
  }
  for (const [id, node] of buttons) {
    node.addEventListener("keydown", e => {
      const current = plan.get(id)!;
      const deltas: Record<string, number> = { ArrowUp: -columns, ArrowDown: columns, ArrowLeft: -1, ArrowRight: 1 };
      const delta = deltas[e.key];
      if (!delta || drag) return;
      e.preventDefault();
      const target = current + delta;
      if (Math.abs(delta) === 1 && Math.floor(target / columns) !== Math.floor(current / columns)) return;
      move(id, target);
      node.scrollIntoView?.({ block: "nearest", inline: "nearest" });
    });
    node.addEventListener("pointerdown", e => {
      if (drag || !e.isPrimary || e.button !== 0) return;
      skipClick = false;
      node.setPointerCapture(e.pointerId);
      drag = { pointer: e.pointerId, id, x: e.clientX, y: e.clientY, moved: false };
    });
    node.addEventListener("pointermove", e => {
      if (!drag || drag.pointer !== e.pointerId) return;
      const dx = e.clientX - drag.x, dy = e.clientY - drag.y;
      if (!drag.moved && Math.hypot(dx, dy) < 6) return;
      drag.moved = true;
      node.classList.add("pos-moving");
      node.style.transform = "translate(" + dx + "px, " + dy + "px)";
      hover?.classList.remove("pos-drop");
      const hit = document.elementFromPoint(e.clientX, e.clientY)?.closest<HTMLElement>(".pos-floor-cell");
      hover = hit && grid.contains(hit) ? hit : null;
      hover?.classList.add("pos-drop");
    });
    node.addEventListener("pointerup", e => {
      if (drag?.pointer !== e.pointerId) return;
      const target = hover?.dataset["slot"];
      skipClick = drag.moved;
      reset();
      if (target !== undefined) move(id, Number(target));
    });
    node.addEventListener("lostpointercapture", reset);
    node.addEventListener("pointercancel", reset);
  }
  grid.addEventListener("click", e => {
    if (skipClick && e.detail > 0) { skipClick = false; return; }
    if (!(e.target instanceof Element)) return;
    const cell = e.target.closest<HTMLElement>(".pos-floor-cell");
    if (!cell) return;
    const target = Number(cell.dataset["slot"]);
    if (selected !== null) { move(selected, target); return; }
    for (const [id, index] of plan) if (index === target) selected = id;
    draw();
  });
}
