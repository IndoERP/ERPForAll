/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { expect, test, vi } from "vitest";
import type { Field, View } from "../src/client/metadata.js";
import { describeTechnicalScreen, technicalInspectorItems } from "../src/client/technical-inspector.js";

test("the inspector copies only the admitted technical snapshot", async () => {
  const field: Field = {
    name: "name", kind: "char", label: "Name", required: true, readonly: false,
    selection: null, relation: null, relationField: null
  };
  const view: View = { type: "form", mode: "record", fields: [field], nodes: [] };
  const screen = describeTechnicalScreen("test.note", 42, view, "r1");
  const copy = vi.fn(async (_value: string) => {});
  const items = technicalInspectorItems(screen, 7, copy);
  const rendered = items.find(item => item.type === "component")!.render!();
  expect(rendered.node.querySelector("pre")?.textContent).toContain('"viewId": null');
  await items.find(item => item.id === "erp.copy-technical-context")!.callback!();
  expect(copy).toHaveBeenCalledTimes(1);
  expect(JSON.parse(copy.mock.calls[0]![0])).toEqual({
    model: "test.note", actionId: 42, viewType: "form", viewId: null,
    registryVersion: "r1", fields: [{ name: "name", type: "char", relation: null, required: true, readonly: false }],
    recordId: 7
  });
  rendered.dispose();
  expect(technicalInspectorItems(undefined, undefined, copy)).toEqual([]);
});
