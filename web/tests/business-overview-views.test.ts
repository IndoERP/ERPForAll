/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { readFileSync } from "node:fs";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";
import { expect, test } from "vitest";

const addons = join(dirname(fileURLToPath(import.meta.url)), "../../addons");

function record(file: string, id: string): Element {
  const doc = new DOMParser().parseFromString(readFileSync(join(addons, file), "utf8"), "application/xml");
  expect(doc.querySelector("parsererror")).toBeNull();
  const node = doc.querySelector(`record[id="${id}"]`);
  if (!node) throw new Error(`Missing ${id} in ${file}`);
  return node;
}

test("Contacts overview counts use the native directory's company and individual filters", () => {
  const contacts = "contacts/views/contacts_views.xml";
  expect(record(contacts, "contacts_overview_action").querySelector('[name="search_view_id"]')?.getAttribute("ref")).toBe("base.partner_search");
  const dashboard = record(contacts, "contacts_overview_list");
  const search = record("base/data/partner_views.xml", "partner_search");
  for (const [filter, value] of [["companies", "True"], ["individuals", "False"]]) {
    expect(dashboard.querySelector(`dashboard > count[filter="${filter}"]`)).not.toBeNull();
    expect(search.querySelector(`filter[name="${filter}"]`)?.getAttribute("domain")).toBe(`[('is_company', '=', ${value})]`);
  }
});

test("Catalog identifies active products without a category and active goods with zero sales price", () => {
  const file = "product/views/product_template_views.xml";
  const overview = record(file, "catalog_overview_list");
  expect(overview.querySelector('count[name="uncategorized"]')?.getAttribute("domain")).toBe("[('active', '=', True), ('categ_id', '=', False)]");
  expect(overview.querySelector('count[name="zero_price"]')?.getAttribute("domain")).toBe("[('active', '=', True), ('type', '=', 'consu'), ('list_price', '=', 0)]");
  expect(record(file, "product_template_action").querySelector('[name="view_id"]')?.getAttribute("ref")).toBe("product_template_tree_view");
});

test("Employees lands on the workforce dashboard and keeps legacy window actions available", () => {
  const file = "hr/views/hr_employee_views.xml";
  const dashboard = record(file, "workforce_overview_action");
  expect(dashboard.getAttribute("model")).toBe("ir.actions.client");
  expect(dashboard.querySelector('[name="tag"]')?.textContent).toBe("hr.workforce_overview");
  for (const id of ["employee_overview_action", "hr_employee_action", "hr_employee_directory_action", "hr_employee_reporting_action"]) {
    expect(record(file, id).getAttribute("model"), id).toBe("ir.actions.act_window");
  }
  const menus = new DOMParser().parseFromString(readFileSync(join(addons, "hr/views/hr_menus.xml"), "utf8"), "application/xml");
  expect(menus.querySelector("#hr_overview_menu")?.getAttribute("name")).toBe("Dashboard");
  expect(menus.querySelector("#hr_overview_menu")?.getAttribute("action")).toBe("workforce_overview_action");
  expect(menus.querySelector("#hr_employee_menu")?.getAttribute("active")).toBe("False");
  expect(menus.querySelector("#hr_directory_menu")?.getAttribute("groups")).toBe("base.group_user");
  expect(menus.querySelector("#hr_reporting_menu")?.getAttribute("groups")).toBe("hr.group_hr_user");
  expect(record(file, "hr_employee_directory_action").querySelector('[name="group_ids"]')).toBeNull();
  for (const id of ["hr_employee_action", "hr_employee_activity_action", "hr_employee_reporting_action"]) {
    expect(record(file, id).querySelector('[name="group_ids"]')?.getAttribute("eval"), id).toContain("hr.group_hr_user");
  }
});

test("Sales and Purchase worklists use visible search defaults that leave every state accessible when cleared", () => {
  const sale = "sale/views/sale_order_views.xml";
  const purchase = "purchase/views/purchase_views.xml";
  for (const [file, id, search, filter, states] of [
    [sale, "action_quotations", "view_sales_order_filter", "draft", "[('state', 'in', ('draft', 'sent'))]"],
    [sale, "action_orders", "view_sales_order_filter", "sales", "[('state', '=', 'sale')]"],
    [purchase, "purchase_rfq", "purchase_order_search", "open_rfq", "[('state', 'in', ['draft', 'sent', 'to approve'])]"],
  ] as const) {
    const action = record(file, id);
    expect(action.querySelector('[name="domain"]'), id).toBeNull();
    expect(action.querySelector('[name="context"]')?.textContent).toBe(`{'search_default_${filter}': 1}`);
    expect(action.querySelector('[name="search_view_id"]')?.getAttribute("ref")).toBe(search);
    expect(record(file, search).querySelector(`filter[name="${filter}"]`)?.getAttribute("domain")).toBe(states);
  }
});

test("Purchase Overview shows a cross-stage follow-up queue while RFQs open a dedicated worklist", () => {
  const file = "purchase/views/purchase_views.xml";
  const action = record(file, "purchase_overview_action");
  expect(action.querySelector('[name="domain"]')).toBeNull();
  expect(action.querySelector('[name="context"]')?.textContent).toBe("{'search_default_needs_follow_up': 1}");
  expect(action.querySelector('[name="view_id"]')?.getAttribute("ref")).toBe("purchase_overview_list");
  const dashboard = record(file, "purchase_overview_list");
  expect(Array.from(dashboard.querySelectorAll("dashboard > count"), item => item.getAttribute("filter"))).toEqual(["draft", "sent", "to_approve", "waiting_bills"]);
  const filter = record(file, "purchase_order_search").querySelector('filter[name="needs_follow_up"]');
  expect(filter?.getAttribute("domain")).toBe("['|', ('state', 'in', ['draft', 'sent', 'to approve']), '&', ('state', '=', 'purchase'), ('invoice_status', '=', 'to invoice')]");
  expect(record(file, "purchase_order_list").querySelector("dashboard")).toBeNull();
});
