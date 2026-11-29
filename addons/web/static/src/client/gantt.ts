/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
// Native Gantt reads use the action context and the normal web ORM access checks.
// Resources and records are independently bounded. A period is never silently truncated.
import { DateTime } from "luxon";
import { type CalendarRange, computeRange } from "./calendar.js";
import { decodeGroups } from "./list-groups.js";
import { array, type Field, type GanttNode, type GanttScale, integer, object, text } from "./metadata.js";
import { specification } from "./record.js";
import type { GroupableField } from "./search/types.js";
import { ClientError, type RpcClient } from "./transport.js";

export interface GanttState {
  date: string;
  scale: GanttScale;
  offset: number;
  query: string;
}
type GroupValue = string | number | false;
export interface Lane {
  key: string;
  label: string;
  value: GroupValue;
}
export interface Bar {
  id: number;
  title: string;
  lane: string;
  start: DateTime;
  end: DateTime;
  color: number;
}
export interface GanttPage {
  range: CalendarRange;
  lanes: Lane[];
  bars: Bar[];
  more: boolean;
  expandable: boolean;
}
export interface GanttSource {
  rpc: Pick<RpcClient, "call">;
  model: string;
  context: Record<string, unknown>;
  domain: () => unknown[];
}
export const GANTT_PAGE_SIZE = 25;
// One daily record for every lane in a 31-day month fits on one page.
const MAX_BARS = 1000;
const bad = (what: string): never => {
  throw new ClientError("server", "Invalid Gantt " + what + ".");
};
const key = (value: GroupValue) => JSON.stringify(value);
const wire = (day: DateTime, isDate: boolean) =>
  isDate ? day.toISODate()! : day.toUTC().toFormat("yyyy-MM-dd HH:mm:ss");
const id = (value: unknown) => {
  const n = integer(value, "Gantt record ID");
  return n > 0 ? n : bad("record ID");
};

export function ganttRange(root: GanttNode, range: CalendarRange): unknown[] {
  const isDate = root.dateStart.kind === "date";
  // Date periods include the stop date. Datetimes are half-open instants.
  return [[root.dateStart.name, "<", wire(range.end, isDate)], [
    root.dateStop.name,
    isDate ? ">=" : ">",
    wire(range.start, isDate),
  ]];
}

function instant(raw: unknown, isDate: boolean, zone: string): DateTime {
  const value = text(raw, "Gantt date");
  const date = isDate && /^\d{4}-\d\d-\d\d$/.test(value)
    ? DateTime.fromISO(value, { zone })
    : !isDate && /^\d{4}-\d\d-\d\d \d\d:\d\d:\d\d(?:\.\d{1,6})?$/.test(value)
    ? DateTime.fromSQL(value, { zone: "UTC" }).setZone(zone)
    : null;
  return date?.isValid ? date : bad("date or time zone");
}
function groupValue(field: Field, raw: unknown): GroupValue {
  if (raw === false || raw === null) return false;
  if (field.kind === "many2one") {
    return id(Array.isArray(raw) ? raw[0] : typeof raw === "object" ? object(raw)["id"] : raw);
  }
  return text(raw, "Gantt group");
}
function palette(value: GroupValue): number {
  if (value === false) return 0;
  let hash = 0;
  for (const c of String(value)) hash = (Math.imul(hash, 31) + c.codePointAt(0)!) >>> 0;
  return 1 + hash % 11;
}
function bar(root: GanttNode, row: Record<string, unknown>, zone: string): Bar {
  const isDate = root.dateStart.kind === "date", record = id(row["id"]);
  const start = instant(row[root.dateStart.name], isDate, zone),
    stop = instant(row[root.dateStop.name], isDate, zone);
  const end = isDate ? stop.plus({ days: 1 }) : stop;
  if (end <= start) return bad("record duration");
  const title = root.labelField ? row[root.labelField.name] : row["display_name"];
  return {
    id: record,
    title: typeof title === "string" && title.trim()
      ? title
      : text(row["display_name"], "Gantt record label"),
    lane: key(root.groupBy ? groupValue(root.groupBy, row[root.groupBy.name]) : record),
    start,
    end,
    color: root.color ? palette(groupValue(root.color, row[root.color.name])) : 0,
  };
}
function checkedPage(raw: unknown, limit: number): { records: Record<string, unknown>[]; length: number } {
  const result = object(raw), length = integer(result["length"], "Gantt record count");
  const records = array(result["records"], "Gantt records").map((r) => object(r));
  if (records.length > limit || length < records.length || length < 0) return bad("page size");
  return { records, length };
}

export async function readGantt(
  source: GanttSource,
  root: GanttNode,
  state: GanttState,
  zone: string,
  signal: AbortSignal,
): Promise<GanttPage> {
  const range = computeRange(state.scale, DateTime.fromISO(state.date, { zone }), false);
  const base = source.domain(), period = [...base, ...ganttRange(root, range)], group = root.groupBy;
  const expandable = Boolean(root.expandGroups && group?.relation && base.length === 0);
  const call = (model: string, method: string, params: Record<string, unknown>) =>
    source.rpc.call(model, method, { ...params, context: source.context }, { signal });
  const fields = [root.dateStart, root.dateStop, root.groupBy, root.labelField, root.color].filter((
    f,
  ): f is Field => f !== null);
  const spec = { display_name: {}, ...specification(fields) };
  const records = async (domain: unknown[], limit: number, offset = 0) =>
    checkedPage(
      await call(source.model, "web_search_read", {
        domain,
        specification: spec,
        count_limit: offset + limit + 1,
        order: `${root.dateStart.name} asc, id asc`,
        limit,
        offset,
      }),
      limit,
    );
  if (!group) {
    const page = await records(period, GANTT_PAGE_SIZE, state.offset),
      bars = page.records.map((r) => bar(root, r, zone));
    return {
      range,
      bars,
      lanes: bars.map((b) => ({ key: b.lane, value: b.id, label: b.title })),
      more: page.length > state.offset + bars.length,
      expandable: false,
    };
  }
  let lanes: Lane[], more: boolean;
  if (expandable && group.relation) {
    const result = checkedPage(
      await call(group.relation, "web_search_read", {
        domain: state.query ? [["display_name", "ilike", state.query]] : [],
        specification: { display_name: {} },
        order: "id asc",
        limit: GANTT_PAGE_SIZE,
        count_limit: state.offset + GANTT_PAGE_SIZE + 1,
        offset: state.offset,
      }),
      GANTT_PAGE_SIZE,
    );
    lanes = result.records.map((r) => ({
      value: id(r["id"]),
      key: key(id(r["id"])),
      label: text(r["display_name"], "resource label"),
    }));
    more = result.length > state.offset + lanes.length;
    if (!group.required && state.offset === 0 && !state.query) {
      lanes.push({ value: false, key: key(false), label: "Unassigned" });
    }
  } else {
    const result = decodeGroups(
      await call(source.model, "web_read_group", {
        domain: period,
        groupby: [group.name],
        aggregates: ["__count"],
        limit: GANTT_PAGE_SIZE,
        offset: state.offset,
      }),
      group as GroupableField,
      GANTT_PAGE_SIZE,
      { spec: group.name, aggregates: [] },
    );
    lanes = result.groups.map((g) => ({ value: g.value as GroupValue, key: g.key, label: g.label }));
    more = result.length > state.offset + lanes.length;
  }
  if (signal.aborted || !lanes.length) return { range, lanes, bars: [], more, expandable };
  const values = lanes.map((l) => l.value).filter((v) => v !== false);
  const includeEmpty = lanes.some((l) => l.value === false);
  const groupScope: unknown[] = values.length
    ? (includeEmpty
      ? ["|", [group.name, "in", values], [group.name, "=", false]]
      : [[group.name, "in", values]])
    : [[group.name, "=", false]];
  const page = await records([...period, ...groupScope], MAX_BARS + 1);
  if (page.length > MAX_BARS) {
    throw new ClientError(
      "validation",
      `More than ${MAX_BARS} records on this page. Narrow the period or filter the records.`,
    );
  }
  const bars = page.records.map((r) => bar(root, r, zone)), allowed = new Set(lanes.map((l) => l.key));
  if (bars.some((b) => !allowed.has(b.lane))) return bad("record group");
  if (expandable && !bars.some((b) => b.lane === key(false))) lanes = lanes.filter((l) => l.value !== false);
  return { range, lanes, bars, more, expandable };
}

export interface Placement {
  bar: Bar;
  track: number;
  left: number;
  width: number;
}
export type BarTier = "full" | "compact";
export interface DisplayPlacement extends Placement {
  readonly clippedStart: boolean;
  readonly clippedEnd: boolean;
  readonly tier: BarTier;
}
export function placeBars(bars: readonly Bar[], range: CalendarRange): Placement[] {
  const first = range.start.toMillis(), last = range.end.toMillis(), tracks: number[] = [];
  const placed: Placement[] = [];
  for (const bar of [...bars].sort((a, b) => +a.start - +b.start || +b.end - +a.end || a.id - b.id)) {
    const left = Math.max(+bar.start, first), right = Math.min(+bar.end, last);
    if (right <= left) continue;
    let track = tracks.findIndex((end) => end <= left);
    if (track < 0) track = tracks.length;
    tracks[track] = right;
    placed.push({
      bar,
      track,
      left: 100 * (left - first) / (last - first),
      width: 100 * (right - left) / (last - first),
    });
  }
  return placed;
}

/**
 * Visual bar placement for the Gantt grid: preserves proportional positioning for multi-day
 * and long spans while giving sub-day bars a readable minimum footprint (snapping single-day
 * bars to their day slot in month view), clamping within [0%, 100%] so right-edge overnight
 * bars never overflow, and packing tracks against visual spans so bars never overlap visually.
 */
export function placeDisplayBars(
  bars: readonly Bar[],
  range: CalendarRange,
  scale: GanttScale,
): DisplayPlacement[] {
  const first = range.start.toMillis(), last = range.end.toMillis(), total = last - first;
  if (total <= 0) return [];
  const zone = range.start.zone;
  let dayCount = 0;
  if (scale === "month") {
    for (let d = range.start; d < range.end; d = d.plus({ days: 1 })) dayCount++;
  }
  const minSpan = scale === "month"
    ? total / Math.max(1, dayCount)
    : scale === "week"
    ? total * 0.046
    : total * 0.048;
  const fullThreshold = scale === "month" ? 8 : scale === "week" ? 7 : 8;
  const tracks: number[] = [];
  const placed: DisplayPlacement[] = [];
  for (const bar of [...bars].sort((a, b) => +a.start - +b.start || +b.end - +a.end || a.id - b.id)) {
    const rawLeft = Math.max(+bar.start, first), rawRight = Math.min(+bar.end, last);
    if (rawRight <= rawLeft) continue;
    const clippedStart = +bar.start < first;
    const clippedEnd = +bar.end > last;
    let visLeft = rawLeft, visRight = rawRight;
    if (scale === "month") {
      const dayStart = Math.max(first, DateTime.fromMillis(rawLeft, { zone }).startOf("day").toMillis());
      const dayEnd = Math.min(last, DateTime.fromMillis(dayStart, { zone }).plus({ days: 1 }).toMillis());
      if (rawRight <= dayEnd) {
        visLeft = dayStart;
        visRight = dayEnd;
      } else if (visRight - visLeft < minSpan) {
        visRight = Math.min(last, visLeft + minSpan);
        visLeft = Math.max(first, visRight - minSpan);
      }
    } else if (visRight - visLeft < minSpan) {
      visRight = Math.min(last, visLeft + minSpan);
      visLeft = Math.max(first, visRight - minSpan);
    }
    let track = tracks.findIndex((end) => end <= visLeft);
    if (track < 0) track = tracks.length;
    tracks[track] = visRight;
    const left = 100 * (visLeft - first) / total;
    const width = 100 * (visRight - visLeft) / total;
    placed.push({
      bar,
      track,
      left,
      width,
      clippedStart,
      clippedEnd,
      tier: width >= fullThreshold ? "full" : "compact",
    });
  }
  return placed;
}
