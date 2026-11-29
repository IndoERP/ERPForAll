/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { expect, test, vi } from "vitest";
import { DateTime } from "luxon";
import { describeViews, type GanttNode } from "../src/client/metadata.js";
import { ganttRange, type GanttSource, type GanttState, placeBars, placeDisplayBars, readGantt } from "../src/client/gantt.js";
import { mountGantt } from "../src/client/gantt-view.js";

const model = "construction.task", ref = (name: string) => ({ model, name });
const col = (type: string, label: string, extra: Record<string, unknown> = {}) => ({
  type,
  label,
  required: false,
  readonly: false,
  relation: null,
  relation_field: null,
  selection: null,
  ...extra,
});
function describe(extra: Record<string, unknown> = {}, type = "datetime") {
  const node = Object.fromEntries(
    Object.entries({
      kind: "gantt",
      date_start: ref("begins"),
      date_stop: ref("ends"),
      group_by: ref("asset_id"),
      default_scale: "week",
      expand_groups: true,
      create: false,
      label_field: ref("title"),
      color: ref("status"),
      ...extra,
    }).filter(([, v]) => v !== undefined),
  );
  return describeViews(
    {
      wire_major: 1,
      registry_version: "r",
      description_version: "d",
      model,
      fields: {
        [model]: {
          begins: col(type, "Start"),
          ends: col(type, "End"),
          title: col("char", "Task"),
          asset_id: col("many2one", "Machine", { relation: "plant.machine", required: true }),
          status: col("selection", "State", { selection: [["work", "In progress"]] }),
        },
      },
      notices: [],
      views: [{
        identity: { kind: "stored", id: 44 },
        type: "gantt",
        renderer: "web.gantt",
        schema_major: 1,
        root: 0,
        nodes: [node],
      }],
    },
    model,
    "r",
  ).views.get("gantt")!;
}
const initial: GanttState = { date: "2026-03-08", scale: "day", offset: 0, query: "" };
const root = (extra: Record<string, unknown> = {}, type = "datetime") =>
  describe(extra, type).nodes[0] as GanttNode;
const row = {
  id: 13,
  display_name: "Job 13",
  title: "Inspect motor",
  asset_id: { id: 21, display_name: "Lift A" },
  status: "work",
  begins: "2026-03-08 06:00:00",
  ends: "2026-03-08 09:00:00",
};
function source(responses: unknown[], domain: unknown[] = []) {
  const call = vi.fn<GanttSource["rpc"]["call"]>(async () => responses.shift());
  return { model, rpc: { call }, domain: () => domain, context: { allowed_company_ids: [2] } };
}
const rows = (...records: unknown[]) => ({ records, length: records.length });
const assets = rows({ id: 21, display_name: "Lift A" }, { id: 22, display_name: "Lift B" });

test("decodes Gantt roots with authorized model-field references only", () => {
  expect(describe().canCreate).toBe(false);
  expect(describe({ create: true }).canCreate).toBe(true);
  expect(describe().fields.map((f) => f.name)).toEqual(["begins", "ends", "asset_id", "title", "status"]);
  for (
    const extra of [
      { bogus: 1 },
      { date_start: { model: "private.model", name: "begins" } },
      { date_stop: ref("begins") },
      { group_by: ref("status") },
      { label_field: ref("ends") },
      { default_scale: "year" },
    ]
  ) expect(() => describe(extra)).toThrow();
});
test("expanded resource page stays bounded, scoped and timezone-correct; elapsed hours handle DST", async () => {
  const env = source([assets, rows(row)]);
  const data = await readGantt(env, root(), initial, "America/New_York", new AbortController().signal);
  expect(env.rpc.call.mock.calls[0]?.slice(0, 3)).toMatchObject(["plant.machine", "web_search_read", {
    limit: 25,
    context: { allowed_company_ids: [2] },
  }]);
  const req = env.rpc.call.mock.calls[1]![2];
  expect(req["domain"]).toEqual([
    ["begins", "<", "2026-03-09 04:00:00"],
    ["ends", ">", "2026-03-08 05:00:00"],
    ["asset_id", "in", [21, 22]],
  ]);
  expect(req["limit"]).toBe(1001);
  expect(data.lanes.map((l) => l.label)).toEqual(["Lift A", "Lift B"]);
  expect(data.bars[0]?.start.hour).toBe(1);
  const [pos] = placeBars(data.bars, data.range);
  expect(pos!.width).toBeCloseTo(300 / 23);
  expect(pos!.left).toBeCloseTo(100 / 23);
});
test("a filtered Gantt reads matching groups without probing a related model", async () => {
  const env = source([{
    groups: [{ asset_id: [21, "Lift A"], __count: 1, __extra_domain: [["asset_id", "=", 21]] }],
    length: 26,
  }, rows(row)], [["status", "=", "work"]]);
  const data = await readGantt(env, root(), initial, "UTC", new AbortController().signal);
  expect(env.rpc.call.mock.calls.map(([m, method]) => [m, method])).toEqual([[model, "web_read_group"], [
    model,
    "web_search_read",
  ]]);
  for (const args of env.rpc.call.mock.calls) {
    expect(args[2]["domain"]).toContainEqual(["status", "=", "work"]);
  }
  expect(data.more).toBe(true);
  expect(data.lanes[0]!.label).toBe("Lift A");
});
test("same-day date intervals are inclusive and an ungrouped month pages records", async () => {
  const r = root({ group_by: undefined, expand_groups: false }, "date"),
    env = source([rows({ ...row, begins: "2026-03-11", ends: "2026-03-11" })]);
  const data = await readGantt(
    env,
    r,
    { ...initial, scale: "month" },
    "Asia/Jakarta",
    new AbortController().signal,
  );
  expect(ganttRange(r, data.range)).toEqual([["begins", "<", "2026-04-01"], ["ends", ">=", "2026-03-01"]]);
  expect(data.bars[0]!.end.toISODate()).toBe("2026-03-12");
  expect(data.lanes[0]!.label).toBe("Inspect motor");
  expect(env.rpc.call).toHaveBeenCalledTimes(1);
});

test("blank text and unset grouped values retain their distinct ERP identities", async () => {
  const r = root({ group_by: ref("title"), expand_groups: false });
  const env = source([{
    groups: ["", false].map((value) => ({
      title: value,
      __count: 1,
      __extra_domain: [["title", "=", value]],
    })),
    length: 2,
  }, rows({ ...row, title: "" }, { ...row, id: 14, title: false })]);
  const data = await readGantt(env, r, initial, "UTC", new AbortController().signal);
  expect(data.lanes.map((l) => l.value)).toEqual(["", false]);
  expect(data.bars.map((b) => b.lane)).toEqual(data.lanes.map((l) => l.key));
});
test("overlaps use distinct tracks, intervals clip to the visible range, and touching bars reuse a track", () => {
  const from = DateTime.fromISO("2026-03-08", { zone: "utc" });
  const range = { start: from, end: from.plus({ days: 1 }) };
  const b = (id: number, start: number, end: number) => ({
    id,
    title: "x",
    lane: "x",
    color: 0,
    start: from.plus({ hours: start }),
    end: from.plus({ hours: end }),
  });
  const p = placeBars([b(4, 24, 26), b(3, 3, 30), b(2, 1, 3), b(1, -2, 5)], range);
  expect(p.map((v) => [v.bar.id, v.track])).toEqual([[1, 0], [2, 1], [3, 1]]);
  expect(p[0]!.left).toBe(0);
  expect(p[2]!.left + p[2]!.width).toBeCloseTo(100);
});
test("native bar opens its record, narrow scope offers retry, delayed reads cannot replace newer state", async () => {
  const env = source([assets, rows(row)]), open = vi.fn(async () => {}), changed = vi.fn();
  const handle = mountGantt({
    ...env,
    view: describe(),
    locale: { lang: "en_US", tz: "America/New_York", date_format: "", time_format: "" },
    initial,
    open,
    changed,
    run: (job) => void job(),
  });
  await handle.reload();
  const bar = handle.element.querySelector<HTMLButtonElement>(".gantt-bar")!;
  expect(bar.getAttribute("aria-label")).toContain("Lift A");
  bar.click();
  expect(open).toHaveBeenCalledWith(13);
  let release!: (v: unknown) => void;
  env.rpc.call.mockImplementationOnce(() =>
    new Promise((resolve) => {
      release = resolve;
    })
  );
  const first = handle.reload();
  env.rpc.call.mockResolvedValueOnce(assets).mockResolvedValueOnce({ records: [row], length: 1200 });
  await handle.reload();
  expect(handle.element.textContent).toContain("Narrow the period");
  release(assets);
  await first;
  expect(handle.element.querySelector(".gantt-bar")).toBeNull();
  expect(handle.element.textContent).toContain("Retry");
  handle.dispose();
});

test("resource search pages the authorized related model and scopes bars to that resource page", async () => {
  const env = source([{ records: [{ id: 22, display_name: "Lift B" }], length: 26 }, rows()]);
  const data = await readGantt(
    env,
    root(),
    { ...initial, offset: 25, query: "Lift" },
    "UTC",
    new AbortController().signal,
  );
  expect(env.rpc.call.mock.calls[0]![2]).toMatchObject({
    domain: [["display_name", "ilike", "Lift"]],
    offset: 25,
    limit: 25,
    count_limit: 51,
  });
  expect(env.rpc.call.mock.calls[1]![2]["domain"]).toContainEqual(["asset_id", "in", [22]]);
  expect(data.more).toBe(false);
  expect(data.lanes.map((l) => l.label)).toEqual(["Lift B"]);
});

test("grouped lanes expand into 1:1 aligned sub-rows with readable details and native open action", async () => {
  const env = source([assets, rows(row)]), open = vi.fn(async () => {});
  const handle = mountGantt({
    ...env,
    view: describe(),
    locale: { lang: "en_US", tz: "UTC", date_format: "", time_format: "" },
    initial: { ...initial, scale: "month" },
    open,
    run: (job) => void job(),
  });
  await handle.reload();
  const toggle = handle.element.querySelector<HTMLButtonElement>(".gantt-expand-btn")!;
  expect(toggle.getAttribute("aria-label")).toBe("Records for Lift A");
  expect(toggle.getAttribute("aria-expanded")).toBe("false");
  const subrow = handle.element.querySelector<HTMLTableRowElement>(".gantt-subrow")!;
  expect(subrow.hidden).toBe(true);
  // Click expand -> reveals aligned sub-row with title, time, open button, and single bar
  toggle.click();
  expect(toggle.getAttribute("aria-expanded")).toBe("true");
  expect(subrow.hidden).toBe(false);
  expect(subrow.textContent).toContain("Inspect motor");
  expect(subrow.textContent).toContain("06:00");
  expect(subrow.querySelectorAll(".gantt-bar")).toHaveLength(1);
  subrow.querySelector<HTMLButtonElement>(".gantt-record-link")!.click();
  expect(open).toHaveBeenCalledWith(13);
  // Empty lane (Lift B) has no expand toggle or sub-rows
  expect(handle.element.querySelectorAll(".gantt-expand-btn")).toHaveLength(1);
  expect(handle.element.querySelectorAll(".gantt-lane-row.is-empty")).toHaveLength(1);
  handle.dispose();
});

test("placeDisplayBars snaps sub-day month bars cleanly, stacks same-day shifts, and clamps edge bars", () => {
  const start = DateTime.fromISO("2026-11-01", { zone: "utc" });
  const range = { start, end: start.plus({ months: 1 }) };
  const make = (id: number, s: string, e: string) => ({
    id,
    title: `Shift ${id}`,
    lane: "1",
    color: 1,
    start: DateTime.fromISO(s, { zone: "utc" }),
    end: DateTime.fromISO(e, { zone: "utc" }),
  });
  const bars = [
    make(1, "2026-11-23T01:00:00", "2026-11-23T09:00:00"),
    make(2, "2026-11-23T14:00:00", "2026-11-23T22:00:00"),
    make(3, "2026-11-30T23:00:00", "2026-12-01T07:00:00"),
    make(4, "2026-11-10T00:00:00", "2026-11-15T00:00:00"),
  ];
  const placed = placeDisplayBars(bars, range, "month");
  const byId = new Map(placed.map((p) => [p.bar.id, p]));
  // Multi-day bar (5 days) uses full tier
  expect(byId.get(4)!.tier).toBe("full");
  expect(byId.get(4)!.width).toBeCloseTo(500 / 30);
  // Two shifts on Nov 23 snap to Day 23 and stack onto tracks 0 and 1 without visual overlap
  expect(byId.get(1)!.tier).toBe("compact");
  expect(byId.get(1)!.width).toBeCloseTo(100 / 30);
  expect(byId.get(1)!.track).toBe(0);
  expect(byId.get(2)!.track).toBe(1);
  // Right-edge overnight bar on Nov 30 stays strictly within 100% and marks clippedEnd
  const edge = byId.get(3)!;
  expect(edge.clippedEnd).toBe(true);
  expect(edge.left + edge.width).toBeLessThanOrEqual(100.0001);
  expect(edge.width).toBeCloseTo(100 / 30);
});

test("day scale renders 12 left-aligned two-hour ticks, month marks weekends, and expand-all toggles all lanes", async () => {
  const twoBars = [
    row,
    { ...row, id: 14, title: "Service lift B", asset_id: { id: 22, display_name: "Lift B" } },
  ];
  const env = source([assets, rows(...twoBars), assets, rows(...twoBars)]);
  const handle = mountGantt({
    ...env,
    view: describe(),
    locale: { lang: "en_US", tz: "UTC", date_format: "", time_format: "" },
    initial: { ...initial, scale: "day" },
    run: (job) => void job(),
  });
  await handle.reload();
  const hourTicks = handle.element.querySelectorAll(".gantt-tick-hour");
  expect(hourTicks).toHaveLength(12);
  expect(hourTicks[0]!.textContent).toBe("00:00");
  expect(hourTicks[1]!.textContent).toBe("02:00");

  // Expand all / Collapse all toggles both lanes
  const expandAll = handle.element.querySelector<HTMLButtonElement>(".gantt-expand-all")!;
  expect(expandAll.hidden).toBe(false);
  expandAll.click();
  expect([...handle.element.querySelectorAll<HTMLTableRowElement>(".gantt-subrow")].every((r) => !r.hidden)).toBe(true);
  expect(expandAll.getAttribute("aria-pressed")).toBe("true");
  expandAll.click();
  expect([...handle.element.querySelectorAll<HTMLTableRowElement>(".gantt-subrow")].every((r) => r.hidden)).toBe(true);

  // Switch to Month: weekend columns and weekday headers render
  const monthBtn = [...handle.element.querySelectorAll<HTMLButtonElement>(".gantt-scale-btn")]
    .find((b) => b.textContent === "Month")!;
  monthBtn.click();
  await vi.waitFor(() => expect(handle.element.querySelectorAll(".gantt-tick-month").length).toBe(31));
  expect(handle.element.querySelectorAll(".gantt-col-weekend").length).toBeGreaterThan(0);
  // Compact datetime bar in Month renders concise hour range without truncation
  expect(handle.element.querySelector(".gantt-bar-compact-text")?.textContent).toBe("06–09");
  handle.dispose();
});

test("ungrouped Gantt renders 1:1 rows without expand buttons or sub-rows", async () => {
  const r = describe({ group_by: undefined, expand_groups: false }, "date");
  const env = source([rows({ ...row, begins: "2026-03-11", ends: "2026-03-14" })]);
  const handle = mountGantt({
    ...env,
    view: r,
    locale: { lang: "en_US", tz: "UTC", date_format: "", time_format: "" },
    initial: { ...initial, scale: "month" },
    open: vi.fn(async () => {}),
    run: (job) => void job(),
  });
  await handle.reload();
  expect(handle.element.querySelector(".gantt-expand-btn")).toBeNull();
  expect(handle.element.querySelector(".gantt-subrow")).toBeNull();
  expect(handle.element.querySelector<HTMLButtonElement>(".gantt-expand-all")!.hidden).toBe(true);
  expect(handle.element.querySelector(".gantt-bar")?.getAttribute("data-tier")).toBe("full");
  handle.dispose();
});
