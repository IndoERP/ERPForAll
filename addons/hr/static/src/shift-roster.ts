/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { DateTime } from "luxon";
import {
  button,
  el,
  errorMessage,
  icon,
  type ClientActionEnvironment,
  type ClientActionHandle,
} from "@erpforall/client";

type Scale = "week" | "day";
type Employee = { id: number; name: string; department: string };
type Shift = { id: number; name: string; employee: number; start: DateTime; end: DateTime };
const PAGE_SIZE = 25;
const SHIFT_LIMIT = 500;
const model = "hr.employee.shift";
const wire = (d: DateTime) => d.toUTC().toFormat("yyyy-MM-dd HH:mm:ss");
const hour = (d: DateTime) => d.toFormat("HH:mm");
const localDay = (d: DateTime) => d.toFormat("yyyy-MM-dd");

function rows(raw: unknown, limit: number): Record<string, unknown>[] {
  if (
    !Array.isArray(raw) ||
    raw.length > limit ||
    raw.some((v) => !v || typeof v !== "object" || Array.isArray(v))
  ) {
    throw new Error("Invalid shift schedule response.");
  }
  return raw as Record<string, unknown>[];
}
function id(raw: unknown): number {
  if (typeof raw !== "number" || !Number.isSafeInteger(raw) || raw < 1)
    throw new Error("Invalid schedule record ID.");
  return raw;
}
function name(raw: unknown): string {
  if (typeof raw !== "string" || !raw.trim()) throw new Error("Invalid schedule record name.");
  return raw;
}
function shift(row: Record<string, unknown>, zone: string): Shift {
  const stamp = (value: unknown) =>
    typeof value === "string"
      ? DateTime.fromSQL(value, { zone: "utc" }).setZone(zone)
      : DateTime.invalid("Missing timestamp");
  const start = stamp(row.start_at),
    end = stamp(row.end_at);
  if (!start.isValid || !end.isValid || end <= start) throw new Error("Invalid shift time range.");
  return {
    id: id(row.id),
    name: name(row.name),
    employee: id(Array.isArray(row.employee_id) ? row.employee_id[0] : row.employee_id),
    start,
    end,
  };
}

export async function shiftRoster(env: ClientActionEnvironment): Promise<ClientActionHandle> {
  const company = env.currentCompanyId,
    zone = env.editorLocale.tz,
    locale = env.editorLocale.lang.replaceAll("_", "-");
  const companyName = env.companies.find((entry) => entry.id === company)?.name;
  if (!company || !companyName || !env.openAction)
    throw new Error("Shift Schedule requires an active company and navigation.");
  const context = { allowed_company_ids: [company], lang: env.editorLocale.lang, tz: zone };
  const today = () => DateTime.now().setZone(zone).setLocale(locale).startOf("day");
  const prior =
    env.restored && typeof env.restored === "object" ? (env.restored as Record<string, unknown>) : {};
  const initial = typeof prior.date === "string" ? DateTime.fromISO(prior.date, { zone, locale }) : today();
  let selected: DateTime = initial.isValid ? initial.startOf("day") : today();
  let scale: Scale = prior.scale === "day" ? "day" : "week";
  let query = typeof prior.query === "string" ? prior.query.slice(0, 120) : "";
  let offset =
    typeof prior.offset === "number" && Number.isSafeInteger(prior.offset) && prior.offset >= 0
      ? prior.offset
      : 0;
  let pending: AbortController | undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let disposed = false;
  const root = el("section", undefined, "hr-roster");
  root.setAttribute("aria-label", "Employee shift schedule");
  const toolbar = el("div", undefined, "hr-roster-tools");
  const period = el("h2");
  const scope = el("p", companyName + " · " + zone, "hr-roster-scope");
  const title = el("div");
  title.append(period, scope);
  const when = el("div", undefined, "hr-roster-period");
  const arrow = (label: string, delta: -1 | 1) => {
    const b = button(
      "",
      () => {
        selected = selected.plus({ days: delta * (scale === "week" ? 7 : 1) });
        reload();
      },
      "erp-button",
    );
    b.setAttribute("aria-label", label);
    b.title = label;
    b.append(icon(delta < 0 ? "chevron-left" : "chevron-right"));
    return b;
  };
  const picker = el("input");
  picker.type = "date";
  picker.setAttribute("aria-label", "Go to date");
  picker.addEventListener("change", () => {
    const picked = DateTime.fromISO(picker.value, { zone, locale });
    if (picked.isValid) {
      selected = picked;
      reload();
    }
  });
  when.append(
    arrow("Previous period", -1),
    button(
      "Today",
      () => {
        selected = today();
        reload();
      },
      "erp-button",
    ),
    arrow("Next period", 1),
    picker,
  );
  const modes = el("div", undefined, "hr-roster-modes");
  const toScale = (s: Scale) => {
    scale = s;
    reload();
  };
  const dayMode = button("Day", () => toScale("day"), "erp-button");
  const weekMode = button("Week", () => toScale("week"), "erp-button");
  modes.append(dayMode, weekMode);
  const filter = el("input");
  filter.type = "search";
  filter.placeholder = "Find employee…";
  filter.maxLength = 120;
  filter.setAttribute("aria-label", "Find employee");
  filter.value = query;
  filter.addEventListener("input", () => {
    clearTimeout(timer);
    query = filter.value.trim();
    offset = 0;
    pending?.abort();
    timer = setTimeout(() => {
      if (!disposed) reload();
    }, 220);
  });
  toolbar.append(when, modes, filter);
  const content = el("div", undefined, "hr-roster-body");
  const status = el("p", undefined, "hr-roster-status");
  status.setAttribute("role", "status");
  const pager = el("div", undefined, "hr-roster-pager");
  const prev = button(
    "Previous employees",
    () => {
      offset = Math.max(0, offset - PAGE_SIZE);
      reload();
    },
    "erp-button",
  );
  const next = button(
    "Next employees",
    () => {
      offset += PAGE_SIZE;
      reload();
    },
    "erp-button",
  );
  pager.append(prev, next);
  root.append(title, toolbar, status, content, pager);
  env.host.append(root);
  const list = button(
    "Shift list",
    () =>
      env.run(() =>
        env.openAction!({
          xmlId: "hr.shift_window",
          viewMode: "list",
          domain: [["company_id", "=", company]],
          context: {},
        }),
      ),
    "erp-button",
  );
  env.controls.append(list);
  const add = button(
    "New shift",
    () =>
      env.run(() => {
        const start = selected.set({ hour: 8 });
        return env.openAction!({
          xmlId: "hr.shift_window",
          viewMode: "form",
          domain: [],
          context: { default_start_at: wire(start), default_end_at: wire(start.plus({ hours: 8 })) },
        });
      }),
    "erp-button erp-button-primary",
  );
  if (env.action.params.can_manage === true) env.controls.append(add);

  function chip(s: Shift, person: Employee, text: string) {
    const detail =
      person.name +
      " · " +
      s.name +
      " · " +
      s.start.toFormat("ccc d LLL HH:mm") +
      " – " +
      s.end.toFormat("ccc d LLL HH:mm");
    const b = button(
      "",
      () =>
        env.run(() =>
          env.open({
            type: "ir.actions.act_window",
            name: "Employee shift",
            res_model: model,
            res_id: s.id,
            views: [[false, "form"]],
            target: "current",
          }),
        ),
      "hr-roster-shift",
    );
    b.title = detail;
    b.setAttribute("aria-label", detail);
    b.append(el("strong", text), el("span", s.name));
    return b;
  }

  function draw(start: DateTime, end: DateTime, people: Employee[], shifts: Shift[]) {
    const frame = el("div", undefined, "hr-roster-scroll");
    frame.tabIndex = 0;
    frame.setAttribute("role", "region");
    frame.setAttribute("aria-label", "Shift timeline");
    const table = el("table", undefined, "hr-roster-table hr-roster-" + scale);
    const head = table.createTHead().insertRow();
    const who = el("th", "Employee");
    who.scope = "col";
    head.append(who);
    const days = Array.from({ length: scale === "week" ? 7 : 1 }, (_, i) => start.plus({ days: i }));
    const nowDay = localDay(today());
    if (scale === "week") {
      for (const d of days) {
        const th = el("th");
        th.scope = "col";
        if (localDay(d) === nowDay) th.className = "hr-roster-today";
        const jump = button(
          d.toFormat("ccc d"),
          () => {
            selected = d;
            toScale("day");
          },
          "hr-roster-date",
        );
        jump.title = "View " + d.toLocaleString(DateTime.DATE_FULL);
        th.append(jump);
        head.append(th);
      }
    } else {
      const th = el("th");
      th.scope = "col";
      const axis = el("div", undefined, "hr-roster-axis");
      for (let t = start; t < end; t = t.plus({ hours: 4 })) {
        const tick = el("span", hour(t));
        tick.style.insetInlineStart = ((+t - +start) / (+end - +start)) * 100 + "%";
        axis.append(tick);
      }
      th.append(axis);
      head.append(th);
    }
    const body = table.createTBody();
    for (const person of people) {
      const tr = body.insertRow(),
        label = el("th");
      label.scope = "row";
      label.append(el("strong", person.name));
      if (person.department) label.append(el("small", person.department));
      tr.append(label);
      const own = shifts.filter((s) => s.employee === person.id);
      for (const d of days) {
        const stop = d.plus({ days: 1 }),
          td = tr.insertCell();
        if (localDay(d) === nowDay) td.classList.add("hr-roster-today");
        const current = own.filter((s) => s.start < stop && s.end > d);
        if (scale === "week") {
          for (const s of current) {
            const from = s.start < d ? "↤" : hour(s.start);
            const to = s.end > stop ? "↦" : hour(s.end);
            td.append(chip(s, person, from + " – " + to));
          }
        } else {
          const track = el("div", undefined, "hr-roster-track");
          track.style.setProperty("--roster-four-hours", ((4 * 3600000) / (+end - +start)) * 100 + "%");
          const lanes: number[] = [];
          for (const s of current) {
            const left = Math.max(+start, +s.start),
              right = Math.min(+end, +s.end);
            let lane = lanes.findIndex((until) => until <= left);
            if (lane < 0) lane = lanes.length;
            lanes[lane] = right;
            const bar = chip(s, person, hour(s.start) + " – " + hour(s.end));
            bar.style.insetInlineStart = (100 * (left - +start)) / (+end - +start) + "%";
            bar.style.inlineSize = (100 * (right - left)) / (+end - +start) + "%";
            bar.style.top = 0.3 + 3 * lane + "rem";
            track.append(bar);
          }
          track.style.minHeight = Math.max(1, lanes.length) * 3 + 0.6 + "rem";
          td.append(track);
        }
      }
    }
    frame.append(table);
    content.replaceChildren(frame);
  }

  async function load() {
    clearTimeout(timer);
    pending?.abort();
    const controller = new AbortController();
    pending = controller;
    const start = scale === "week" ? selected.startOf("week") : selected.startOf("day");
    const end = start.plus({ days: scale === "week" ? 7 : 1 });
    period.textContent =
      scale === "week"
        ? start.toFormat("d LLL") + " – " + end.minus({ days: 1 }).toFormat("d LLL yyyy")
        : start.toLocaleString(DateTime.DATE_FULL);
    weekMode.setAttribute("aria-pressed", String(scale === "week"));
    dayMode.setAttribute("aria-pressed", String(scale === "day"));
    picker.value = localDay(selected);
    status.textContent = "Loading schedule…";
    content.replaceChildren();
    content.setAttribute("aria-busy", "true");
    pager.hidden = true;
    try {
      const domain: unknown[] = [
        ["company_id", "=", company],
        ["active", "=", true],
      ];
      if (query) domain.push(["name", "ilike", query]);
      const employees = rows(
        await env.rpc.call(
          "hr.employee",
          "search_read",
          {
            domain,
            fields: ["id", "name", "department_id"],
            order: "name asc, id asc",
            limit: PAGE_SIZE + 1,
            offset,
            context,
          },
          { signal: controller.signal },
        ),
        PAGE_SIZE + 1,
      );
      if (controller.signal.aborted) return;
      const people = employees
        .slice(0, PAGE_SIZE)
        .map((row) => ({
          id: id(row.id),
          name: name(row.name),
          department: Array.isArray(row.department_id) ? name(row.department_id[1]) : "",
        }));
      const ids = people.map((p) => p.id);
      const shifts = people.length
        ? rows(
            await env.rpc.call(
              model,
              "search_read",
              {
                domain: [
                  ["company_id", "=", company],
                  ["employee_id", "in", ids],
                  ["start_at", "<", wire(end)],
                  ["end_at", ">", wire(start)],
                ],
                fields: ["id", "name", "employee_id", "start_at", "end_at"],
                order: "start_at asc, id asc",
                limit: SHIFT_LIMIT + 1,
                context,
              },
              { signal: controller.signal },
            ),
            SHIFT_LIMIT + 1,
          ).map((row) => shift(row, zone))
        : [];
      if (controller.signal.aborted) return;
      if (shifts.length > SHIFT_LIMIT)
        throw new Error("Too many shifts in this period. Choose Day or find an employee.");
      status.textContent = !people.length
        ? "No employees match this selection."
        : (shifts.length
            ? shifts.length + (shifts.length === 1 ? " shift" : " shifts")
            : "No shifts scheduled") +
          " · Employees " +
          (offset + 1) +
          "–" +
          (offset + people.length);
      if (people.length) draw(start, end, people, shifts);
      pager.hidden = !offset && employees.length <= PAGE_SIZE;
      prev.disabled = offset === 0;
      next.disabled = employees.length <= PAGE_SIZE;
    } catch (err) {
      if (!controller.signal.aborted) {
        status.textContent = errorMessage(err);
        content.replaceChildren(button("Retry", reload, "erp-button"));
      }
    } finally {
      if (!controller.signal.aborted) content.removeAttribute("aria-busy");
    }
  }
  function reload() {
    env.run(load);
  }
  await load();
  return {
    captureState: () => ({ date: localDay(selected), scale, query, offset }),
    dispose() {
      disposed = true;
      clearTimeout(timer);
      pending?.abort();
      root.remove();
      list.remove();
      add.remove();
    },
  };
}
