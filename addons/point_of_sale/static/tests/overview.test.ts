/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { expect, test } from "vitest";

function viewFile(name: string): Document {
  const views = resolve(dirname(fileURLToPath(import.meta.url)), "../../views");
  return new DOMParser().parseFromString(readFileSync(resolve(views, name), "utf8"), "application/xml");
}

test("POS menu bookmarks keep separate targets for the dashboard, cashier and configuration", () => {
  const menus = viewFile("menus.xml");
  const views = viewFile("operations.xml");
  expect(menus.querySelector("menuitem#menu_overview")?.getAttribute("action")).toBe("config_board_window");
  expect(menus.querySelector("menuitem#menu_overview")?.getAttribute("name")).toBe("Dashboard");
  expect(views.querySelector('record#config_board_window > [name="name"]')?.textContent).toBe("Point of Sale Dashboard");
  expect(menus.querySelector("menuitem#menu_terminal")?.getAttribute("action")).toBe("terminal_action");
  expect(menus.querySelector("menuitem#menu_configuration > #menu_registers")?.getAttribute("action")).toBe("config_window");
  expect(menus.querySelector('record#terminal_action > [name="tag"]')?.textContent).toBe("point_of_sale.terminal");
  const action = views.querySelector("record#config_board_window")!;
  expect(action.querySelector('[name="group_ids"]')?.getAttribute("eval")).toContain("point_of_sale.group_cashier");
  expect(action.querySelector('[name="view_mode"]')?.textContent).toBe("kanban,list,form");
  expect(action.querySelector('[name="domain"]')?.textContent).toBe("[('active', '=', True), ('company_id', '=', context['allowed_company_ids'][0])]");
  expect(views.querySelector('record#config_window > [name="group_ids"]')?.getAttribute("eval")).toContain("point_of_sale.group_manager");
  expect(views.querySelector('record#config_window > [name="view_id"]')?.getAttribute("ref")).toBe("config_list");

  for (const [mode, id] of [["kanban", "config_board"], ["list", "config_overview_list"], ["form", "config_overview_form"]]) {
    const binding = views.querySelector(`record#config_board_window_${mode}`)!;
    expect(binding.querySelector('[name="act_window_id"]')?.getAttribute("ref")).toBe("config_board_window");
    expect(binding.querySelector('[name="view_id"]')?.getAttribute("ref")).toBe(id);
    const root = views.querySelector(`record#${id} ${mode}`)!;
    expect(root.getAttribute("create")).toBe("0");
    expect(root.getAttribute(mode === "kanban" ? "can_open" : "edit")).toBe("0");
  }
  expect(views.querySelector('record#config_board kanban main > field[widget="dashboard_card"]')?.getAttribute("name")).toBe("overview_card");
});
