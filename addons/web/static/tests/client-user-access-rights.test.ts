/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { expect, test, vi } from "vitest";
import { fieldWidgets, type WidgetEnvironment } from "../src/client/registry.js";
import { RpcClient } from "../src/client/transport.js";
import "../src/client/user-access-rights.js";

const app = { id: 1, name: "Services", sequence: 1 };
const privilege = (id: number, name: string) => ({ id, name, sequence: id, placeholder: "No role", category_id: app });
const support = privilege(5, "Helpdesk");
const history = privilege(6, "History");
const group = (id: number, name: string, p: typeof support | false, implied: number[], disjoint: number[] = []) =>
  ({ id, name, privilege_id: p, sequence: id, all_implied_ids: [id, ...implied], disjoint_ids: disjoint });

async function editor(value: number[], company: number | false = 3) {
  const rpc = new RpcClient(async () => { throw new Error("unexpected transport"); }, () => {});
  vi.spyOn(rpc, "call").mockResolvedValue({ records: [
    group(10, "User", support, [1]), group(11, "Manager", support, [1, 10]),
    group(21, "Auditor", history, []), group(22, "Importer", history, []),
    group(1, "Internal", false, [], [2]), group(2, "Portal", false, [], [1]),
  ] });
  const change = vi.fn();
  const field: WidgetEnvironment["field"] = { name: "group_ids", label: "Groups", kind: "many2many", relation: "res.groups",
    relationField: null, required: false, readonly: false, selection: null };
  const env: WidgetEnvironment = { rpc, context: {}, field, value, values: { company_id: company }, change,
    run: () => { throw new Error("An initial read must not dispatch a user action"); }, report: e => { throw e; } };
  const handle = fieldWidgets.get("web.user_access_rights").render(env);
  if (company) await vi.waitFor(() => expect(handle.node.querySelector("select")).not.toBeNull());
  return { node: handle.node, change, rpc };
}

test("opening preserves legacy direct levels, changing a level retains independent and unseen memberships", async () => {
  const { node, change } = await editor([10, 11, 21, 22, 99]);
  expect(change).not.toHaveBeenCalled();
  const select = node.querySelector("select")!;
  expect(select.value).toBe("11");
  expect(node.textContent).toContain("Services");
  expect(node.querySelectorAll('input:checked')).toHaveLength(2);
  select.value = "";
  select.dispatchEvent(new Event("change"));
  expect(change).toHaveBeenCalledWith([21, 22, 99]);
});

test("implied rights are informational and incompatible effective user types are reported", async () => {
  const { node, change } = await editor([11, 2]);
  expect(node.textContent).toContain("Inherited: User");
  expect(node.querySelector('[role="alert"]')).not.toBeNull();
  expect(change).not.toHaveBeenCalled();
});

test("a company is required before loading groups, and a preselected company loads them on mount", async () => {
  const empty = await editor([99], false);
  expect(empty.rpc.call).not.toHaveBeenCalled();
  expect(empty.node.querySelector("fieldset")).toBeNull();
  expect(empty.change).not.toHaveBeenCalled();
  const ready = await editor([99], 7);
  expect(ready.rpc.call).toHaveBeenCalledOnce();
  expect(ready.node.querySelectorAll(".access-rights-section")).toHaveLength(2);
  expect(ready.change).not.toHaveBeenCalled();
});
