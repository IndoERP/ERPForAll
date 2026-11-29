/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
/**
 * POS Restaurant & Kitchen Display (`pos_restaurant.terminal`) client action.
 * Reuses retail catalog, decimal arithmetic, receipt renderer, and device bridge port
 * while keeping `point_of_sale` completely independent of `pos_restaurant`.
 */
import {
  button,
  ClientError,
  el,
  errorMessage,
  icon,
  registerTranslations,
  t,
  type ClientActionEnvironment,
  type ClientActionHandle,
} from "@erpforall/client";
import { PosApi, readOptionalParamId, type PosRegisterRecord, type PosSessionRecord } from "../../../point_of_sale/static/src/api.js";
import { Decimal, formatMoney, parseUserDecimal } from "../../../point_of_sale/static/src/decimal.js";
import {
  BrowserDeviceBridge,
  buildReceiptPrintJob,
  createPrintJobId,
  type BridgeCapabilities,
  type PosDeviceBridge,
  type PrintJobRecord,
} from "../../../point_of_sale/static/src/devices.js";
import { ensurePosTranslations } from "../../../point_of_sale/static/src/i18n.js";
import { applyCatalogDelta, type StoredCatalog } from "../../../point_of_sale/static/src/offline-pricing.js";
import { createPosStandaloneController } from "../../../point_of_sale/static/src/pwa.js";
import {
  buildReceiptDocument,
  renderReceiptElement,
  type KitchenTicketDocument,
  type PaperWidthMm,
  type ReceiptDocument,
} from "../../../point_of_sale/static/src/receipt.js";
import type { RestaurantQuoteBillsResponse, RestaurantSplitPlan, TenderInput } from "../../../point_of_sale/static/src/wire.js";
import {
  RestaurantApi,
  type RestaurantCheck,
  type RestaurantFloor,
  type RestaurantLine,
  type RestaurantStation,
  type RestaurantTable,
  type RestaurantTicket,
} from "./api.js";

type RestaurantView = "floors" | "check" | "checkout" | "receipt" | "kitchen";

interface PendingConflictAction {
  readonly description: string;
  readonly retry: (latestRevision: number) => Promise<void>;
}

export interface RestaurantTestOverrides {
  readonly bridge?: PosDeviceBridge;
  readonly pollIntervalMs?: number;
}

let restI18nRegistered = false;
function ensureRestaurantTranslations(): void {
  ensurePosTranslations();
  if (restI18nRegistered) return;
  restI18nRegistered = true;
  registerTranslations("id_ID", {
    "Restaurant & Kitchen": "Restoran & Dapur",
    "Floor Plan": "Denah Meja",
    "Kitchen Display": "Layar Dapur",
    "New Takeaway": "Takeaway Baru",
    "Seats: {count}": "Kapasitas: {count}",
    "Guests: {count}": "Tamu: {count}",
    "Available": "Tersedia",
    "Occupied": "Terisi",
    "Paid – in service": "Lunas – disajikan",
    "Add Item": "Tambah Menu",
    "Kitchen note": "Catatan dapur",
    "Course {n}": "Course {n}",
    "Send Course {n}": "Kirim Course {n}",
    "Move Table": "Pindah Meja",
    "Merge Check": "Gabung Pesanan",
    "Cancel Check": "Batalkan Pesanan",
    "Split & Pay": "Bagi Tagihan & Bayar",
    "Single Bill": "Satu Tagihan",
    "Split by Amount": "Bagi Nominal",
    "Split by Item": "Bagi Item",
    "Preview Bills": "Pratinjau Tagihan",
    "Confirm Checkout": "Konfirmasi Pembayaran",
    "Mark Ready": "Tandai Siap",
    "Mark Served": "Tandai Disajikan",
    "All Stations": "Semua Stasiun",
    "Sound alerts: On": "Suara notifikasi: Aktif",
    "Sound alerts: Off": "Suara notifikasi: Mati",
    "Check changed on another device": "Pesanan berubah di perangkat lain",
    "Confirm & Retry": "Konfirmasi & Ulangi",
    "Retail Terminal": "Terminal Retail",
  });
}

function isRevisionConflict(err: unknown): boolean {
  if (err instanceof ClientError) {
    if (err.status === 409) return true;
    const msg = err.message.toLowerCase();
    return msg.includes("changed") || msg.includes("reload") || msg.includes("revision");
  }
  return false;
}

function playKitchenChime(): void {
  try {
    const AudioCtx = globalThis.AudioContext ?? (globalThis as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
    if (!AudioCtx) return;
    const ctx = new AudioCtx();
    const osc = ctx.createOscillator();
    const gain = ctx.createGain();
    osc.type = "sine";
    osc.frequency.value = 880;
    gain.gain.value = 0.08;
    osc.connect(gain);
    gain.connect(ctx.destination);
    osc.start();
    osc.stop(ctx.currentTime + 0.12);
  } catch {
    // Web Audio unavailable in headless / restricted environments
  }
}

export async function restaurantTerminal(
  env: ClientActionEnvironment,
  overrides: RestaurantTestOverrides = {},
): Promise<ClientActionHandle> {
  ensureRestaurantTranslations();
  const uid = env.userId;
  const rawCompanyId = env.currentCompanyId ?? readOptionalParamId(env.action.params, "company_id");
  if (!uid || !rawCompanyId) {
    throw new Error("Restaurant terminal requires an active user and company.");
  }
  const companyId: number = rawCompanyId;

  const locale = env.editorLocale.lang.replaceAll("_", "-");
  const baseCtx = { allowed_company_ids: [companyId], lang: env.editorLocale.lang, tz: env.editorLocale.tz };
  const posApi = new PosApi(env.rpc, baseCtx);
  const restApi = new RestaurantApi(env.rpc, baseCtx);
  const bridge = overrides.bridge ?? new BrowserDeviceBridge();
  const standalone = createPosStandaloneController({
    appName: "ERPForAll POS Restaurant",
    shortName: "POS Resto",
    onChange: () => { if (!disposed) render(); },
  });
  standalone.setStandalone(true);

  const initialView = env.action.params["view"] === "kitchen" ? "kitchen" : "floors";
  let view: RestaurantView = initialView;
  let disposed = false;
  let alertMsg: { kind: "error" | "warn"; text: string } | null = null;
  let soundEnabled = false;
  let paperWidth: PaperWidthMm = 80;

  let register: PosRegisterRecord | null = null;
  let session: PosSessionRecord | null = null;
  let catalog: StoredCatalog | null = null;
  let bridgeCaps: BridgeCapabilities | null = null;

  let floors: RestaurantFloor[] = [];
  let tables: RestaurantTable[] = [];
  let stations: RestaurantStation[] = [];
  let activeFloorId: number | null = null;
  let activeChecks: RestaurantCheck[] = [];
  let tickets: RestaurantTicket[] = [];
  let knownSentTicketIds = new Set<number>();

  // Check editor state
  let currentCheck: RestaurantCheck | null = null;
  let currentLines: RestaurantLine[] = [];
  let currentTickets: RestaurantTicket[] = [];
  let selectedProductId: number | null = null;
  let selectedStationId: number | null = null;
  let selectedCourse = 1;
  let itemQtyInput = "1";
  let itemNoteInput = "";
  let conflictAction: PendingConflictAction | null = null;
  let kitchenStationFilter: number | null = null;
  let kitchenStateFilter: "all" | "sent" | "ready" | "served" = "all";
  const kitchenPrintJobs: PrintJobRecord[] = [];
  let rerouteJob: { ticketDoc: KitchenTicketDocument; originalPrinterId: string } | null = null;

  // Split & Checkout state
  let splitMode: "none" | "amounts" | "items" = "none";
  let splitAmountsInput = "";
  let splitItemSharesCount = 2;
  let billQuote: RestaurantQuoteBillsResponse | null = null;
  let checkoutTenders: (TenderInput & { methodName: string })[] = [];
  let checkoutMethodId: number | null = null;
  let checkoutAmountInput = "";
  let checkoutPromoCode = "";
  let checkoutSubmitting = false;
  let settledReceiptDoc: ReceiptDocument | null = null;
  let settledOrderId: number | null = null;

  // Polling state (visibility-aware with offline backoff)
  let pollTimer: ReturnType<typeof setTimeout> | null = null;
  let pollAbort: AbortController | null = null;
  let pollBackoffMs = overrides.pollIntervalMs ?? 3_000;
  const basePollMs = overrides.pollIntervalMs ?? 3_000;

  const root = el("section", undefined, "pos-root pos-standalone");
  root.setAttribute("aria-label", t("Restaurant & Kitchen"));
  const live = el("div", undefined, "pos-sr-only");
  live.setAttribute("role", "status");
  live.setAttribute("aria-live", "polite");
  env.host.append(root);

  const money = (v: string | Decimal) => formatMoney(v, { locale, symbol: "Rp", rounding: catalog?.rounding ?? "1" });

  function announce(msg: string): void {
    live.textContent = msg;
  }

  function setError(err: unknown): void {
    const text = err instanceof Error ? err.message : errorMessage(err);
    alertMsg = { kind: "error", text };
    announce(text);
    render();
  }

  async function bootstrap(): Promise<void> {
    const paramConfig = readOptionalParamId(env.action.params, "config_id");
    const paramSession = readOptionalParamId(env.action.params, "session_id");
    const regs = await posApi.listRegisters(companyId);
    register = (paramConfig ? regs.find(r => r.id === paramConfig) : regs[0]) ?? null;
    if (!register) {
      alertMsg = { kind: "warn", text: "No active POS register available." };
      render();
      return;
    }
    const sessions = await posApi.listSessions(register.id, register.company_id[0]);
    session = (paramSession ? sessions.find(s => s.id === paramSession) : sessions.find(s => s.state === "open")) ?? null;
    floors = await restApi.listFloors(register.id, register.company_id[0]);
    activeFloorId = floors[0]?.id ?? null;
    tables = await restApi.listTables(floors.map(f => f.id), register.company_id[0]);
    stations = await restApi.listStations(register.id, register.company_id[0]);
    selectedStationId = stations[0]?.id ?? null;
    bridgeCaps = await bridge.capabilities();

    if (session && session.state === "open") {
      try {
        const cat = await posApi.loadCatalog(session.id, register.company_id[0]);
        catalog = applyCatalogDelta(null, cat);
        selectedProductId = catalog.products[0]?.product_id ?? null;
        checkoutMethodId = catalog.payment_methods[0]?.id ?? null;
      } catch {
        // Catalog may fail if shift belongs to another cashier while waiter shares dining checks
      }
      await refreshBoardData();
    }
    render();
    schedulePoll();
  }

  async function refreshBoardData(): Promise<void> {
    if (!register || !session || disposed) return;
    pollAbort?.abort();
    const ac = new AbortController();
    pollAbort = ac;
    activeChecks = await restApi.listActiveChecks(session.id, register.company_id[0], ac.signal);
    const checkIds = activeChecks.map(c => c.id);
    if (checkIds.length > 0) {
      const latestTickets = await restApi.listTickets(register.company_id[0], { checkIds }, ac.signal);
      // Announce & optional chime on newly arrived sent tickets in KDS
      const newlySent = latestTickets.filter(tk => tk.state === "sent" && !knownSentTicketIds.has(tk.id));
      if (knownSentTicketIds.size > 0 && newlySent.length > 0) {
        announce(`${newlySent.length} new kitchen ticket(s) arrived.`);
        if (soundEnabled) playKitchenChime();
      }
      knownSentTicketIds = new Set(latestTickets.filter(tk => tk.state === "sent").map(tk => tk.id));
      tickets = latestTickets;
    } else {
      tickets = [];
    }
    if (currentCheck) {
      await reloadCurrentCheck(currentCheck.id);
    }
  }

  async function reloadCurrentCheck(checkId: number): Promise<void> {
    if (!register) return;
    currentCheck = await restApi.readCheck(checkId, register.company_id[0]);
    currentLines = await restApi.listCheckLines(checkId, register.company_id[0]);
    currentTickets = await restApi.listTickets(register.company_id[0], { checkIds: [checkId] });
  }

  async function withConflictHandling(
    description: string,
    op: (rev: number) => Promise<void>,
  ): Promise<void> {
    if (!currentCheck) return;
    alertMsg = null;
    try {
      await op(currentCheck.revision);
      conflictAction = null;
      await refreshBoardData();
      render();
    } catch (err) {
      if (isRevisionConflict(err)) {
        await reloadCurrentCheck(currentCheck.id);
        conflictAction = {
          description,
          retry: async (latestRev: number) => {
            await op(latestRev);
            conflictAction = null;
            await refreshBoardData();
            render();
          },
        };
        announce(t("Check changed on another device"));
        render();
        return;
      }
      setError(err);
    }
  }

  async function dispatchKitchenPrintJobs(
    ticketIds: readonly number[],
    course: number,
  ): Promise<void> {
    if (!register || !currentCheck || ticketIds.length === 0) return;
    await reloadCurrentCheck(currentCheck.id);
    const created = currentTickets.filter(tk => ticketIds.includes(tk.id));
    const byStation = new Map<number, RestaurantTicket[]>();
    for (const tk of created) {
      const list = byStation.get(tk.station_id[0]) ?? [];
      list.push(tk);
      byStation.set(tk.station_id[0], list);
    }
    for (const [stationId, stTickets] of byStation.entries()) {
      const stationName = stTickets[0]!.station_id[1];
      const printer = bridgeCaps?.printers.find(p => p.role === "kitchen" && p.stationId === stationId)
        ?? bridgeCaps?.printers.find(p => p.role === "kitchen")
        ?? bridgeCaps?.printers[0];
      const printerId = printer?.id ?? `station-${stationId}`;
      const doc: KitchenTicketDocument = {
        stationName,
        tableLabel: currentCheck.table_id ? currentCheck.table_id[1] : "Takeaway",
        checkName: currentCheck.name,
        course,
        ticketId: stTickets[0]!.id,
        timestamp: new Date().toISOString().slice(11, 19),
        items: stTickets.map(tk => {
          const line = currentLines.find(l => l.id === tk.line_id[0]);
          return {
            name: line ? line.product_id[1] : tk.line_id[1],
            qty: tk.qty,
            note: tk.note || null,
          };
        }),
      };
      const job = await bridge.submitPrint({
        job_id: createPrintJobId({
          printerId,
          kind: "kitchen_ticket",
          documentId: `${currentCheck.id}-c${course}-s${stationId}-t${stTickets[0]!.id}`,
          attemptKey: "send",
        }),
        register_id: register.id,
        printer_id: printerId,
        document_kind: "kitchen_ticket",
        document_id: stTickets[0]!.id,
        template_version: 1,
        content_hash: JSON.stringify(doc),
        copy_status: "original",
        open_drawer: false,
        width_mm: printer?.widthMm ?? 80,
        kitchenTicket: doc,
      });
      kitchenPrintJobs.unshift(job);
      if (job.status === "failed_before_send" || job.status === "uncertain") {
        rerouteJob = { ticketDoc: doc, originalPrinterId: printerId };
        alertMsg = { kind: "warn", text: `Kitchen printer "${stationName}" issue (${job.error ?? job.status}). You can reroute this ticket to another printer.` };
      }
    }
  }

  function schedulePoll(): void {
    if (pollTimer !== null) clearTimeout(pollTimer);
    if (disposed) return;
    if (typeof document !== "undefined" && document.visibilityState === "hidden") return;
    pollTimer = setTimeout(() => {
      if (disposed) return;
      void (async () => {
        try {
          await refreshBoardData();
          pollBackoffMs = basePollMs;
          render();
        } catch {
          pollBackoffMs = Math.min(30_000, pollBackoffMs * 2);
        } finally {
          schedulePoll();
        }
      })();
    }, pollBackoffMs);
  }

  const onVisibilityChange = () => {
    if (document.visibilityState === "visible" && !disposed) {
      pollBackoffMs = basePollMs;
      void refreshBoardData().then(() => render()).catch(() => {});
      schedulePoll();
    } else if (pollTimer !== null) {
      clearTimeout(pollTimer);
      pollTimer = null;
    }
  };
  document.addEventListener("visibilitychange", onVisibilityChange);

  // -------------------------------------------------------------------------
  // Renderers
  // -------------------------------------------------------------------------

  function renderTopbar(): HTMLElement {
    const bar = el("header", undefined, "pos-topbar");
    const left = el("div", undefined, "pos-topbar-group");
    if (env.openAction) {
      const back = button(t("Back to ERP"), () => env.run(() => {
        standalone.setStandalone(false);
        return env.openAction!({
          xmlId: "point_of_sale.config_board_window",
          viewMode: "list",
          domain: [],
          context: {},
        });
      }), "pos-btn pos-btn-ghost");
      back.prepend(icon("log-out"));
      left.append(back, el("span", undefined, "pos-topbar-divider"));
    }
    const brand = el("div", undefined, "pos-topbar-brand");
    brand.append(
      el("h1", register ? `${register.name} · ${t("Restaurant & Kitchen")}` : t("Restaurant & Kitchen"), "pos-title"),
    );
    if (session) {
      brand.append(el("div", `${session.name} · ${session.cashier_id[1]}`, "pos-subtitle"));
    }
    left.append(brand);

    const right = el("div", undefined, "pos-topbar-group");
    const navRail = el("nav", undefined, "pos-segmented");
    navRail.setAttribute("aria-label", t("Restaurant & Kitchen"));
    const nav = (v: RestaurantView, label: string, ic: Parameters<typeof icon>[0]) => {
      const b = button(label, () => { view = v; render(); }, view === v ? "pos-btn pos-btn-active" : "pos-btn");
      b.prepend(icon(ic));
      return b;
    };
    navRail.append(
      nav("floors", t("Floor Plan"), "layout-grid"),
      nav("kitchen", `${t("Kitchen Display")} (${tickets.filter(tk => tk.state === "sent").length})`, "coffee"),
    );
    right.append(navRail);

    if (register && session) {
      const retailBtn = button(t("Retail Terminal"), () => env.run(() => env.open({
        type: "ir.actions.client",
        name: "POS Terminal",
        tag: "point_of_sale.terminal",
        target: "current",
        params: { config_id: register!.id, session_id: session!.id },
      })), "pos-btn");
      retailBtn.prepend(icon("store"));
      right.append(retailBtn);
    }
    const fsBtn = button(standalone.isFullscreen() ? t("Exit Fullscreen") : t("Fullscreen"), () => {
      void standalone.toggleFullscreen();
    }, "pos-btn pos-btn-ghost");
    fsBtn.prepend(icon("maximize"));
    right.append(fsBtn);
    bar.append(left, right);
    return bar;
  }

  function renderFloorsView(): HTMLElement {
    const body = el("div", undefined, "pos-body");
    const container = el("div", undefined, "pos-container");
    if (!session || session.state !== "open") {
      const empty = el("div", undefined, "pos-empty-state");
      empty.append(
        icon("utensils"),
        el("p", "Open a POS shift first to manage restaurant tables and takeaway orders.", "pos-empty-state-title"),
      );
      container.append(empty);
      body.append(container);
      return body;
    }

    const toolbar = el("div", undefined, "pos-toolbar-bar");
    const floorRail = el("div", undefined, "pos-segmented");
    for (const fl of floors) {
      floorRail.append(button(fl.name, () => { activeFloorId = fl.id; render(); }, activeFloorId === fl.id ? "pos-btn pos-btn-active" : "pos-btn"));
    }
    const takeawayBtn = button(t("New Takeaway"), () => env.run(async () => {
      const num = activeChecks.filter(c => c.service_mode === "takeaway").length + 1;
      const opened = await restApi.openCheck(session!.id, register!.company_id[0], `Takeaway #${num}`, 1, null);
      await reloadCurrentCheck(opened.check_id);
      await refreshBoardData();
      view = "check";
      render();
    }), "pos-btn pos-btn-primary");
    takeawayBtn.prepend(icon("shopping-bag"));
    toolbar.append(floorRail, takeawayBtn);
    container.append(toolbar);

    const checkByTable = new Map<number, RestaurantCheck>();
    for (const c of activeChecks) {
      if (c.table_id) checkByTable.set(c.table_id[0], c);
    }

    const visibleTables = tables.filter(tb => activeFloorId === null || tb.floor_id[0] === activeFloorId);
    const grid = el("div", undefined, "pos-rest-grid");
    for (const tbl of visibleTables) {
      const active = checkByTable.get(tbl.id);
      const cls = active
        ? active.state === "paid" ? "pos-table-card pos-table-paid" : "pos-table-card pos-table-occupied"
        : "pos-table-card";
      const card = button("", () => env.run(async () => {
        if (active) {
          await reloadCurrentCheck(active.id);
        } else {
          const opened = await restApi.openCheck(session!.id, register!.company_id[0], tbl.name, Math.min(tbl.seats, 2), tbl.id);
          await reloadCurrentCheck(opened.check_id);
          await refreshBoardData();
        }
        view = "check";
        render();
      }), cls);
      const top = el("div", undefined, "pos-table-card-top");
      top.append(
        el("span", tbl.name, "pos-table-name"),
        el("span", active ? t("Guests: {count}", { count: active.guests }) : t("Seats: {count}", { count: tbl.seats }), "pos-subtitle"),
      );
      const statusBadge = el(
        "span",
        undefined,
        active ? (active.state === "paid" ? "pos-badge pos-badge-warn" : "pos-badge pos-badge-accent") : "pos-badge pos-badge-ok",
      );
      statusBadge.append(
        el("span", undefined, "pos-status-dot"),
        document.createTextNode(active ? (active.state === "paid" ? t("Paid – in service") : `${t("Occupied")} · rev ${active.revision}`) : t("Available")),
      );
      card.append(top, statusBadge);
      grid.append(card);
    }
    container.append(grid);

    const takeaways = activeChecks.filter(c => c.service_mode === "takeaway");
    if (takeaways.length > 0) {
      const tkSec = el("div", undefined, "pos-card");
      const tkHead = el("div", undefined, "pos-card-header");
      tkHead.append(el("h2", "Active Takeaway Orders", "pos-title"));
      tkSec.append(tkHead);
      const row = el("div", undefined, "pos-row");
      for (const tk of takeaways) {
        row.append(button(`${tk.name} (rev ${tk.revision})`, () => env.run(async () => {
          await reloadCurrentCheck(tk.id);
          view = "check";
          render();
        }), "pos-btn"));
      }
      tkSec.append(row);
      container.append(tkSec);
    }
    body.append(container);
    return body;
  }

  function renderCheckView(): HTMLElement {
    const body = el("div", undefined, "pos-body");
    if (!currentCheck || !register || !session) return body;

    if (conflictAction) {
      const cBox = el("div", undefined, "pos-conflict-box");
      cBox.setAttribute("role", "alert");
      cBox.append(
        el("strong", `${t("Check changed on another device")} (latest rev #${currentCheck.revision})`),
        el("p", `Latest check items have been reloaded. Confirm to retry: "${conflictAction.description}"`),
      );
      const actRow = el("div", undefined, "pos-row");
      actRow.append(
        button(t("Confirm & Retry"), () => env.run(() => conflictAction!.retry(currentCheck!.revision)), "pos-btn pos-btn-primary"),
        button("Dismiss", () => { conflictAction = null; render(); }, "pos-btn"),
      );
      cBox.append(actRow);
      body.append(cBox);
    }

    if (rerouteJob && bridgeCaps) {
      const rBox = el("div", undefined, "pos-alert pos-alert-warn");
      rBox.append(el("span", `Ticket #${rerouteJob.ticketDoc.ticketId} failed on ${rerouteJob.originalPrinterId}. Reroute to:`));
      for (const p of bridgeCaps.printers.filter(pr => pr.id !== rerouteJob!.originalPrinterId && pr.connected)) {
        rBox.append(button(p.name, () => env.run(async () => {
          const doc = rerouteJob!.ticketDoc;
          const job = await bridge.submitPrint({
            job_id: createPrintJobId({ printerId: p.id, kind: "kitchen_ticket", documentId: doc.ticketId, attemptKey: `reroute-${p.id}` }),
            register_id: register!.id,
            printer_id: p.id,
            document_kind: "kitchen_ticket",
            document_id: doc.ticketId,
            template_version: 1,
            content_hash: JSON.stringify(doc),
            copy_status: "original",
            open_drawer: false,
            width_mm: p.widthMm,
            kitchenTicket: doc,
          });
          kitchenPrintJobs.unshift(job);
          rerouteJob = null;
          alertMsg = null;
          render();
        }), "pos-btn"));
      }
      body.append(rBox);
    }

    const split = el("div", undefined, "pos-split-screen");

    // Left: Check items & courses
    const itemsCard = el("div", undefined, "pos-card");
    const head = el("div", undefined, "pos-row");
    head.append(
      button(t("Floor Plan"), () => { view = "floors"; render(); }, "pos-btn"),
      el("h2", `${currentCheck.name} · rev ${currentCheck.revision}`, "pos-title"),
      el("span", currentCheck.table_id ? currentCheck.table_id[1] : "Takeaway", "pos-badge"),
    );
    itemsCard.append(head);

    // Table move, merge, cancel, checkout actions
    if (currentCheck.state === "open") {
      const opsRow = el("div", undefined, "pos-row");
      const freeTables = tables.filter(tb => !activeChecks.some(c => c.table_id?.[0] === tb.id));
      if (freeTables.length > 0) {
        const moveSel = document.createElement("select");
        moveSel.className = "pos-select";
        for (const ft of freeTables) {
          const opt = document.createElement("option");
          opt.value = String(ft.id);
          opt.textContent = ft.name;
          moveSel.append(opt);
        }
        opsRow.append(
          moveSel,
          button(t("Move Table"), () => {
            const targetId = Number(moveSel.value);
            void withConflictHandling(`Move to table #${targetId}`, async rev => {
              await restApi.moveTable(currentCheck!.id, register!.company_id[0], rev, targetId);
            });
          }, "pos-btn"),
        );
      }

      const mergeCandidates = activeChecks.filter(c => c.id !== currentCheck!.id && c.state === "open");
      if (mergeCandidates.length > 0) {
        const mergeSel = document.createElement("select");
        mergeSel.className = "pos-select";
        for (const mc of mergeCandidates) {
          const opt = document.createElement("option");
          opt.value = `${mc.id}:${mc.revision}`;
          opt.textContent = `${mc.name} (rev ${mc.revision})`;
          mergeSel.append(opt);
        }
        opsRow.append(
          mergeSel,
          button(t("Merge Check"), () => {
            const [srcId, srcRev] = mergeSel.value.split(":").map(Number);
            if (!srcId || !srcRev) return;
            void withConflictHandling(`Merge check #${srcId}`, async rev => {
              await restApi.mergeCheck(currentCheck!.id, register!.company_id[0], rev, srcId, srcRev);
            });
          }, "pos-btn"),
        );
      }

      opsRow.append(
        button(t("Cancel Check"), () => {
          void withConflictHandling("Cancel check", async rev => {
            await restApi.cancelCheck(currentCheck!.id, register!.company_id[0], rev);
            currentCheck = null;
            view = "floors";
          });
        }, "pos-btn pos-btn-danger"),
        button(t("Split & Pay"), () => env.run(async () => {
          splitMode = "none";
          checkoutTenders = [];
          billQuote = await restApi.quoteBills(currentCheck!.id, register!.company_id[0], currentCheck!.revision, { payments: [] }, null);
          checkoutAmountInput = billQuote.quote.total;
          view = "checkout";
          render();
        }), "pos-btn pos-btn-primary"),
      );
      itemsCard.append(opsRow);
    }

    // Group lines by course
    const courses = [...new Set(currentLines.filter(l => Decimal.parse(l.qty).isPositive()).map(l => l.course))].sort((a, b) => a - b);
    if (courses.length === 0) {
      const empty = el("div", undefined, "pos-empty-state");
      empty.append(icon("utensils"), el("p", "No items on this check yet.", "pos-empty-state-title"));
      itemsCard.append(empty);
    }
    for (const course of courses) {
      const cLines = currentLines.filter(l => l.course === course && Decimal.parse(l.qty).isPositive());
      const cGroup = el("div", undefined, "pos-course-group");
      const cHead = el("div", undefined, "pos-course-head");
      cHead.append(el("strong", t("Course {n}", { n: course })));
      if (currentCheck.state === "open") {
        cHead.append(button(t("Send Course {n}", { n: course }), () => {
          void withConflictHandling(`Send course ${course} to kitchen`, async rev => {
            const res = await restApi.sendCourse(currentCheck!.id, register!.company_id[0], rev, course);
            await dispatchKitchenPrintJobs(res.ticket_ids, course);
          });
        }, "pos-btn pos-btn-sm pos-btn-primary"));
      }
      cGroup.append(cHead);

      for (const line of cLines) {
        const lineTickets = currentTickets.filter(tk => tk.line_id[0] === line.id && tk.state !== "cancelled");
        const sentQty = lineTickets.reduce((acc, tk) => acc.add(Decimal.parse(tk.qty).sub(Decimal.parse(tk.cancelled_qty))), Decimal.ZERO);
        const row = el("div", undefined, "pos-cart-row");
        const top = el("div", undefined, "pos-cart-row-top");
        top.append(
          el("span", `${line.product_id[1]} · ${line.station_id[1]}`, "pos-cart-row-name"),
          el("span", `qty ${line.qty} (sent ${sentQty.toString()})`, "pos-badge"),
        );
        row.append(top);
        if (line.note) row.append(el("div", `${t("Kitchen note")}: ${line.note}`, "pos-subtitle"));
        if (currentCheck.state === "open") {
          const qRow = el("div", undefined, "pos-qty-group");
          qRow.append(
            button("−", () => {
              const next = Decimal.parse(line.qty).sub(Decimal.ONE).max(Decimal.ZERO);
              void withConflictHandling(`Set ${line.product_id[1]} qty to ${next.toString()}`, async rev => {
                await restApi.changeQuantity(currentCheck!.id, register!.company_id[0], rev, line.id, next.toString());
              });
            }, "pos-btn"),
            button("+", () => {
              const next = Decimal.parse(line.qty).add(Decimal.ONE);
              void withConflictHandling(`Set ${line.product_id[1]} qty to ${next.toString()}`, async rev => {
                await restApi.changeQuantity(currentCheck!.id, register!.company_id[0], rev, line.id, next.toString());
              });
            }, "pos-btn"),
          );
          row.append(qRow);
        }
        cGroup.append(row);
      }
      itemsCard.append(cGroup);
    }

    // Right: Add item form with explicit field labels
    const addCard = el("div", undefined, "pos-card");
    const addHead = el("div", undefined, "pos-card-header");
    addHead.append(el("h2", t("Add Item"), "pos-title"));
    addCard.append(addHead);

    const form = el("div", undefined, "pos-form-grid");
    const field = (lbl: string, ctrl: HTMLElement) => {
      const f = el("div", undefined, "pos-field");
      f.append(el("label", lbl), ctrl);
      return f;
    };

    const prodSel = document.createElement("select");
    prodSel.className = "pos-select";
    for (const p of catalog?.products ?? []) {
      const opt = document.createElement("option");
      opt.value = String(p.product_id);
      opt.textContent = p.name;
      opt.selected = selectedProductId === p.product_id;
      prodSel.append(opt);
    }
    prodSel.addEventListener("change", () => { selectedProductId = Number(prodSel.value); });

    const stSel = document.createElement("select");
    stSel.className = "pos-select";
    for (const st of stations) {
      const opt = document.createElement("option");
      opt.value = String(st.id);
      opt.textContent = st.name;
      opt.selected = selectedStationId === st.id;
      stSel.append(opt);
    }
    stSel.addEventListener("change", () => { selectedStationId = Number(stSel.value); });

    const courseIn = document.createElement("input");
    courseIn.type = "number";
    courseIn.min = "1";
    courseIn.max = "99";
    courseIn.className = "pos-input";
    courseIn.value = String(selectedCourse);
    courseIn.setAttribute("aria-label", "Course");
    courseIn.addEventListener("input", () => { selectedCourse = Math.max(1, Math.min(99, Number(courseIn.value) || 1)); });

    const qtyIn = document.createElement("input");
    qtyIn.className = "pos-input";
    qtyIn.value = itemQtyInput;
    qtyIn.setAttribute("aria-label", "Quantity");
    qtyIn.addEventListener("input", () => { itemQtyInput = qtyIn.value; });

    const noteIn = document.createElement("input");
    noteIn.className = "pos-input";
    noteIn.placeholder = t("Kitchen note");
    noteIn.value = itemNoteInput;
    noteIn.addEventListener("input", () => { itemNoteInput = noteIn.value; });

    const addBtn = button(t("Add Item"), () => {
      if (!selectedProductId || !selectedStationId) return;
      const parsed = parseUserDecimal(itemQtyInput, locale);
      if (!parsed || !parsed.isPositive()) {
        setError(new Error("Enter a positive quantity."));
        return;
      }
      const itemPayload = {
        product_id: selectedProductId,
        station_id: selectedStationId,
        course: selectedCourse,
        qty: parsed.normalize().toString(),
        note: itemNoteInput.trim() || null,
      };
      void withConflictHandling(`Add product #${selectedProductId} × ${itemPayload.qty}`, async rev => {
        await restApi.addItem(currentCheck!.id, register!.company_id[0], rev, itemPayload);
        itemNoteInput = "";
      });
    }, "pos-btn pos-btn-primary pos-btn-lg pos-btn-block");
    addBtn.disabled = currentCheck.state !== "open";
    form.append(
      field("Product", prodSel),
      field("Kitchen Station", stSel),
      field("Course", courseIn),
      field("Quantity", qtyIn),
      field(t("Kitchen note"), noteIn),
      addBtn,
    );
    addCard.append(form);

    split.append(itemsCard, addCard);
    body.append(split);
    return body;
  }

  function buildCurrentSplitPlan(): RestaurantSplitPlan | null {
    if (splitMode === "none") return null;
    if (splitMode === "amounts") {
      const amounts = splitAmountsInput
        .split(",")
        .map(s => parseUserDecimal(s, locale))
        .filter((d): d is Decimal => d !== null && d.isPositive())
        .map(d => d.normalize().toString());
      return amounts.length > 0 ? { amounts } : null;
    }
    // Equal split across `splitItemSharesCount` guests allocating every line & gift
    const n = Math.max(1, Math.min(20, splitItemSharesCount));
    const shares: Record<string, string>[] = Array.from({ length: n }, () => ({}));
    for (const line of billQuote?.quote.lines ?? []) {
      const totalQty = Decimal.parse(line.qty);
      const baseShare = totalQty.div(Decimal.fromInt(n)).floor();
      let allocated = Decimal.ZERO;
      for (let i = 0; i < n; i++) {
        const part = i === n - 1 ? totalQty.sub(allocated) : baseShare;
        if (part.isPositive()) {
          shares[i]![line.key] = part.normalize().toString();
          allocated = allocated.add(part);
        }
      }
    }
    const nonEmpty = shares.filter(s => Object.keys(s).length > 0);
    return nonEmpty.length > 0 ? { items: nonEmpty } : null;
  }

  function renderCheckoutView(): HTMLElement {
    const body = el("div", undefined, "pos-body");
    if (!currentCheck || !register || !session) return body;
    const split = el("div", undefined, "pos-split-screen");

    // Left: Split controls & Bill allocation preview
    const left = el("div", undefined, "pos-card");
    const head = el("div", undefined, "pos-card-header");
    const headLeft = el("div", undefined, "pos-row");
    const backCheck = button("Back to Check", () => { view = "check"; render(); }, "pos-btn pos-btn-ghost");
    backCheck.prepend(icon("chevron-left"));
    headLeft.append(backCheck, el("h2", t("Split & Pay"), "pos-title"));
    head.append(headLeft);
    left.append(head);

    const modeSeg = el("div", undefined, "pos-segmented");
    modeSeg.append(
      button(t("Single Bill"), () => { splitMode = "none"; render(); }, splitMode === "none" ? "pos-btn pos-btn-active" : "pos-btn"),
      button(t("Split by Amount"), () => { splitMode = "amounts"; render(); }, splitMode === "amounts" ? "pos-btn pos-btn-active" : "pos-btn"),
      button(t("Split by Item"), () => { splitMode = "items"; render(); }, splitMode === "items" ? "pos-btn pos-btn-active" : "pos-btn"),
    );
    left.append(modeSeg);

    if (splitMode === "amounts") {
      const fAmt = el("div", undefined, "pos-field");
      fAmt.append(el("label", t("Split by Amount")));
      const inAmt = document.createElement("input");
      inAmt.className = "pos-input";
      inAmt.placeholder = "e.g. 50000, 50000";
      inAmt.value = splitAmountsInput;
      inAmt.addEventListener("input", () => { splitAmountsInput = inAmt.value; });
      fAmt.append(inAmt);
      left.append(fAmt);
    } else if (splitMode === "items") {
      const fGuests = el("div", undefined, "pos-field");
      fGuests.append(el("label", "Number of bills"));
      const inGuests = document.createElement("input");
      inGuests.type = "number";
      inGuests.min = "2";
      inGuests.max = "20";
      inGuests.className = "pos-input";
      inGuests.value = String(splitItemSharesCount);
      inGuests.addEventListener("input", () => { splitItemSharesCount = Math.max(2, Number(inGuests.value) || 2); });
      fGuests.append(inGuests);
      left.append(fGuests);
    }

    const promoField = el("div", undefined, "pos-field");
    promoField.append(el("label", t("Promo code")));
    const promoIn = document.createElement("input");
    promoIn.className = "pos-input";
    promoIn.placeholder = t("Promo code");
    promoIn.value = checkoutPromoCode;
    promoIn.addEventListener("input", () => { checkoutPromoCode = promoIn.value; });
    promoField.append(promoIn);
    left.append(promoField);

    left.append(button(t("Preview Bills"), () => env.run(async () => {
      billQuote = await restApi.quoteBills(
        currentCheck!.id,
        register!.company_id[0],
        currentCheck!.revision,
        {
          payments: checkoutTenders.map(item => ({ method_id: item.method_id, amount: item.amount })),
          code: checkoutPromoCode.trim() || null,
        },
        buildCurrentSplitPlan(),
      );
      render();
    }), "pos-btn"));

    if (billQuote) {
      for (let i = 0; i < billQuote.bills.length; i++) {
        const b = billQuote.bills[i]!;
        const row = el("div", undefined, "pos-cart-row");
        row.append(
          el("strong", `Bill ${i + 1}: ${money(b.total)}`),
          el("span", `Net ${money(b.net)} · Tax ${money(b.tax)} · Disc ${money(b.discount)}`, "pos-subtitle"),
        );
        left.append(row);
      }
    }

    // Right: Shared retail tender payment & single checkout
    const right = el("div", undefined, "pos-card");
    const totalVal = billQuote?.quote.total ?? "0";
    const rightHead = el("div", undefined, "pos-card-header");
    rightHead.append(el("h2", `${t("Total")}: ${money(totalVal)}`, "pos-title"));
    right.append(rightHead);

    const mRow = el("div", undefined, "pos-row");
    for (const m of (catalog?.payment_methods ?? []).filter(m => m.kind !== "voucher")) {
      mRow.append(button(m.name, () => { checkoutMethodId = m.id; render(); }, checkoutMethodId === m.id ? "pos-btn pos-btn-active" : "pos-btn"));
    }
    const amtRow = el("div", undefined, "pos-row");
    const amtIn = document.createElement("input");
    amtIn.className = "pos-input pos-input-grow pos-input-amount pos-num";
    amtIn.value = checkoutAmountInput;
    amtIn.addEventListener("input", () => { checkoutAmountInput = amtIn.value; });
    const addTnd = button(t("Add Tender"), () => {
      const m = catalog?.payment_methods.find(x => x.id === checkoutMethodId);
      const parsed = parseUserDecimal(amtIn.value, locale);
      if (!m || !parsed || !parsed.isPositive()) return;
      checkoutTenders = [...checkoutTenders, { method_id: m.id, methodName: m.name, amount: parsed.normalize().toString() }];
      checkoutAmountInput = "";
      render();
    }, "pos-btn pos-btn-lg");
    amtRow.append(amtIn, addTnd);
    right.append(mRow, amtRow);

    if (checkoutTenders.length > 0) {
      const tList = el("div", undefined, "pos-tender-list");
      for (let i = 0; i < checkoutTenders.length; i++) {
        const tnd = checkoutTenders[i]!;
        const r = el("div", undefined, "pos-tender-row");
        r.append(el("span", `${tnd.methodName}: ${money(tnd.amount)}`), button(t("Remove"), () => {
          checkoutTenders = checkoutTenders.filter((_, idx) => idx !== i);
          render();
        }, "pos-btn pos-btn-sm pos-btn-danger"));
        tList.append(r);
      }
      right.append(tList);
    }

    const confirmBtn = button(t("Confirm Checkout"), () => {
      if (checkoutSubmitting || !billQuote) return;
      checkoutSubmitting = true;
      render();
      void withConflictHandling("Checkout restaurant check", async rev => {
        try {
          const res = await restApi.checkout(
            currentCheck!.id,
            register!.company_id[0],
            rev,
            {
              payments: checkoutTenders.map(item => ({ method_id: item.method_id, amount: item.amount })),
              code: checkoutPromoCode.trim() || null,
              expected_total: billQuote!.quote.total,
            },
            buildCurrentSplitPlan(),
          );
          settledOrderId = res.order_id;
          const official = await posApi.readReceipt(res.order_id, register!.company_id[0]);
          settledReceiptDoc = buildReceiptDocument({
            storeName: register!.name,
            registerCode: register!.code,
            cashierName: session!.cashier_id[1],
            referenceKey: `restaurant-${currentCheck!.id}`,
            receipt: official,
            paymentMethods: catalog?.payment_methods ?? [],
            locale,
          });
          view = "receipt";
        } finally {
          checkoutSubmitting = false;
        }
      });
    }, "pos-btn pos-btn-primary pos-btn-lg pos-btn-block");
    confirmBtn.disabled = checkoutSubmitting || checkoutTenders.length === 0 || !billQuote;
    right.append(confirmBtn);

    split.append(left, right);
    body.append(split);
    return body;
  }

  function renderReceiptView(): HTMLElement {
    const body = el("div", undefined, "pos-body");
    const split = el("div", undefined, "pos-split-screen");
    const left = el("div", undefined, "pos-card");
    const stage = el("div", undefined, "pos-receipt-stage");
    if (settledReceiptDoc) stage.append(renderReceiptElement(settledReceiptDoc, paperWidth));
    left.append(stage);

    const right = el("div", undefined, "pos-card");
    const rHead = el("div", undefined, "pos-card-header");
    rHead.append(el("h2", t("Receipt"), "pos-title"));
    right.append(rHead);

    const widthRow = el("div", undefined, "pos-row-between");
    const widthSeg = el("div", undefined, "pos-segmented");
    widthSeg.append(
      button("58 mm", () => { paperWidth = 58; render(); }, paperWidth === 58 ? "pos-btn pos-btn-active" : "pos-btn"),
      button("80 mm", () => { paperWidth = 80; render(); }, paperWidth === 80 ? "pos-btn pos-btn-active" : "pos-btn"),
    );
    widthRow.append(el("span", t("Paper width"), "pos-section-label"), widthSeg);
    right.append(widthRow);

    const row = el("div", undefined, "pos-row");
    row.append(
      button(t("Print"), () => env.run(async () => {
        if (!settledReceiptDoc || !register) return;
        const job = buildReceiptPrintJob({
          registerId: register.id,
          printerId: bridgeCaps?.printers[0]?.id ?? "browser-default",
          documentId: settledOrderId ?? "restaurant",
          receipt: settledReceiptDoc,
          widthMm: paperWidth,
          copyStatus: "original",
          attemptKey: "orig",
        });
        await bridge.submitPrint(job);
      }), "pos-btn pos-btn-primary pos-btn-lg"),
      button(t("Floor Plan"), () => {
        currentCheck = null;
        view = "floors";
        void refreshBoardData().then(() => render());
      }, "pos-btn pos-btn-lg"),
    );
    right.append(row);
    split.append(left, right);
    body.append(split);
    return body;
  }

  function renderKitchenView(): HTMLElement {
    const body = el("div", undefined, "pos-body");
    const container = el("div", undefined, "pos-container");

    const toolbar = el("div", undefined, "pos-toolbar-bar");
    const filterLeft = el("div", undefined, "pos-toolbar-group");

    const stationRail = el("div", undefined, "pos-segmented");
    stationRail.append(button(t("All Stations"), () => { kitchenStationFilter = null; render(); }, kitchenStationFilter === null ? "pos-btn pos-btn-active" : "pos-btn"));
    for (const st of stations) {
      stationRail.append(button(st.name, () => { kitchenStationFilter = st.id; render(); }, kitchenStationFilter === st.id ? "pos-btn pos-btn-active" : "pos-btn"));
    }

    const stateRail = el("div", undefined, "pos-segmented");
    for (const st of ["all", "sent", "ready", "served"] as const) {
      stateRail.append(button(st.toUpperCase(), () => { kitchenStateFilter = st; render(); }, kitchenStateFilter === st ? "pos-btn pos-btn-active" : "pos-btn"));
    }

    filterLeft.append(stationRail, stateRail);

    const soundBtn = button(soundEnabled ? t("Sound alerts: On") : t("Sound alerts: Off"), () => {
      soundEnabled = !soundEnabled;
      if (soundEnabled) playKitchenChime();
      render();
    }, soundEnabled ? "pos-btn pos-btn-active" : "pos-btn");
    toolbar.append(filterLeft, soundBtn);
    container.append(toolbar);

    const visible = tickets.filter(tk => {
      if (tk.state === "cancelled") return false;
      if (kitchenStationFilter !== null && tk.station_id[0] !== kitchenStationFilter) return false;
      if (kitchenStateFilter !== "all" && tk.state !== kitchenStateFilter) return false;
      return true;
    });

    if (visible.length === 0) {
      const empty = el("div", undefined, "pos-empty-state");
      empty.append(
        icon("coffee"),
        el("p", "No kitchen tickets match this filter.", "pos-empty-state-title"),
        el("p", "New orders sent from the Floor Plan will appear here automatically.", "pos-subtitle"),
      );
      container.append(empty);
      body.append(container);
      return body;
    }

    const checkById = new Map(activeChecks.map(c => [c.id, c]));
    const grid = el("div", undefined, "pos-kds-grid");
    for (const tk of visible) {
      const cls = tk.state === "ready" ? "pos-kds-card pos-kds-ready" : tk.state === "served" ? "pos-kds-card pos-kds-served" : "pos-kds-card";
      const card = el("article", undefined, cls);
      const ownerCheck = activeChecks.find(c => c.id === currentCheck?.id) ?? activeChecks[0];
      const tableText = ownerCheck?.table_id ? ownerCheck.table_id[1] : (ownerCheck?.name ?? "Order");
      const kHead = el("div", undefined, "pos-kds-card-head");
      kHead.append(
        el("span", `${tk.station_id[1]} · ${t("Course {n}", { n: tk.course })} · #${tk.id}`, "pos-subtitle"),
        el("span", `${tableText} · ${tk.state.toUpperCase()}`, tk.state === "ready" ? "pos-badge pos-badge-ok" : "pos-badge pos-badge-accent"),
      );
      card.append(kHead, el("div", `${tk.qty} × ${tk.line_id[1]}`, "pos-kds-item"));
      if (tk.note) card.append(el("div", `${t("Kitchen note")}: ${tk.note}`, "pos-kds-note"));

      const advance = (nextState: "ready" | "served") => env.run(async () => {
        if (!register) return;
        // Find owning check via line_id read if needed
        const lineRows = (await env.rpc.call("pos.restaurant.line", "read", {
          ids: [tk.line_id[0]],
          fields: ["check_id"],
          context: { ...baseCtx, allowed_company_ids: [register.company_id[0]] },
        })) as { check_id?: [number, string] }[];
        const checkId = lineRows[0]?.check_id?.[0] ?? ownerCheck?.id;
        if (!checkId) return;
        const freshCheck = checkById.get(checkId) ?? (await restApi.readCheck(checkId, register.company_id[0]));
        try {
          await restApi.updateTicket(freshCheck.id, register.company_id[0], freshCheck.revision, tk.id, nextState);
        } catch (err) {
          if (isRevisionConflict(err)) {
            const reloaded = await restApi.readCheck(freshCheck.id, register.company_id[0]);
            await restApi.updateTicket(reloaded.id, register.company_id[0], reloaded.revision, tk.id, nextState);
          } else {
            throw err;
          }
        }
        await refreshBoardData();
        render();
      });

      if (tk.state === "sent") {
        card.append(button(t("Mark Ready"), () => advance("ready"), "pos-btn pos-btn-primary pos-btn-block"));
      } else if (tk.state === "ready") {
        card.append(button(t("Mark Served"), () => advance("served"), "pos-btn pos-btn-primary pos-btn-block"));
      }
      grid.append(card);
    }
    container.append(grid);
    body.append(container);
    return body;
  }

  function render(): void {
    if (disposed) return;
    standalone.setStandalone(true);
    root.replaceChildren(live, renderTopbar());
    if (alertMsg) {
      const bar = el("div", undefined, `pos-alert ${alertMsg.kind === "error" ? "pos-alert-error" : "pos-alert-warn"}`);
      bar.setAttribute("role", "alert");
      bar.append(el("span", alertMsg.text), button("×", () => { alertMsg = null; render(); }, "pos-btn"));
      root.append(bar);
    }
    switch (view) {
      case "floors": root.append(renderFloorsView()); break;
      case "check": root.append(renderCheckView()); break;
      case "checkout": root.append(renderCheckoutView()); break;
      case "receipt": root.append(renderReceiptView()); break;
      case "kitchen": root.append(renderKitchenView()); break;
    }
  }

  await bootstrap();

  return {
    captureState() {
      return {
        view,
        ...(register ? { configId: register.id } : {}),
        ...(session ? { sessionId: session.id } : {}),
        ...(currentCheck ? { checkId: currentCheck.id } : {}),
      };
    },
    dispose(): void {
      if (disposed) return;
      disposed = true;
      if (pollTimer !== null) clearTimeout(pollTimer);
      pollAbort?.abort();
      document.removeEventListener("visibilitychange", onVisibilityChange);
      bridge.dispose();
      standalone.dispose();
      root.remove();
      env.controls.replaceChildren();
    },
  };
}
