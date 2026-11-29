/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { button, el, errorMessage, icon, type IconName, type ClientActionEnvironment, type ClientActionHandle } from "@erpforall/client";

type Metric = { count: number; domain: unknown[] };
const directory = "hr.hr_employee_directory_action";

function object(value: unknown): Record<string, unknown> {
  if (!value || typeof value !== "object" || Array.isArray(value)) throw new Error("Invalid workforce overview.");
  return value as Record<string, unknown>;
}
function metric(value: unknown): Metric {
  const row = object(value), count = row["count"];
  if (typeof count !== "number" || !Number.isSafeInteger(count) || count < 0 || !Array.isArray(row["domain"])) {
    throw new Error("Invalid workforce metric.");
  }
  return { count, domain: row["domain"] };
}

export async function workforceOverview(env: ClientActionEnvironment): Promise<ClientActionHandle> {
  const company = env.currentCompanyId, open = env.openAction, openMenu = env.openMenuAction;
  if (!company || !open || !openMenu) throw new Error("Employees Dashboard requires a company and navigation services.");
  const currentCompanyName = env.companies.find(entry => entry.id === company)?.name;
  if (!currentCompanyName) throw new Error("The active company is unavailable.");
  const root = el("section", undefined, "hr-overview");
  const loading = el("p", "Loading employees…", "hr-overview-muted");
  loading.setAttribute("role", "status");
  root.append(loading);
  const locale = env.editorLocale.lang.replaceAll("_", "-");
  const numbers = new Intl.NumberFormat(locale);
  const dates = new Intl.DateTimeFormat(locale, { dateStyle: "medium", timeStyle: "short", timeZone: env.editorLocale.tz });
  const context = { allowed_company_ids: [company], lang: env.editorLocale.lang, tz: env.editorLocale.tz };
  const currentCompany = [["company_id", "=", company]];
  const activeEmployees = [...currentCompany, ["active", "=", true]];
  const abort = new AbortController();
  let busy = false, disposed = false;
  const refresh = button("Refresh", () => env.run(load), "erp-button");
  refresh.prepend(icon("refresh-cw"));
  env.controls.append(refresh);
  root.setAttribute("aria-label", "Employees dashboard");
  env.host.append(root);

  function drill(xmlId: string, domain: unknown[]) {
    return () => env.run(() => open!({ xmlId, viewMode: "list", domain, context: {} }));
  }
  function section(label: string, css: string) {
    const panel = el("section", undefined, css);
    panel.append(el("h2", label));
    return panel;
  }
  function shortcut(label: string, glyph: IconName, action: () => void) {
    const link = button("", action, "hr-overview-link");
    link.append(icon(glyph), el("span", label), icon("chevron-right"));
    return link;
  }
  function personal(raw: unknown) {
    const area = section("My attendance", "hr-overview-panel");
    if (raw === null) {
      area.append(el("p", "Ask HR to link your user to an active employee in this company.", "hr-overview-muted"));
      return area;
    }
    const own = object(raw), stamp = own["checked_in"];
    if (!Number.isSafeInteger(own["employee_id"]) || (stamp !== null && typeof stamp !== "string")) throw new Error("Invalid attendance status.");
    const status = el("div", undefined, "hr-overview-status");
    status.append(icon("clock"), el("strong", stamp === null ? "Checked out" : "Checked in"));
    area.append(status);
    if (typeof stamp === "string") area.append(el("p", `Since ${dates.format(new Date(stamp.replace(" ", "T") + "Z"))}`, "hr-overview-muted"));
    area.append(button("Open my attendance", () => env.run(() => env.open({
      type: "ir.actions.client", tag: "hr.attendance_self", name: "My Attendance",
    })), "erp-button"));
    return area;
  }
  function tile(label: string, raw: unknown, target: string, note?: string) {
    const { count, domain } = metric(raw);
    const link = button("", drill(target, domain), "hr-overview-metric");
    link.append(el("span", label), el("strong", numbers.format(count)));
    if (note) link.append(el("small", note));
    return link;
  }
  function render(input: unknown) {
    const reply = object(input);
    if (reply["company_id"] !== company || !("employee" in reply) || !("workforce" in reply)) throw new Error("Invalid company in workforce overview.");
    const layout = document.createDocumentFragment();
    const scope = el("p", undefined, "hr-overview-scope");
    scope.append(icon("building"), el("span", currentCompanyName));
    layout.append(scope);
    const links = section("Workspace", "hr-overview-panel hr-overview-links");
    links.append(shortcut("Employee directory", "contact", drill(directory, activeEmployees)));
    links.append(shortcut("Shift schedule", "calendar-days", () => env.run(() => env.open({
      type: "ir.actions.client", tag: "hr.shift_roster", name: "Shift Schedule",
    }))));
    links.append(shortcut("Departments", "network", drill("hr.hr_department_action", [
      "|", ["company_id", "=", false], ["company_id", "=", company],
    ])));
    if (reply["workforce"] !== null) {
      const hr = object(reply["workforce"]), headcount = metric(hr["headcount"]);
      const workforce = section("Workforce", "hr-overview-summary");
      const metrics = el("div", undefined, "hr-overview-metrics");
      metrics.append(tile("Active employees", hr["headcount"], directory), tile("Checked in", hr["checked_in"], "hr.attendance_records"),
        tile("Without a department", hr["unassigned"], directory), tile("Contracts ending", hr["contracts"], directory, "Next 30 days"));
      workforce.append(metrics); layout.append(workforce);
      const breakdown = section("Largest departments", "hr-overview-panel");
      const groups = hr["departments"];
      if (!Array.isArray(groups) || groups.length > 5) throw new Error("Invalid workforce department breakdown.");
      for (const item of groups) {
        const row = object(item), { count, domain } = metric(row);
        if (typeof row["name"] !== "string" || !row["name"] || count > headcount.count) throw new Error("Invalid workforce department.");
        const link = button("", drill(directory, domain), "hr-overview-department");
        link.append(el("span", row["name"]), el("strong", numbers.format(count)));
        const track = el("span", undefined, "hr-overview-track"), bar = el("span");
        track.setAttribute("aria-hidden", "true");
        bar.style.width = `${headcount.count ? count / headcount.count * 100 : 0}%`;
        track.append(bar); link.append(track); breakdown.append(link);
      }
      if (!groups.length) breakdown.append(el("p", "No active employees assigned to visible departments.", "hr-overview-muted"));
      links.append(el("h3", "Reports across selected companies"), shortcut("Headcount analysis", "chart-column", () => env.run(() => openMenu!("hr.hr_employee_reporting_action"))),
        shortcut("Employee activities", "clipboard-list", () => env.run(() => openMenu!("hr.hr_employee_activity_action"))));
      layout.append(breakdown);
    }
    const personalArea = el("div", undefined, "hr-overview-pair");
    personalArea.append(personal(reply["employee"]), links);
    layout.append(personalArea);
    root.replaceChildren(layout);
  }
  async function load() {
    if (busy || disposed) return;
    busy = true; refresh.disabled = true; root.setAttribute("aria-busy", "true");
    try {
      const reply = await env.rpc.call("hr.employee", "workforce_overview", { context }, { signal: abort.signal });
      if (!disposed) render(reply);
    } catch (error) {
      if (!disposed) {
        const message = el("p", errorMessage(error), "hr-overview-panel");
        message.setAttribute("role", "alert"); root.replaceChildren(message);
      }
    } finally {
      busy = false; refresh.disabled = false; root.removeAttribute("aria-busy");
    }
  }
  await load();
  return { dispose() { disposed = true; abort.abort(); root.remove(); refresh.remove(); } };
}
