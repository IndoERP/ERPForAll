/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { afterEach, expect, test, vi } from "vitest";
import { type ClientActionEnvironment } from "@erpforall/client";
import { RpcClient } from "../../../web/static/src/client/transport.js";
import { MockDeviceBridge } from "../../../point_of_sale/static/src/devices.js";
import {
  JAKARTA_CATALOG_FIXTURE,
  JAKARTA_RECEIPT_FIXTURE,
  RESTAURANT_CHECKOUT_FIXTURE,
  RESTAURANT_QUOTE_BILLS_FIXTURE,
} from "../../../point_of_sale/static/tests/fixtures.js";
import { restaurantTerminal } from "../src/terminal.js";

afterEach(() => {
  document.body.replaceChildren();
});

test.each(["IDR", "USD"])("Restaurant %s full lifecycle: table open, revision conflict recovery, send course, KDS ready/served, split bills & checkout", async (currency) => {
  const host = document.createElement("main");
  const controls = document.createElement("div");
  document.body.append(controls, host);

  let checkRev = 1;
  let addAttempts = 0;
  let ticketState: "sent" | "ready" | "served" = "sent";
  const lines: Record<string, unknown>[] = [];
  let tickets: Record<string, unknown>[] = [];
  let checkState: "open" | "paid" | "closed" = "open";

  const checkRow = () => ({
    id: 40,
    name: "Meja 01",
    session_id: [31, "JKT-01 Shift Pagi"],
    config_id: [7, "Gerai Jakarta"],
    table_id: [10, "Meja 01"],
    service_mode: "dine_in",
    guests: 2,
    revision: checkRev,
    state: checkState,
    order_id: checkState === "open" ? null : [92, "POS/10/31/restaurant-40"],
    create_date: "2026-11-29 12:00:00",
  });

  const fetcher = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const path = String(input);
    const body = JSON.parse(String(init?.body ?? "{}")) as Record<string, unknown>;
    const ok = (data: unknown) => new Response(JSON.stringify(data), { headers: { "Content-Type": "application/json" } });

    if (path.endsWith("/pos.config/search_read")) {
      return ok([{
        id: 7, name: "Gerai Jakarta", code: "JKT-01",
        company_id: [10, "PT Nusantara Kopi"], currency_id: [12, currency],
        membership_program_id: null, cash_tolerance: "1000",
        shift_status: "Open", shift_cashier_id: [5, "Rina Wijaya"],
        shift_sales: "0", shift_refunds: "0", last_variance: "0",
      }]);
    }
    if (path.endsWith("/pos.session/search_read")) {
      return ok([{
        id: 31, name: "JKT-01 Shift Pagi", config_id: [7, "Gerai Jakarta"],
        company_id: [10, "PT Nusantara Kopi"], cashier_id: [5, "Rina Wijaya"],
        currency_id: [12, currency], state: "open",
        starts_at: "2026-11-29 08:00:00", ends_at: "2026-11-29 17:00:00",
        opening_cash: "200000", counted_cash: "0", expected_cash: "0",
        cash_difference: "0", sales: "0", refunds: "0", closing_note: "", move_id: null,
      }]);
    }
    if (path.endsWith("/res.currency/read")) return ok([{ symbol: currency === "USD" ? "$" : "Rp", position: "before" }]);
    if (path.endsWith("/pos.session/catalog_v1")) return ok(JAKARTA_CATALOG_FIXTURE);
    if (path.endsWith("/pos.restaurant.floor/search_read")) {
      return ok([{ id: 1, name: "Ruang Makan", config_id: [7, "Gerai Jakarta"], sequence: 10 }]);
    }
    if (path.endsWith("/pos.restaurant.table/search_read")) {
      return ok([
        { id: 10, name: "Meja 01", floor_id: [1, "Ruang Makan"], seats: 4 },
        { id: 11, name: "Meja 02", floor_id: [1, "Ruang Makan"], seats: 6 },
      ]);
    }
    if (path.endsWith("/pos.restaurant.station/search_read")) {
      return ok([{ id: 1, name: "Dapur Utama", config_id: [7, "Gerai Jakarta"] }]);
    }
    if (path.endsWith("/pos.restaurant.check/search_read")) {
      return ok(lines.length > 0 || checkRev > 1 ? [checkRow()] : []);
    }
    if (path.endsWith("/pos.restaurant.check/read")) return ok([checkRow()]);
    if (path.endsWith("/pos.session/open_check_v1")) {
      checkRev = 1;
      return ok({ check_id: 40, revision: 1 });
    }
    if (path.endsWith("/pos.restaurant.line/search_read")) return ok(lines);
    if (path.endsWith("/pos.restaurant.line/read")) return ok([{ id: 41, check_id: [40, "Meja 01"] }]);
    if (path.endsWith("/pos.restaurant.ticket/search_read")) return ok(tickets);

    if (path.endsWith("/pos.restaurant.check/add_item_v1")) {
      addAttempts++;
      if (addAttempts === 1) {
        // Simulate another waiter modifying the table first (revision bumped to 2)
        checkRev = 2;
        return new Response(
          JSON.stringify({ name: "Conflict", message: "The restaurant check was changed. Reload the check before retrying." }),
          { status: 409, headers: { "Content-Type": "application/json" } },
        );
      }
      expect(body["expected_revision"]).toBe(2);
      checkRev = 3;
      lines.push({
        id: 41,
        check_id: [40, "Meja 01"],
        product_id: [47, "Kelas Seduh Kopi"],
        station_id: [1, "Dapur Utama"],
        course: 1,
        qty: "2",
        note: "Less ice",
      });
      return ok({ line_id: 41, revision: 3 });
    }

    if (path.endsWith("/pos.restaurant.check/send_course_v1")) {
      checkRev = 4;
      tickets = [{
        id: 701,
        line_id: [41, "Kelas Seduh Kopi"],
        station_id: [1, "Dapur Utama"],
        course: 1,
        qty: "2",
        cancelled_qty: "0",
        note: "Less ice",
        state: ticketState,
        create_date: "2026-11-29 12:05:00",
      }];
      return ok({ revision: 4, ticket_ids: [701] });
    }

    if (path.endsWith("/pos.restaurant.check/update_ticket_v1")) {
      checkRev++;
      ticketState = body["state"] as "ready" | "served";
      tickets[0]!["state"] = ticketState;
      return ok(checkRev);
    }

    if (path.endsWith("/pos.restaurant.check/quote_bills_v1")) {
      return ok({ ...RESTAURANT_QUOTE_BILLS_FIXTURE, revision: checkRev });
    }
    if (path.endsWith("/pos.restaurant.check/checkout_v1")) {
      checkState = "closed";
      checkRev++;
      return ok(RESTAURANT_CHECKOUT_FIXTURE);
    }
    if (path.endsWith("/pos.order/receipt_v1")) return ok(JAKARTA_RECEIPT_FIXTURE);

    throw new Error(`Unhandled Restaurant RPC ${path}`);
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
    action: { id: 2, name: "Restaurant & Kitchen", tag: "pos_restaurant.terminal", params: {} },
    restored: null,
    run: (job: () => Promise<void>) => { tasks.push(job()); },
    notice: vi.fn(),
    open: vi.fn(async () => {}),
  } as unknown as ClientActionEnvironment;

  const bridge = new MockDeviceBridge();
  const handle = await restaurantTerminal(env, { bridge, pollIntervalMs: 60_000 });

  const flush = async () => {
    await Promise.all(tasks.splice(0, tasks.length));
    await new Promise(r => setTimeout(r, 20));
    await Promise.all(tasks.splice(0, tasks.length));
  };
  const findBtn = (label: string) => {
    const b = [...host.querySelectorAll("button")].find(btn => btn.textContent?.includes(label));
    expect(b, `button "${label}"`).toBeDefined();
    return b!;
  };

  // 1. Click Meja 01 to open check
  findBtn("Meja 01").click();
  await flush();
  expect(host.textContent).toContain("Meja 01 · rev 1");

  const symbol = currency === "USD" ? "$" : "Rp";
  expect(host.querySelector(".pos-product-price")?.textContent).toContain(symbol);

  // 2. Add item triggers simulated 409 revision conflict -> reloads rev 2 -> Confirm & Retry succeeds at rev 3!
  findBtn("Add Item").click();
  await flush();
  expect(host.textContent).toContain("Check changed on another device");
  expect(host.textContent).toContain("latest rev #2");
  findBtn("Confirm & Retry").click();
  await flush();
  expect(host.textContent).toContain("Kelas Seduh Kopi");
  expect(host.textContent).toContain("rev 3");

  // 3. Send Course 1 dispatches kitchen print job
  findBtn("Send Course 1").click();
  await flush();
  expect(bridge.executedJobs).toHaveLength(1);
  expect(bridge.executedJobs[0]!.document_kind).toBe("kitchen_ticket");

  // 4. Switch to Kitchen Display -> Mark Ready -> Mark Served
  findBtn("Kitchen Display").click();
  await flush();
  findBtn("Mark Ready").click();
  await flush();
  expect(ticketState).toBe("ready");
  findBtn("Mark Served").click();
  await flush();
  expect(ticketState).toBe("served");

  // 5. Return to Floor -> reopen Meja 01 -> Split & Pay -> Confirm Checkout -> Receipt
  findBtn("Floor Plan").click();
  await flush();
  findBtn("Meja 01").click();
  await flush();
  findBtn("Split & Pay").click();
  await flush();
  findBtn("Add Tender").click();
  await flush();
  findBtn("Confirm Checkout").click();
  await flush();
  expect(host.textContent).toContain("POS/10/31/reg-jkt-6c425ac0");

  expect(host.querySelector(".pos-receipt-paper")?.textContent).toContain(symbol);
  handle.dispose();
  expect(host.children.length).toBe(0);
});
