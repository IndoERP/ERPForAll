/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { DateTime } from "luxon";
import { step } from "./calendar.js";
import { button, el, errorMessage } from "./dom.js";
import type { EditorLocale } from "./datetime-values.js";
import {
  type Bar,
  GANTT_PAGE_SIZE,
  type GanttPage,
  type GanttSource,
  type GanttState,
  placeBars,
  readGantt,
} from "./gantt.js";
import { icon } from "./icons.js";
import type { GanttNode, GanttScale, View } from "./metadata.js";
import { ClientError } from "./transport.js";
export type { GanttState } from "./gantt.js";

interface Options extends GanttSource {
  view: View;
  locale: EditorLocale;
  initial?: Partial<GanttState>;
  scopeLabel?: string;
  open?: (id: number) => Promise<void>;
  changed?: (state: GanttState) => void;
  run: (job: () => Promise<void>) => void;
}
const SCALES: readonly GanttScale[] = ["day", "week", "month"];
const LABELS: Record<GanttScale, string> = { day: "Day", week: "Week", month: "Month" };
function ganttRoot(view: View): GanttNode {
  const root = view.nodes[0];
  if (view.type !== "gantt" || root?.kind !== "gantt") {
    throw new ClientError("server", "Missing Gantt view description.");
  }
  return root;
}
export function mountGantt(o: Options) {
  const root = ganttRoot(o.view);
  const { tz: zone, lang } = o.locale, locale = lang.replaceAll("_", "-");
  const today = () => DateTime.now().setZone(zone).setLocale(locale).startOf("day");
  const restore = o.initial;
  const chosen = restore?.date && /^\d{4}-\d\d-\d\d$/.test(restore.date)
    ? DateTime.fromISO(restore.date, { zone, locale })
    : today();
  const state: GanttState = {
    date: (chosen.isValid ? chosen : today()).toISODate()!,
    scale: restore?.scale && SCALES.includes(restore.scale) ? restore.scale : root.defaultScale,
    query: typeof restore?.query === "string" ? restore.query.slice(0, 120) : "",
    offset: typeof restore?.offset === "number" && Number.isSafeInteger(restore.offset) && restore.offset >= 0
      ? restore.offset
      : 0,
  };
  let pending: AbortController | undefined,
    timer: ReturnType<typeof setTimeout> | undefined,
    disposed = false,
    previousDomain: string | undefined;
  const element = el("section", undefined, "gantt-view");
  element.setAttribute("aria-label", root.label ?? "Gantt");
  const toolbar = el("div", undefined, "gantt-toolbar");
  const period = el("h2");
  const periodTools = el("div", undefined, "gantt-buttons");
  const safelyReload = () => o.run(reload);
  const changePeriod = (delta: 1 | -1) => {
    state.date = step(state.scale, DateTime.fromISO(state.date, { zone }), delta).toISODate()!;
    state.offset = 0;
    safelyReload();
  };
  for (const [label, delta] of [["Previous period", -1], ["Today", 0], ["Next period", 1]] as const) {
    const b = button(delta ? "" : label, () => {
      if (delta) changePeriod(delta);
      else {
        state.date = today().toISODate()!;
        state.offset = 0;
        safelyReload();
      }
    }, "erp-button");
    if (delta) {
      b.append(icon(delta < 0 ? "chevron-left" : "chevron-right"));
      b.title = label;
      b.setAttribute("aria-label", label);
    }
    periodTools.append(b);
  }
  const date = el("input");
  date.type = "date";
  date.setAttribute("aria-label", "Go to date");
  date.onchange = () => {
    if (DateTime.fromISO(date.value, { zone }).isValid) {
      state.date = date.value;
      state.offset = 0;
      safelyReload();
    }
  };
  periodTools.append(date);
  const modes = el("div", undefined, "gantt-buttons");
  modes.setAttribute("role", "group");
  modes.setAttribute("aria-label", "Time scale");
  const modeButtons = SCALES.map((scale) => {
    const b = button(LABELS[scale], () => {
      state.scale = scale;
      state.offset = 0;
      safelyReload();
    }, "erp-button");
    modes.append(b);
    return b;
  });
  const filter = el("input");
  filter.type = "search";
  filter.maxLength = 120;
  filter.value = state.query;
  filter.placeholder = `Find ${root.groupBy?.label ?? "resource"}…`;
  filter.setAttribute("aria-label", filter.placeholder.replace(/…$/, ""));
  filter.oninput = () => {
    state.query = filter.value.trim();
    state.offset = 0;
    pending?.abort();
    clearTimeout(timer);
    timer = setTimeout(() => {
      if (!disposed) safelyReload();
    }, 220);
  };
  const status = el("p", undefined, "gantt-status");
  status.setAttribute("role", "status");
  const area = el("div", undefined, "gantt-body");
  const pager = el("div", undefined, "gantt-pager");
  const prev = button("Previous page", () => {
    state.offset = Math.max(0, state.offset - GANTT_PAGE_SIZE);
    safelyReload();
  }, "erp-button");
  const next = button("Next page", () => {
    state.offset += GANTT_PAGE_SIZE;
    safelyReload();
  }, "erp-button");
  pager.append(prev, next);
  toolbar.append(periodTools, modes, filter);
  const header = el("div", undefined, "gantt-header");
  header.append(period, el("span", [o.scopeLabel, zone].filter(Boolean).join(" · "), "gantt-zone"));
  element.append(header, toolbar, status, area, pager);

  function draw(page: GanttPage) {
    const { range } = page, from = range.start.setLocale(locale), until = range.end.setLocale(locale);
    const isDate = root.dateStart.kind === "date";
    const frame = el("div", undefined, "gantt-scroll");
    frame.tabIndex = 0;
    frame.setAttribute("role", "region");
    frame.setAttribute("aria-label", "Timeline");
    const table = el("table", undefined, "gantt-table gantt-" + state.scale);
    const heading = table.createTHead().insertRow(), laneTitle = el("th", root.groupBy?.label ?? "Record");
    laneTitle.scope = "col";
    heading.append(laneTitle);
    const trackTitle = el("th");
    trackTitle.scope = "col";
    trackTitle.setAttribute("aria-label", period.textContent ?? "Period");
    const axis = el("div", undefined, "gantt-axis"), width = +until - +from;
    const now = today().toISODate(), isDay = state.scale === "day";
    const ticks: DateTime[] = [];
    for (let d = from; d < until; d = isDay ? d.plus({ hours: 4 }) : d.plus({ days: 1 })) ticks.push(d);
    for (const [i, d] of ticks.entries()) {
      const at = 100 * (+d - +from) / width, stop = ticks[i + 1] ?? until;
      const short = isDay ? d.toFormat("HH:mm") : d.toFormat(state.scale === "week" ? "ccc d" : "d");
      const tick = isDay ? el("span", short) : button(short, () => {
        state.scale = "day";
        state.date = d.toISODate()!;
        state.offset = 0;
        safelyReload();
      }, "gantt-date");
      tick.classList.add("gantt-tick");
      tick.style.insetInlineStart = at + "%";
      tick.style.inlineSize = (100 * (+stop - +d) / width) + "%";
      if (!isDay) {
        tick.title = d.toLocaleString(DateTime.DATE_FULL);
        tick.setAttribute("aria-label", tick.title);
        if (d.toISODate() === now) tick.setAttribute("aria-current", "date");
      }
      axis.append(tick);
    }
    trackTitle.append(axis);
    heading.append(trackTitle);
    const body = table.createTBody();
    const byLane = new Map<string, Bar[]>();
    for (const bar of page.bars) {
      const row = byLane.get(bar.lane) ?? [];
      row.push(bar);
      byLane.set(bar.lane, row);
    }
    for (const lane of page.lanes) {
      const tr = body.insertRow(), th = el("th", lane.label);
      th.scope = "row";
      tr.append(th);
      const track = el("div", undefined, "gantt-track");
      for (const d of ticks.slice(1)) {
        const line = el("i", undefined, "gantt-line");
        line.setAttribute("aria-hidden", "true");
        line.style.insetInlineStart = 100 * (+d - +from) / width + "%";
        track.append(line);
      }
      let tracks = 1;
      const placements = placeBars(byLane.get(lane.key) ?? [], range);
      const details = el("details", undefined, "gantt-records");
      const showDetails = placements.some(({ width }) => width < 8);
      if (showDetails) {
        const count = placements.length;
        const summary = el("summary", `${count} ${count === 1 ? "record" : "records"}`);
        summary.setAttribute("aria-label", `Records for ${lane.label}`);
        details.append(summary);
        th.append(details);
      }
      for (const { bar, track: row, left, width: span } of placements) {
        const start = bar.start.setLocale(locale),
          end = (isDate ? bar.end.minus({ days: 1 }) : bar.end).setLocale(locale);
        const format = isDate ? "d LLL yyyy" : "d LLL yyyy HH:mm";
        const full = `${bar.title} · ${lane.label} · ${start.toFormat(format)} – ${
          end.toFormat(format)
        } (${zone})`;
        if (showDetails) {
          const entry = o.open
            ? button(bar.title, () => o.run(() => o.open!(bar.id)), "gantt-record-link")
            : el("span", bar.title);
          entry.setAttribute("aria-label", full);
          const times = el("small", start.toFormat(format) + " – " + end.toFormat(format));
          const item = el("div", undefined, "gantt-record-time");
          item.append(entry, times);
          details.append(item);
        }
        const pill = o.open
          ? button("", () => o.run(() => o.open!(bar.id)), "gantt-bar")
          : el("span", undefined, "gantt-bar");
        pill.setAttribute("aria-label", full);
        pill.title = full;
        if (bar.color) pill.style.setProperty("--gantt-color", `var(--palette-${bar.color})`);
        pill.style.insetInlineStart = left + "%";
        pill.style.inlineSize = span + "%";
        pill.style.top = (0.3 + 2.65 * row) + "rem";
        pill.append(
          el("strong", bar.title),
          el(
            "small",
            isDate
              ? `${start.toFormat("d LLL")} – ${end.toFormat("d LLL")}`
              : `${start.toFormat("HH:mm")} – ${
                end.toFormat(start.hasSame(end, "day") ? "HH:mm" : "ccc HH:mm")
              }`,
          ),
        );
        track.append(pill);
        tracks = Math.max(tracks, row + 1);
      }
      track.style.minHeight = (2.65 * tracks + 0.6) + "rem";
      tr.insertCell().append(track);
    }
    frame.append(table);
    area.replaceChildren(frame);
  }

  async function reload() {
    if (disposed) return;
    clearTimeout(timer);
    pending?.abort();
    const controller = new AbortController();
    pending = controller;
    const domain = o.domain(), signature = JSON.stringify(domain);
    if (previousDomain !== undefined && previousDomain !== signature) {
      state.offset = 0;
      state.query = "";
      filter.value = "";
    }
    previousDomain = signature;
    filter.hidden = !root.expandGroups || Boolean(domain.length);
    if (filter.hidden) {
      state.query = "";
      filter.value = "";
    }
    date.value = state.date;
    const d = DateTime.fromISO(state.date, { zone, locale });
    period.textContent = state.scale === "day"
      ? d.toLocaleString(DateTime.DATE_FULL)
      : state.scale === "month"
      ? d.toFormat("LLLL yyyy")
      : d.startOf("week").toFormat("d LLL") + " – " + d.endOf("week").toFormat("d LLL yyyy");
    modeButtons.forEach((b, i) => b.setAttribute("aria-pressed", String(SCALES[i] === state.scale)));
    status.textContent = "Loading timeline…";
    area.replaceChildren();
    area.setAttribute("aria-busy", "true");
    pager.hidden = true;
    try {
      const page = await readGantt({ ...o, domain: () => domain }, root, state, zone, controller.signal);
      if (controller.signal.aborted || disposed) return;
      if (!page.lanes.length && state.offset > 0) {
        state.offset = 0;
        await reload();
        return;
      }
      status.textContent = page.lanes.length
        ? (page.bars.length === 0
          ? "No scheduled records"
          : `${page.bars.length} ${page.bars.length === 1 ? "record" : "records"}`) +
          ` · ${page.lanes.length} ${page.lanes.length === 1 ? "row" : "rows"}` +
          (state.offset || page.more ? ` · Page ${1 + Math.floor(state.offset / GANTT_PAGE_SIZE)}` : "")
        : "No scheduled records match this selection.";
      if (page.lanes.length) draw(page);
      pager.hidden = state.offset === 0 && !page.more;
      prev.disabled = state.offset === 0;
      next.disabled = !page.more;
      o.changed?.({ ...state });
    } catch (err) {
      if (controller.signal.aborted || disposed) return;
      status.textContent = errorMessage(err);
      area.replaceChildren(button("Retry", safelyReload, "erp-button"));
    } finally {
      if (!controller.signal.aborted) area.removeAttribute("aria-busy");
    }
  }
  return {
    element,
    reload,
    state: () => ({ ...state }),
    dispose() {
      disposed = true;
      pending?.abort();
      clearTimeout(timer);
      element.remove();
    },
  };
}
