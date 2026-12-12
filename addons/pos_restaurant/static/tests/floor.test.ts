/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { expect, test, vi } from "vitest";
import { positions, moveTable, placeTables } from "../src/floor.js";

test("a new table fills a gap, other floors are excluded and invalid slots fail closed", () => {
  const plan = positions([1, 2, 3], "[[2,5],[1,0],[9,1]]");
  expect([...plan]).toEqual([[2,5],[1,0],[3,1]]);
  moveTable(plan, 1, 5);
  moveTable(plan, 3, -1);
  expect([...plan]).toEqual([[2,0],[1,5],[3,1]]);
  expect(() => positions([1,2], "[[1,4],[2,4]]")).toThrow();
  expect(() => positions([1], "[[1,999999]]")).toThrow();
});

test("pointer capture moves a table only on release, including on touch screens", () => {
  const grid = document.createElement("div");
  const node = document.createElement("button");
  const plan = positions([1], "");
  placeTables(grid, new Map([[1,node]]), plan, true, vi.fn());
  node.setPointerCapture = vi.fn();
  const hit = grid.querySelector('[data-slot="8"]')!;
  const at = Object.getOwnPropertyDescriptor(document, "elementFromPoint");
  Object.defineProperty(document, "elementFromPoint", {configurable:true, value: () => hit});
  const pointer = (name:string, x:number) => node.dispatchEvent(new PointerEvent(name, {
    pointerType:"touch", isPrimary:true, pointerId:1, clientX:x, clientY:5, bubbles:true,
  }));
  try {
    pointer("pointerdown", 1); pointer("pointermove", 35); pointer("pointercancel", 35);
    expect(plan.get(1)).toBe(0);
    pointer("pointerdown", 1); pointer("pointermove", 35); pointer("pointerup", 35);
    expect(plan.get(1)).toBe(8);
    expect(node.parentElement).toBe(hit);
  } finally {
    if (at) Object.defineProperty(document, "elementFromPoint", at);
    else Reflect.deleteProperty(document, "elementFromPoint");
  }
});
