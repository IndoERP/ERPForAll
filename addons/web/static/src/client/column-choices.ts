/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { button, el } from "./dom.js";
import { icon } from "./icons.js";
import type { Field } from "./metadata.js";
import type { PopoverHandle, PopoverService } from "./popover.js";

/** The first declared visible field identifies the row. Preferences affect presentation only. */
export function columnChoices(fields: readonly Field[], scope: string | undefined, popovers: PopoverService | undefined,
  changed: () => void, report: (error: unknown) => void) {
  const allowed = fields.filter(field => !field.invisible);
  const anchor = allowed.find(field => !field.defaultHidden) ?? allowed[0];
  const optional = allowed.filter(field => field.name !== anchor?.name);
  const key = scope && `erpforall.columns.${scope}`;
  const choicesByName = new Map<string, boolean>();
  const visible = (field: Field) => field.name === anchor?.name || (choicesByName.get(field.name) ?? !field.defaultHidden);
  if (key) {
    try {
      const saved: unknown = JSON.parse(localStorage.getItem(key) ?? "{}");
      // Older clients stored an array of explicitly hidden columns.
      if (Array.isArray(saved) && saved.every(name => typeof name === "string")) {
        for (const field of optional) if (saved.includes(field.name)) choicesByName.set(field.name, false);
      } else if (saved !== null && typeof saved === "object" && !Array.isArray(saved) && Object.values(saved).every(value => typeof value === "boolean")) {
        for (const field of optional) if (Object.hasOwn(saved, field.name)) choicesByName.set(field.name, (saved as Record<string, boolean>)[field.name]!);
      } else throw new Error("Invalid saved column choices.");
    } catch (error) { report(error); }
  }
  let panel: PopoverHandle | undefined;
  const trigger = button("", () => {
    if (panel) { panel.close(); return; }
    if (!popovers) return;
    const choices = el("div", undefined, "column-choices");
    for (const field of optional) {
      const label = el("label"), input = el("input");
      input.type = "checkbox"; input.checked = visible(field);
      input.addEventListener("change", () => {
        choicesByName.set(field.name, input.checked);
        if (key) try {
          localStorage.setItem(key, JSON.stringify(Object.fromEntries(choicesByName)));
        } catch (error) { report(error); }
        changed();
      });
      label.append(input, document.createTextNode(field.label)); choices.append(label);
    }
    panel = popovers.open(trigger, choices, { role: "dialog", restoreFocus: true,
      onClose: () => { panel = undefined; trigger.setAttribute("aria-expanded", "false"); } });
    trigger.setAttribute("aria-expanded", "true");
    choices.querySelector("input")?.focus();
  }, "icon-button column-choices-trigger");
  trigger.append(icon("sliders-horizontal"));
  trigger.title = "Choose columns"; trigger.setAttribute("aria-label", trigger.title);
  trigger.setAttribute("aria-haspopup", "dialog"); trigger.setAttribute("aria-expanded", "false");
  return {
    visible: () => allowed.filter(visible),
    attach(cell?: HTMLTableCellElement) {
      if (!cell || !optional.length || !popovers) return;
      cell.classList.add("column-choices-anchor"); cell.append(trigger);
    },
    dispose: () => panel?.close("dispose"),
  };
}
