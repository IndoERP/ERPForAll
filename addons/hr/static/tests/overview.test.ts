/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { expect, test, vi } from "vitest";
import { type ClientActionEnvironment } from "@erpforall/client";
import { workforceOverview } from "../src/overview.js";

function setup(reply: unknown) {
  const host = document.createElement("div"), controls = document.createElement("div");
  const open = vi.fn(), openAction = vi.fn(), openMenuAction = vi.fn();
  const call = vi.fn(async () => reply);
  const env = {
    host, controls, companies: [{ id: 7, name: "Arkana Jakarta" }, { id: 8, name: "Arkana Medan" }], currentCompanyId: 7, editorLocale: { lang: "en_US", tz: "UTC" },
    rpc: { call }, open, openAction, openMenuAction,
    run: (task: () => Promise<void>) => task(),
  } as unknown as ClientActionEnvironment;
  const button = (label: string) => [...host.querySelectorAll("button")].find(b => b.textContent?.startsWith(label));
  return { env, host, controls, button, call, open, openAction, openMenuAction };
}

test("employee can open personal attendance and the company directory without HR metrics", async () => {
  const a = setup({ company_id: 7, employee: { employee_id: 12, checked_in: "2026-10-21 08:30:00" }, workforce: null });
  const dashboard = await workforceOverview(a.env);
  expect(a.call).toHaveBeenCalledWith("hr.employee", "workforce_overview", {
    context: { allowed_company_ids: [7], lang: "en_US", tz: "UTC" },
  }, { signal: expect.any(AbortSignal) });
  expect(a.host.textContent).toContain("Arkana Jakarta");
  expect(a.host.textContent).not.toContain("Arkana Medan");
  expect(a.host.textContent).toContain("Checked in");
  expect(a.host.textContent).toContain("8:30");
  expect(a.button("Contracts ending")).toBeUndefined();
  expect(a.button("Headcount analysis")).toBeUndefined();
  a.button("Open my attendance")!.click();
  expect(a.open).toHaveBeenCalledWith({ type: "ir.actions.client", tag: "hr.attendance_self", name: "My Attendance" });
  a.button("Shift schedule")!.click();
  expect(a.open).toHaveBeenCalledWith({ type: "ir.actions.client", tag: "hr.shift_roster", name: "Shift Schedule" });
  a.button("Employee directory")!.click();
  expect(a.openAction).toHaveBeenCalledWith({ xmlId: "hr.hr_employee_directory_action", viewMode: "list",
    domain: [["company_id", "=", 7], ["active", "=", true]], context: {} });
  dashboard.dispose();
  expect(a.controls.childElementCount).toBe(0);
});

test("officer without an employee link can drill into every metric with exactly the counted domain", async () => {
  const company = ["company_id", "=", 7], active = ["active", "=", true];
  const hr = {
    headcount: { count: 19, domain: [company, active] },
    checked_in: { count: 2, domain: [company, ["check_out", "=", false]] },
    unassigned: { count: 3, domain: [company, active, ["department_id", "=", false]] },
    contracts: { count: 4, domain: [company, active, ["contract_date_end", ">=", "2026-10-01"], ["contract_date_end", "<=", "2026-10-30"]] },
    departments: [{ name: "Support", count: 5, domain: [company, active, ["department_id", "=", 9]] }],
  };
  const a = setup({ company_id: 7, employee: null, workforce: hr });
  const dashboard = await workforceOverview(a.env);
  expect(a.host.textContent).toContain("Ask HR to link");
  expect(a.button("Open my attendance")).toBeUndefined();
  for (const [label, item, target] of [
    ["Active employees", hr.headcount, "hr.hr_employee_directory_action"],
    ["Checked in", hr.checked_in, "hr.attendance_records"],
    ["Without a department", hr.unassigned, "hr.hr_employee_directory_action"],
    ["Contracts ending", hr.contracts, "hr.hr_employee_directory_action"],
    ["Support", hr.departments[0]!, "hr.hr_employee_directory_action"],
  ] as const) {
    a.button(label)!.click();
    expect(a.openAction).toHaveBeenLastCalledWith({ xmlId: target, viewMode: "list", domain: item.domain, context: {} });
  }
  expect(a.host.querySelector("h3")?.textContent).toBe("Reports across selected companies");
  a.button("Headcount analysis")!.click();
  expect(a.openMenuAction).toHaveBeenLastCalledWith("hr.hr_employee_reporting_action");
  a.button("Employee activities")!.click();
  expect(a.openMenuAction).toHaveBeenLastCalledWith("hr.hr_employee_activity_action");
  dashboard.dispose();
});
