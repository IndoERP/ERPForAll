/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { afterEach, expect, test, vi } from "vitest";
import { type ClientActionEnvironment } from "@erpforall/client";
import { RpcClient } from "../../../web/static/src/client/transport.js";
import { MockDeviceBridge } from "../src/devices.js";
import { MemoryPosStorage } from "../src/storage.js";
import { terminal } from "../src/terminal.js";
import {
  JAKARTA_CATALOG_FIXTURE,
  JAKARTA_QUOTE_FIXTURE,
  JAKARTA_RECEIPT_FIXTURE,
  JAKARTA_SUBMIT_FIXTURE,
} from "./fixtures.js";

afterEach(() => {
  document.body.replaceChildren();
});

test("Jakarta end-to-end shift flow: open shift, scan 2x, member + DEMO10, exact cash, double-click guard, print & close", async () => {
  const host = document.createElement("main");
  const controls = document.createElement("div");
  document.body.append(controls, host);

  let sessionState: "scheduled" | "open" | "closed" = "scheduled";
  let submitCalls = 0;
  let lastSubmitKey: string | null = null;
  let closeCalled = false;

  const sessionRow = () => ({
    id: 31,
    name: "JKT-01 Shift Pagi",
    config_id: [7, "Gerai Jakarta"],
    company_id: [10, "PT Nusantara Kopi"],
    cashier_id: [5, "Rina Wijaya"],
    currency_id: [12, "IDR"],
    state: sessionState,
    starts_at: "2026-11-29 08:00:00",
    ends_at: "2026-11-29 17:00:00",
    opening_cash: "200000",
    counted_cash: sessionState === "closed" ? "290000" : "0",
    expected_cash: sessionState === "closed" ? "290000" : "0",
    cash_difference: "0",
    sales: submitCalls > 0 ? "90000" : "0",
    refunds: "0",
    closing_note: "",
    move_id: sessionState === "closed" ? [500, "GPOS/2026/0001"] : null,
  });

  const fetcher = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const path = String(input);
    const body = JSON.parse(String(init?.body ?? "{}")) as Record<string, unknown>;
    const ok = (data: unknown) => new Response(JSON.stringify(data), { headers: { "Content-Type": "application/json" } });

    if (path.endsWith("/pos.config/search_read")) {
      return ok([{
        id: 7, name: "Gerai Jakarta", code: "JKT-01",
        company_id: [10, "PT Nusantara Kopi"], currency_id: [12, "IDR"],
        membership_program_id: [2, "Sahabat Kopi"], cash_tolerance: "1000",
        shift_status: "Scheduled", shift_cashier_id: [5, "Rina Wijaya"],
        shift_sales: "0", shift_refunds: "0", last_variance: "0",
      }]);
    }
    if (path.endsWith("/pos.session/search_read")) return ok([sessionRow()]);
    if (path.endsWith("/pos.session/read")) return ok([sessionRow()]);
    if (path.endsWith("/pos.session/action_open")) { sessionState = "open"; return ok(null); }
    if (path.endsWith("/res.currency/read")) return ok([{ id: 12, symbol: "Rp", position: "before" }]);
    if (path.endsWith("/membership.program/read")) return ok([{ id: 2, earn_step: "10000", point_value: "100" }]);
    if (path.endsWith("/pos.session/catalog_v1")) return ok(JAKARTA_CATALOG_FIXTURE);
    if (path.endsWith("/pos.session/quote_v1")) return ok(JAKARTA_QUOTE_FIXTURE);
    if (path.endsWith("/membership.card/search_read")) {
      return ok([{ id: 12, name: "SAHABAT-0001", phone: "08123456789", partner_id: [101, "Budi Santoso"], program_id: [2, "Sahabat Kopi"], balance: "10", active: true }]);
    }
    if (path.endsWith("/pos.session/submit_v1")) {
      submitCalls++;
      lastSubmitKey = new Headers(init?.headers).get("idempotency-key");
      return ok(JAKARTA_SUBMIT_FIXTURE);
    }
    if (path.endsWith("/pos.order/receipt_v1")) return ok(JAKARTA_RECEIPT_FIXTURE);
    if (path.endsWith("/pos.cash.event/search_read")) return ok([]);
    if (path.endsWith("/pos.session/close_v1")) {
      expect(body["counted"]).toBe("290000");
      sessionState = "closed";
      closeCalled = true;
      return ok(null);
    }
    throw new Error(`Unhandled RPC ${path}`);
  });

  const rpc = new RpcClient(fetcher, () => {});
  const tasks: Promise<unknown>[] = [];
  const env = {
    host,
    panel: document.createElement("div"),
    controls,
    rpc,
    companies: [{ id: 10, name: "PT Nusantara Kopi" }],
    userId: 5,
    currentCompanyId: 10,
    editorLocale: { lang: "en_US", tz: "Asia/Jakarta" },
    action: {
      id: 1,
      name: "POS Terminal",
      tag: "point_of_sale.terminal",
      params: { can_returns: true, can_manager: true, can_member_service: false, restaurant_installed: false },
    },
    restored: null,
    run: (job: () => Promise<void>) => { tasks.push(job()); },
    notice: vi.fn(),
    open: vi.fn(async () => {}),
    openAction: vi.fn(async () => {}),
  } as unknown as ClientActionEnvironment;

  const storage = new MemoryPosStorage(true);
  const bridge = new MockDeviceBridge();
  const handle = await terminal(env, { storage, bridge, initialOnline: true });

  const flush = async () => {
    await Promise.all(tasks.splice(0, tasks.length));
    await new Promise(r => setTimeout(r, 150));
    await Promise.all(tasks.splice(0, tasks.length));
  };
  const findBtn = (label: string) => {
    const b = [...host.querySelectorAll("button")].find(btn => btn.textContent?.includes(label));
    expect(b, `button "${label}"`).toBeDefined();
    return b!;
  };

  // 1. Open scheduled Jakarta shift
  expect(host.textContent).toContain("Gerai Jakarta");
  findBtn("Open Shift").click();
  await flush();
  expect(sessionState).toBe("open");

  // 2. Scan barcode 8990000000018 twice via bridge (2 × Kelas Seduh Kopi)
  bridge.emitScan({ device_id: "usb-1", scan_event_id: "s1", value: "8990000000018" });
  bridge.emitScan({ device_id: "usb-1", scan_event_id: "s1", value: "8990000000018" }); // duplicate frame ignored
  bridge.emitScan({ device_id: "usb-1", scan_event_id: "s2", value: "8990000000018" }); // 2nd physical scan
  await flush();
  expect(host.textContent).toContain("Kelas Seduh Kopi");
  expect(host.textContent).toContain("Rp90,000");

  // 3. Apply promo code DEMO10 & attach member SAHABAT-0001
  const promoInput = host.querySelector<HTMLInputElement>('input[placeholder="Promo code"]')!;
  promoInput.value = "DEMO10";
  findBtn("Apply").click();
  await flush();

  const memberInput = host.querySelector<HTMLInputElement>('input[placeholder*="member"]')!;
  memberInput.value = "SAHABAT-0001";
  findBtn("Member").click();
  await flush();
  expect(host.textContent).toContain("********0001");

  // 4. Proceed to Pay -> Add Tender -> Double-click Receive (submits exactly ONCE with Idempotency-Key)
  findBtn("Pay Rp90,000").click();
  await flush();
  findBtn("Add Tender").click();
  await flush();
  const recv = findBtn("Receive Rp90,000");
  recv.click();
  recv.click(); // rapid double-click blocked
  await flush();
  expect(submitCalls).toBe(1);
  expect(lastSubmitKey).toMatch(/^[0-9a-f-]{36}$/);
  expect(host.textContent).toContain("POS/10/31/reg-jkt-6c425ac0");

  // 5. Print & Reprint (DUPLICATE)
  findBtn("Print").click();
  await flush();
  findBtn("Reprint").click();
  await flush();
  expect(bridge.executedJobs).toHaveLength(2);
  expect(bridge.executedJobs[0]!.copy_status).toBe("original");
  expect(bridge.executedJobs[1]!.copy_status).toBe("duplicate");
  expect(bridge.executedJobs[1]!.open_drawer).toBe(false);

  // 6. Close shift with Rp290.000
  findBtn("Cash & Close").click();
  await flush();
  const countedInput = host.querySelector<HTMLInputElement>('input[placeholder="Counted cash"]')!;
  countedInput.value = "290000";
  countedInput.dispatchEvent(new Event("input"));
  const closeBtns = [...host.querySelectorAll("button")].filter(b => b.textContent?.trim() === "Close Shift");
  closeBtns.at(-1)!.click();
  await flush();
  expect(closeCalled).toBe(true);
  expect(host.textContent).toContain("View Closing Journal");

  // 7. captureState <= 16 KiB and dispose cleans DOM cleanly
  const snap = JSON.stringify(handle.captureState?.());
  expect(snap.length).toBeLessThan(16 * 1024);
  handle.dispose();
  expect(host.children.length).toBe(0);
});
