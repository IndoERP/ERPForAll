/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { afterEach, expect, test, vi } from "vitest";
import type { ClientActionEnvironment } from "@erpforall/client";
import { shiftRoster } from "../src/shift-roster.js";

const employees = [{ id: 4, name: "Laras", department_id: [2, "Warehouse"] }];
const overnight = {
  id: 21,
  name: "Night watch",
  employee_id: [4, "Laras"],
  start_at: "2026-11-26 15:00:00",
  end_at: "2026-11-26 23:00:00",
};
function setup(manage = false, zone = "Asia/Jakarta", date = "2026-11-26", scale = "week") {
  const host = document.createElement("div"),
    controls = document.createElement("div");
  const call = vi.fn(
    async (model: string, _method: string, _args: any, _opts: unknown): Promise<unknown> =>
      model === "hr.employee" ? employees : [overnight],
  );
  let job: Promise<void> = Promise.resolve();
  const openAction = vi.fn(),
    open = vi.fn();
  const env = {
    host,
    controls,
    companies: [{ id: 3, name: "Niaga" }],
    currentCompanyId: 3,
    rpc: { call },
    editorLocale: { lang: "en_US", tz: zone },
    action: { params: { can_manage: manage } },
    restored: { date, scale },
    run: (fn: () => Promise<void>) => {
      job = fn();
    },
    open,
    openAction,
  } as unknown as ClientActionEnvironment;
  const click = async (target: HTMLElement) => {
    target.click();
    await job;
  };
  return { env, host, controls, call, open, openAction, click, ready: () => job };
}
afterEach(() => vi.useRealTimers());

test("the week reads only visible employees in the selected company and splits overnight work across local days", async () => {
  const a = setup();
  const handle = await shiftRoster(a.env);
  const query = a.call.mock.calls[1]![2];
  expect(query.domain).toEqual([
    ["company_id", "=", 3],
    ["employee_id", "in", [4]],
    ["start_at", "<", "2026-11-29 17:00:00"],
    ["end_at", ">", "2026-11-22 17:00:00"],
  ]);
  expect(query.context.allowed_company_ids).toEqual([3]);
  expect(a.controls.textContent).not.toContain("New shift");
  const shifts = Array.from(a.host.querySelectorAll<HTMLButtonElement>(".hr-roster-shift"));
  expect(shifts.map((b) => b.textContent)).toEqual(["22:00 – ↦Night watch", "↤ – 06:00Night watch"]);
  await a.click(shifts[0]!);
  expect(a.open).toHaveBeenCalledWith(
    expect.objectContaining({ res_model: "hr.employee.shift", res_id: 21 }),
  );
  expect(handle.captureState?.()).toMatchObject({ date: "2026-11-26", scale: "week" });
  handle.dispose();
  expect(a.controls.childElementCount).toBe(0);
});

test("daily bars use actual elapsed time on a 23-hour day and officer can open the native draft", async () => {
  const a = setup(true, "America/New_York", "2026-03-08", "day");
  a.call
    .mockResolvedValueOnce(employees)
    .mockResolvedValueOnce([
      { ...overnight, start_at: "2026-03-08 06:00:00", end_at: "2026-03-08 09:00:00" },
    ]);
  await shiftRoster(a.env);
  expect(a.call.mock.calls[1]![2].domain).toContainEqual(["start_at", "<", "2026-03-09 04:00:00"]);
  const bar = a.host.querySelector<HTMLButtonElement>(".hr-roster-shift")!;
  expect(bar.textContent).toContain("01:00 – 05:00");
  expect(parseFloat(bar.style.inlineSize)).toBeCloseTo(300 / 23);
  await a.click(
    Array.from(a.controls.querySelectorAll("button")).find((b) => b.textContent === "New shift")!,
  );
  expect(a.openAction).toHaveBeenCalledWith(
    expect.objectContaining({
      xmlId: "hr.shift_window",
      viewMode: "form",
      context: { default_start_at: "2026-03-08 12:00:00", default_end_at: "2026-03-08 20:00:00" },
    }),
  );
});

test("employee pagination never requests shifts for rows outside the visible page", async () => {
  const a = setup();
  a.call
    .mockResolvedValueOnce(
      Array.from({ length: 26 }, (_, i) => ({ id: i + 1, name: "Staff " + i, department_id: false })),
    )
    .mockResolvedValueOnce([]);
  await shiftRoster(a.env);
  expect(a.call.mock.calls[1]![2].domain[1][2]).toHaveLength(25);
  expect(a.host.textContent).toContain("No shifts scheduled");
  const next = Array.from(a.host.querySelectorAll("button")).find((b) => b.textContent === "Next employees")!;
  await a.click(next);
  expect(a.call.mock.calls[2]![2].offset).toBe(25);
});

test("a slower response cannot replace a newer date, and failure leaves a retry", async () => {
  const a = setup();
  await shiftRoster(a.env);
  let finish!: (value: unknown) => void;
  a.call.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  const next = a.host.querySelector<HTMLButtonElement>('[aria-label="Next period"]')!;
  next.click();
  a.call.mockRejectedValueOnce(new Error("Schedule unavailable"));
  await a.click(next);
  finish(employees);
  await Promise.resolve();
  expect(a.host.textContent).toContain("Schedule unavailable");
  expect(a.host.textContent).not.toContain("Night watch");
  expect(a.host.textContent).toContain("Retry");
});
