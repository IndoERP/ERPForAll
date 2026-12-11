/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { expect, test } from "vitest";
import { menuSearchResults } from "../src/client/header-search.js";
import { indexMenus, searchMenus } from "../src/client/menu-search.js";

test("drawer and header results use the same leading edge for icons and text", () => {
  const clientCss = readFileSync(resolve(process.cwd(), "../addons/web/static/src/client/client.css"), "utf8");
  const rule = clientCss.match(/\.home-menu-result,\s*\.office-menu-option\s*\{([^}]+)\}/)?.[1];
  expect(rule).toMatch(/justify-content:\s*flex-start\s*;/);
  expect(rule).toMatch(/text-align:\s*start\s*;/);
});

test("all reachable destinations are searchable by leaf or path, across aliases, categories and accents", () => {
  const node = (id: number, label: string, action: number | null, children: number[] = []) => ({ id, label, action, children, icon: null });
  const bills = Array.from({ length: 72 }, (_, i) => node(100 + i, `Bill ${i + 1}`, 300 + i));
  const nodes = [node(1, "Accounting", null, [2, 3]), node(2, "Véndors", null, bills.map(n => n.id)), node(3, "Unused", null),
    node(4, "Sales", null, [5]), node(5, "Bill 72", 371), ...bills];
  const entries = indexMenus([1, 4], new Map(nodes.map(n => [n.id, n])));
  expect(searchMenus(entries, "/acc")).toHaveLength(74);
  expect(searchMenus(entries, "sales / bill 72")[0]?.path).toBe("Sales / Bill 72");
  expect(searchMenus(entries, "vendors 72").map(e => [e.menu, e.action])).toEqual([[171, 371]]);
  expect(searchMenus(entries, "bill 72").map(e => e.id)).toEqual([171, 5]);
  expect(searchMenus(entries, "bill 72", new Set([4])).map(e => e.id)).toEqual([5]);
  expect(searchMenus(entries, "accounting")[0]?.menu).toBe(100);
  expect(searchMenus(entries, "unused")).toEqual([]);
});

test("long result lists mount on demand and keep every destination reachable", () => {
  const nodes = Array.from({ length: 101 }, (_, i) => ({ id: i + 1, label: "Entry " + i, action: i + 1, children: [], icon: null }));
  const entries = indexMenus(nodes.map(n => n.id), new Map(nodes.map(n => [n.id, n])));
  const input = document.createElement("input");
  const chosen: number[] = [];
  const search = menuSearchResults(input, {
    find: query => searchMenus(entries, query), href: e => "/erp?menu=" + e.id, choose: e => chosen.push(e.id),
  }, true);
  input.value = "entry";
  expect(search.render()).toBe(101);
  expect(search.results.childElementCount).toBeLessThan(101);
  expect(search.results.firstElementChild?.getAttribute("aria-setsize")).toBe("101");
  const initial = search.results.childElementCount;
  search.results.dispatchEvent(new Event("scroll"));
  expect(search.results.childElementCount).toBeGreaterThan(initial);
  input.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp" }));
  expect(search.results.lastElementChild?.getAttribute("aria-selected")).toBe("true");
  input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter" }));
  expect(chosen).toEqual([101]);
});
