/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { expect, test } from "vitest";
import type { WidgetEnvironment } from "@erpforall/client";
import { staffPicker } from "../src/staffing.js";

test("an agent picker requires a Helpdesk action's authorized directory", () => {
  expect(() => staffPicker({ context: {} } as WidgetEnvironment)).toThrow("Open the agent picker");
});

test("the stock selection control shows eligible agent names and writes their stable keys", () => {
  const values: unknown[] = [];
  const field = staffPicker({
    field: { name: "agent_key", label: "Agent", kind: "char", required: true },
    viewContext: "form", mode: "edit", value: false,
    values: { directory: JSON.stringify([["4", "Alex Support"], ["5", "Charlie Support"]]) }, context: {},
    change: (value: unknown) => values.push(value),
  } as unknown as WidgetEnvironment);
  try {
    const select = field.node.querySelector("select")!;
    expect([...select.options].map(option => option.textContent)).toContain("Charlie Support");
    select.value = "5";
    select.dispatchEvent(new Event("change"));
    expect(values).toEqual(["5"]);
  } finally {
    field.dispose();
  }
});
