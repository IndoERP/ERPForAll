/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { afterEach, expect, test, vi } from "vitest";
import { readdirSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { SearchModel } from "../src/client/search/search-model.js";
import { createSearchBar } from "../src/client/search/search-bar.js";
import type { Field } from "../src/client/metadata.js";

const field = (name: string, label: string, kind: Field["kind"] = "char"): Field =>
  ({ name, kind, label, required: false, readonly: false, relation: null, relationField: null, selection: null });
const model = (viewNames: string[] = ["name", "city"]): SearchModel => {
  const fields = new Map([["name", field("name", "Complete Name")], ["city", field("city", "City")], ["street2", field("street2", "Street2")], ["type", field("type", "Type")]]);
  return new SearchModel({ model: "t.partner", fields, viewFields: viewNames.map(n => fields.get(n)!) });
};
afterEach(() => document.body.replaceChildren());

const root = resolve(process.cwd(), "..", "addons/web/static/src/client");
const sources = (dir: string): string[] => readdirSync(dir, { withFileTypes: true }).flatMap(entry =>
  entry.name === "vendor" ? [] : entry.isDirectory() ? sources(join(dir, entry.name)) : entry.name.endsWith(".ts") ? [join(dir, entry.name)] : []);

test("no client source text shown to users names an internal task id or roadmap milestone", () => {
  const offenders: string[] = [];
  for (const file of sources(root)) {
    readFileSync(file, "utf8").split("\n").forEach((line, index) => {
      const code = line.trim();
      if (code.startsWith("//") || code.startsWith("*") || code.startsWith("/*")) return;
      if (/\bM[0-9]\.[A-Z][A-Z0-9]*(?:[.-][A-Z0-9]+)*\b|not available until|\buntil M[0-9]/.test(code.replace(/\s\/\/.*$/, ""))) offenders.push(`${file}:${index + 1}`);
    });
  }
  expect(offenders).toEqual([]);
});

test("the filter panel renders only sections that do something", () => {
  const bar = createSearchBar(model(), () => {});
  document.body.append(bar.element);
  bar.element.querySelector<HTMLButtonElement>(".search-menu-toggle")!.click();
  const panel = bar.element.querySelector<HTMLElement>(".erp-search-menu-panel")!;
  expect(panel.querySelectorAll(".erp-search-section")).toHaveLength(1);
  expect(panel.textContent).not.toMatch(/Group By|Favorites|not available/);
  bar.dispose();
});

test("a panel with nothing to offer has no toggle", () => {
  const bar = createSearchBar(new SearchModel({ model: "t.empty", fields: new Map() }), () => {});
  expect(bar.element.querySelector<HTMLButtonElement>(".search-menu-toggle")!.hidden).toBe(true);
  bar.dispose();
});

test("a field facet reads its label once and matches the label in the field selector", () => {
  const m = model(), bar = createSearchBar(m, () => {});
  document.body.append(bar.element);
  bar.input.value = "zzzz";
  bar.form.dispatchEvent(new Event("submit", { cancelable: true }));
  const chip = bar.element.querySelector(".search-facet-chip")!;
  expect(chip.textContent).toContain('Complete Name: "zzzz"');
  expect(chip.textContent!.match(/Complete Name/g)).toHaveLength(1);
  expect(bar.fieldSelect.querySelector(".search-field-trigger")!.textContent).toBe("Complete Name");
  expect(bar.fieldSelect.querySelector(".search-field-trigger")!.getAttribute("aria-label")).toBe("Search field: Complete Name");
  bar.dispose();
});

test("the field selector and the suggestions offer the view's searchable fields in the view's order", () => {
  const m = model(["city", "name"]), bar = createSearchBar(m, () => {});
  document.body.append(bar.element);
  expect([...bar.fieldSelect.querySelectorAll("[role=menuitemradio]")].map(o => o.textContent)).toEqual(["City", "Complete Name"]);
  expect(m.getAutocompleteItems("x").map(i => i.fieldName)).toEqual(["city", "name"]);
  bar.dispose();
});

test("the suggestions put the preferred field first and keep the view's order for the rest", () => {
  const m = model(["name", "city", "street2"]);
  expect(m.getAutocompleteItems("x", "street2").map(i => i.fieldName)).toEqual(["street2", "name", "city"]);
  expect(m.getAutocompleteItems("x").map(i => i.fieldName)).toEqual(["name", "city", "street2"]);
  expect(m.getAutocompleteItems("x", "").map(i => i.fieldName)).toEqual(["name", "city", "street2"]);
  expect(() => m.getAutocompleteItems("x", "unknown")).toThrow("Invalid search field.");
});

const typedModel = (): SearchModel => {
  const fields = new Map<string, Field>([
    ["name", field("name", "Complete Name")],
    ["state", { ...field("state", "Status", "selection"), selection: [["draft", "Draft"], ["done", "Done"]] }],
    ["sequence", field("sequence", "Sequence", "integer")]
  ]);
  return new SearchModel({ model: "t.task", fields, viewFields: [...fields.values()] });
};
const pressKey = (bar: ReturnType<typeof createSearchBar>, key: string): KeyboardEvent => {
  const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true });
  bar.input.dispatchEvent(event);
  return event;
};
const fieldFacets = (m: SearchModel): unknown[] => m.getFacets().map(f => [f.fieldName, f.values]);
const errorText = (bar: ReturnType<typeof createSearchBar>): string | null => {
  const notice = bar.element.querySelector<HTMLElement>("[role=alert]")!;
  return notice.hidden ? null : notice.textContent;
};

const pickField = (bar: ReturnType<typeof createSearchBar>, name: string): void => {
  bar.fieldSelect.querySelector<HTMLButtonElement>(".search-field-trigger")!.click();
  bar.fieldSelect.querySelector<HTMLButtonElement>(`[data-field="${name}"]`)!.click();
};
const typeText = (bar: ReturnType<typeof createSearchBar>, text: string): void => {
  bar.input.value = text;
  bar.input.dispatchEvent(new Event("input"));
};
const suggestedFields = (bar: ReturnType<typeof createSearchBar>): string[] =>
  [...bar.element.querySelectorAll(".erp-autocomplete-item b")].map(b => b.textContent ?? "");

test("typing and pressing Enter searches the field chosen in the field selector", () => {
  const m = model(), bar = createSearchBar(m, () => {});
  document.body.append(bar.element);
  pickField(bar, "city");
  typeText(bar, "Jakarta");
  expect(suggestedFields(bar)[0]).toBe("City");
  bar.input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
  expect(m.getFacets().map(f => [f.fieldName, f.values])).toEqual([["city", ["Jakarta"]]]);
  bar.dispose();
});

test("choosing another field while suggestions are open moves that field to the top", () => {
  const m = model(), bar = createSearchBar(m, () => {});
  document.body.append(bar.element);
  typeText(bar, "Jakarta");
  expect(suggestedFields(bar)[0]).toBe("Complete Name");
  pickField(bar, "city");
  expect(suggestedFields(bar)[0]).toBe("City");
  expect(bar.element.querySelector(".erp-autocomplete-item.active b")!.textContent).toBe("City");
  expect(document.activeElement).toBe(bar.input);
  bar.dispose();
});

test("the default picked field leads the suggestions even when the view lists it later", () => {
  const bar = createSearchBar(model(["city", "name"]), () => {});
  document.body.append(bar.element);
  typeText(bar, "x");
  expect(suggestedFields(bar)).toEqual(["Complete Name", "City"]);
  bar.dispose();
});

test("Tab and form submit search the picked field too, and a click on its row does", () => {
  const m = model(), bar = createSearchBar(m, () => {});
  document.body.append(bar.element);
  pickField(bar, "city");
  typeText(bar, "Bandung");
  expect(pressKey(bar, "Tab").defaultPrevented).toBe(true);
  typeText(bar, "Medan");
  bar.form.dispatchEvent(new Event("submit", { cancelable: true }));
  typeText(bar, "Solo");
  bar.element.querySelector<HTMLElement>(".erp-autocomplete-item")!.click();
  expect(fieldFacets(m)).toEqual([["city", ["Bandung", "Medan", "Solo"]]]);
  bar.dispose();
});

test("a picked selection field with no matching option is an error, never a search on another field", () => {
  const m = typedModel(), bar = createSearchBar(m, () => {});
  document.body.append(bar.element);
  pickField(bar, "state");
  typeText(bar, "zzz");
  expect(suggestedFields(bar)).toEqual(["Complete Name"]);
  expect(bar.element.querySelector(".erp-autocomplete-item.active")).toBeNull();
  pressKey(bar, "Enter");
  expect(fieldFacets(m)).toEqual([]);
  expect(errorText(bar)).toBe("Invalid selection for Status.");
  typeText(bar, "dra");
  pressKey(bar, "Enter");
  expect(fieldFacets(m)).toEqual([["state", ["draft"]]]);
  bar.dispose();
});

test("a picked number field with text is an error, and Tab without a picked-field row adds nothing", () => {
  const m = typedModel(), bar = createSearchBar(m, () => {});
  document.body.append(bar.element);
  pickField(bar, "sequence");
  typeText(bar, "abc");
  expect(pressKey(bar, "Tab").defaultPrevented).toBe(false);
  expect(fieldFacets(m)).toEqual([]);
  typeText(bar, "abc");
  pressKey(bar, "Enter");
  expect(fieldFacets(m)).toEqual([]);
  expect(errorText(bar)).toBe("Invalid number for Sequence.");
  typeText(bar, "7");
  pressKey(bar, "Enter");
  expect(fieldFacets(m)).toEqual([["sequence", ["7"]]]);
  bar.dispose();
});

test("picking another field while editing a chip moves the chip to that field", () => {
  const m = model(), bar = createSearchBar(m, () => {});
  document.body.append(bar.element);
  typeText(bar, "Jakarta");
  pressKey(bar, "Enter");
  expect(fieldFacets(m)).toEqual([["name", ["Jakarta"]]]);
  bar.element.querySelector<HTMLElement>(".search-facet-chip")!.click();
  expect(bar.input.value).toBe("Jakarta");
  pickField(bar, "city");
  pressKey(bar, "Enter");
  expect(fieldFacets(m)).toEqual([["city", ["Jakarta"]]]);
  bar.dispose();
});

test("leaving an emptied input ends the chip edit, so new text is a new search", () => {
  const m = model(), bar = createSearchBar(m, () => {});
  document.body.append(bar.element);
  typeText(bar, "Jakarta");
  pressKey(bar, "Enter");
  bar.element.querySelector<HTMLElement>(".search-facet-chip")!.click();
  typeText(bar, "");
  bar.input.dispatchEvent(new FocusEvent("blur"));
  typeText(bar, "Bogor");
  expect(suggestedFields(bar)[0]).toBe("Complete Name");
  pressKey(bar, "Enter");
  expect(fieldFacets(m)).toEqual([["name", ["Jakarta", "Bogor"]]]);
  bar.dispose();
});

test("the field selector is a menu dropdown, not a native select, and is keyboard operable", () => {
  const bar = createSearchBar(model(), () => {});
  document.body.append(bar.element);
  expect(bar.element.querySelector("select")).toBeNull();
  const trigger = bar.fieldSelect.querySelector<HTMLButtonElement>(".search-field-trigger")!;
  expect(trigger.getAttribute("aria-haspopup")).toBe("true");
  trigger.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }));
  expect(trigger.getAttribute("aria-expanded")).toBe("true");
  bar.fieldSelect.querySelector<HTMLButtonElement>('[data-field="city"]')!.click();
  expect(bar.fieldSelect.value).toBe("city");
  expect(trigger.textContent).toBe("City");
  expect(trigger.getAttribute("aria-expanded")).toBe("false");
  bar.dispose();
});

test("the facet line never wraps and the selection summary is not a box", () => {
  const css = readFileSync(join(root, "client.css"), "utf8");
  expect(css).toMatch(/\.search-chips \{[^}]*flex-wrap: nowrap/);
  expect(css).toMatch(/\.erp-search-input-container \{[^}]*flex-wrap: nowrap/);
  expect(css).not.toMatch(/\.selection-box \{[^}]*(border|background)/);
});

test("Enter with the list closed is handled once, and an empty Enter does nothing", () => {
  const onChange = vi.fn(), m = model(), bar = createSearchBar(m, onChange);
  document.body.append(bar.element);
  expect(pressKey(bar, "Enter").defaultPrevented).toBe(true);
  expect(onChange).not.toHaveBeenCalled();
  typeText(bar, "Jakarta");
  pressKey(bar, "Enter");
  bar.element.querySelector<HTMLElement>(".search-facet-chip")!.click();
  expect(bar.element.querySelector<HTMLElement>(".erp-search-autocomplete")!.style.display).toBe("none");
  bar.input.value = "Bogor";
  expect(pressKey(bar, "Enter").defaultPrevented).toBe(true);
  expect(fieldFacets(m)).toEqual([["name", ["Bogor"]]]);
  expect(onChange).toHaveBeenCalledTimes(2);
  bar.dispose();
});

test("Enter that confirms an IME composition does not search", () => {
  const m = model(), bar = createSearchBar(m, () => {});
  document.body.append(bar.element);
  typeText(bar, "東京");
  const event = new KeyboardEvent("keydown", { key: "Enter", isComposing: true, bubbles: true, cancelable: true });
  bar.input.dispatchEvent(event);
  expect(event.defaultPrevented).toBe(false);
  expect(fieldFacets(m)).toEqual([]);
  bar.dispose();
});

test("a failed search keeps the typed text so it can be fixed, and picking another field clears the error", () => {
  const m = typedModel(), bar = createSearchBar(m, () => {});
  document.body.append(bar.element);
  pickField(bar, "sequence");
  typeText(bar, "abc");
  pressKey(bar, "Enter");
  expect(bar.input.value).toBe("abc");
  expect(errorText(bar)).toBe("Invalid number for Sequence.");
  pickField(bar, "name");
  expect(errorText(bar)).toBeNull();
  bar.dispose();
});

test("the arrows pass through no row, where Enter searches the picked field", () => {
  const m = typedModel(), bar = createSearchBar(m, () => {});
  document.body.append(bar.element);
  pickField(bar, "state");
  typeText(bar, "zzz");
  const active = (): string | null => bar.element.querySelector(".erp-autocomplete-item.active b")?.textContent ?? null;
  expect(active()).toBeNull();
  pressKey(bar, "ArrowDown");
  expect(active()).toBe("Complete Name");
  pressKey(bar, "ArrowDown");
  expect(active()).toBeNull();
  pressKey(bar, "ArrowUp");
  expect(active()).toBe("Complete Name");
  pressKey(bar, "Enter");
  expect(fieldFacets(m)).toEqual([["name", ["zzz"]]]);
  bar.dispose();
});

test("Escape closes the suggestions and clears the text without searching", () => {
  const m = model(), bar = createSearchBar(m, () => {});
  document.body.append(bar.element);
  pickField(bar, "city");
  typeText(bar, "Jakarta");
  pressKey(bar, "Escape");
  expect(bar.input.value).toBe("");
  expect(bar.element.querySelector<HTMLElement>(".erp-search-autocomplete")!.style.display).toBe("none");
  expect(fieldFacets(m)).toEqual([]);
  bar.dispose();
});

test("blur with text kept continues the chip edit", () => {
  const m = model(), bar = createSearchBar(m, () => {});
  document.body.append(bar.element);
  typeText(bar, "Jakarta");
  pressKey(bar, "Enter");
  bar.element.querySelector<HTMLElement>(".search-facet-chip")!.click();
  bar.input.dispatchEvent(new FocusEvent("blur"));
  bar.input.value = "Depok";
  pressKey(bar, "Enter");
  expect(fieldFacets(m)).toEqual([["name", ["Depok"]]]);
  bar.dispose();
});

test("moving one value of a chip to another field keeps the chip's other values, in one change", () => {
  const m = model(), bar = createSearchBar(m, () => {});
  document.body.append(bar.element);
  for (const city of ["Jakarta", "Bogor"]) { typeText(bar, city); pressKey(bar, "Enter"); }
  expect(fieldFacets(m)).toEqual([["name", ["Jakarta", "Bogor"]]]);
  const changes = vi.fn();
  m.subscribe(changes);
  bar.element.querySelector<HTMLElement>(".search-facet-chip")!.click();
  expect(bar.input.value).toBe("Bogor");
  pickField(bar, "city");
  pressKey(bar, "Enter");
  expect(fieldFacets(m)).toEqual([["name", ["Jakarta"]], ["city", ["Bogor"]]]);
  expect(changes).toHaveBeenCalledTimes(1);
  bar.dispose();
});

test("a chosen value cannot move to another field and says so", () => {
  const m = typedModel(), bar = createSearchBar(m, () => {});
  document.body.append(bar.element);
  pickField(bar, "state");
  typeText(bar, "Draft");
  pressKey(bar, "Enter");
  expect(fieldFacets(m)).toEqual([["state", ["draft"]]]);
  bar.element.querySelector<HTMLElement>(".search-facet-chip")!.click();
  pickField(bar, "name");
  pressKey(bar, "Enter");
  expect(fieldFacets(m)).toEqual([["state", ["draft"]]]);
  expect(errorText(bar)).toBe("A chosen Status cannot move to another field. Remove it and search again.");
  bar.dispose();
});
