/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { describe, expect, test, vi } from "vitest";
import { ClientError } from "@erpforall/client";
import { RpcClient } from "../../../web/static/src/client/transport.js";
import { PosQueueCoordinator } from "../src/queue.js";
import { MemoryPosStorage, partitionKey, type PosPartition } from "../src/storage.js";
import { JAKARTA_RECEIPT_FIXTURE, JAKARTA_SUBMIT_FIXTURE } from "./fixtures.js";

const PART: PosPartition = {
  origin: "https://erpforall.arkana.app",
  userId: 7,
  companyId: 10,
  configId: 3,
  sessionId: 31,
};

describe("Stage 1 & 3 · POS local queue, lost-ACK recovery, leases & late review", () => {
  test("lost ACK after server commit recovers the exact same receipt on reload with zero duplication", async () => {
    const storage = new MemoryPosStorage(true);
    const pk = partitionKey(PART);
    await storage.putDraft({
      id: "active",
      partition: pk,
      cartKey: "reg-jkt-6c425ac0",
      revision: 2,
      label: "",
      updatedAtMs: 1000,
      lines: [{ key: "line-1", productId: 47, name: "Kelas Seduh Kopi", qty: "2", unitPrice: "50000", barcode: null }],
      partnerId: null,
      partnerName: null,
      memberId: 12,
      memberMaskedCard: "****0001",
      memberOwnerId: 101,
      memberOwnerName: "Sari",
      promoCode: "DEMO10",
      invoice: false,
    });

    let submitCount = 0;
    const seenKeys: string[] = [];
    const fetcher = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const path = String(input);
      if (path.endsWith("/pos.session/submit_v1")) {
        submitCount++;
        const hdr = new Headers(init?.headers).get("idempotency-key");
        if (hdr) seenKeys.push(hdr);
        if (submitCount === 1) {
          // Simulate connection dropped AFTER server committed
          throw new TypeError("Network lost after commit");
        }
        return new Response(JSON.stringify(JAKARTA_SUBMIT_FIXTURE), { headers: { "Content-Type": "application/json" } });
      }
      if (path.endsWith("/pos.order/search_read")) {
        // Server already committed order 81
        return new Response(JSON.stringify([{ id: 81, name: JAKARTA_SUBMIT_FIXTURE.receipt, state: "paid", total: "90000", change: "0" }]), {
          headers: { "Content-Type": "application/json" },
        });
      }
      if (path.endsWith("/pos.order/receipt_v1")) {
        return new Response(JSON.stringify(JAKARTA_RECEIPT_FIXTURE), { headers: { "Content-Type": "application/json" } });
      }
      throw new Error(`Unexpected path ${path}`);
    });
    const rpc = new RpcClient(fetcher, () => {});
    let clock = 10_000;

    // Tab 1 freezes draft, attempts submit, loses ACK
    const coord1 = new PosQueueCoordinator({
      storage,
      rpc,
      partition: PART,
      context: { allowed_company_ids: [10] },
      now: () => clock,
      random: () => 0,
    });
    const queued = await coord1.enqueueFromDraft({
      draftId: "active",
      cartKey: "reg-jkt-6c425ac0",
      payloadJson: '{"key":"reg-jkt-6c425ac0","lines":[{"key":"line-1","product_id":47,"qty":"2"}],"payments":[{"method_id":8,"amount":"90000"}],"expected_total":"90000"}',
      expectedTotal: "90000",
      cashReceived: "90000",
      businessDate: "2026-11-29",
      catalogId: null,
      offline: false,
    });
    expect(await storage.getDrafts(pk)).toHaveLength(0);
    await coord1.drainOnce(true);
    const afterDrop = await storage.getQueueItem(queued.id);
    expect(afterDrop?.status).toBe("unknown");
    expect(submitCount).toBe(1);
    expect(seenKeys).toHaveLength(1);
    coord1.dispose();

    // Tab 2 boots after reload, reconciles via pos.order lookup + receipt_v1 without sending a second submit
    clock += 5_000;
    const coord2 = new PosQueueCoordinator({
      storage,
      rpc,
      partition: PART,
      context: { allowed_company_ids: [10] },
      now: () => clock,
      random: () => 0,
    });
    await coord2.recoverOnBoot();
    await coord2.drainOnce(true);
    const recovered = await storage.getQueueItem(queued.id);
    expect(recovered?.status).toBe("acknowledged");
    expect(recovered?.orderId).toBe(81);
    expect(recovered?.receiptNumber).toBe("POS/10/31/reg-jkt-6c425ac0");
    expect(submitCount).toBe(1); // Reconciled from server order without duplicate submit!
    coord2.dispose();
  });

  test("reload before lease expiry reconciles after expiry without a second submit or reload", async () => {
    vi.useFakeTimers();
    const storage = new MemoryPosStorage(true);
    const calls: string[] = [];
    const rpc = new RpcClient(async url => {
      calls.push(String(url));
      if (String(url).endsWith("/search_read")) return Response.json([{ id: 81 }]);
      if (String(url).endsWith("/receipt_v1")) return Response.json(JAKARTA_RECEIPT_FIXTURE);
      throw new Error("Unexpected submit after commit");
    }, () => {});
    const opts = { storage, rpc, partition: PART, context: {}, leaseMs: 30000 };
    const first = new PosQueueCoordinator(opts);
    const next = new PosQueueCoordinator(opts);
    try {
      const item = await first.enqueueFromDraft({ draftId: "active", cartKey: "lease", payloadJson: "{}",
        expectedTotal: "90000", cashReceived: "90000", businessDate: "2026-11-29", catalogId: null, offline: false });
      await storage.claimQueueItem(item.id, first.ownerId, Date.now(), 30000);
      first.dispose();
      await vi.advanceTimersByTimeAsync(1000);
      await next.recoverOnBoot();
      await next.drainOnce(true);
      await vi.advanceTimersByTimeAsync(28000);
      expect(calls).toEqual([]);
      await vi.advanceTimersByTimeAsync(2000);
      expect((await storage.getQueueItem(item.id))?.status).toBe("acknowledged");
      expect(calls.map(url => url.split("/").pop())).toEqual(["search_read", "receipt_v1"]);
    } finally {
      first.dispose();
      next.dispose();
      vi.useRealTimers();
    }
  });

  test("stale lease owner cannot overwrite a row claimed by a newer sender", async () => {
    const storage = new MemoryPosStorage(true);
    const pk = partitionKey(PART);
    const id = `${pk}|k-lease`;
    await storage.putQueueItem({
      id,
      partition: pk,
      schemaVersion: 1,
      cartKey: "k-lease",
      idempotencyKey: "01950000-0000-7000-8000-000000000001",
      sessionId: 31,
      configId: 3,
      companyId: 10,
      userId: 7,
      catalogId: null,
      offline: false,
      businessDate: "2026-11-29",
      expectedTotal: "50000",
      cashReceived: "50000",
      payloadJson: "{}",
      status: "queued",
      createdAtMs: 1000,
      updatedAtMs: 1000,
      attempts: 0,
      nextRetryAtMs: 1000,
      lastRequestId: null,
      lastError: null,
      leaseOwner: null,
      leaseExpiresAtMs: 0,
      response: null,
      orderId: null,
      receiptNumber: null,
      printedOnce: false,
    });

    expect(await storage.claimQueueItem(id, "owner-A", 2000, 5000)).not.toBeNull();
    // Active lease blocks owner-B
    expect(await storage.claimQueueItem(id, "owner-B", 4000, 5000)).toBeNull();
    // Expired lease allows owner-B takeover
    expect(await storage.claimQueueItem(id, "owner-B", 8000, 5000)).not.toBeNull();
    // Stale owner-A ACK is ignored
    const staleWrite = await storage.updateOwnedQueueItem(id, "owner-A", cur => ({ ...cur, status: "acknowledged" }));
    expect(staleWrite).toBeNull();
    expect((await storage.getQueueItem(id))?.leaseOwner).toBe("owner-B");
  });

  test("late offline sale returns review status and non-durable storage blocks offline cash enqueue", async () => {
    const nonDurable = new MemoryPosStorage(false);
    const rpc = new RpcClient(async () => new Response(JSON.stringify({
      order_id: 99,
      receipt: "POS/10/31/offline-late",
      state: "review",
      total: "50000",
      change: "0",
    }), { headers: { "Content-Type": "application/json" } }), () => {});

    const badCoord = new PosQueueCoordinator({
      storage: nonDurable,
      rpc,
      partition: PART,
      context: { allowed_company_ids: [10] },
    });
    await expect(badCoord.enqueueFromDraft({
      draftId: "active",
      cartKey: "offline-blocked",
      payloadJson: "{}",
      expectedTotal: "50000",
      cashReceived: "50000",
      businessDate: "2026-11-29",
      catalogId: 501,
      offline: true,
    })).rejects.toThrow(/durable persistence/i);
    badCoord.dispose();

    const durable = new MemoryPosStorage(true);
    const coord = new PosQueueCoordinator({
      storage: durable,
      rpc,
      partition: PART,
      context: { allowed_company_ids: [10] },
    });
    const item = await coord.enqueueFromDraft({
      draftId: "active",
      cartKey: "offline-late",
      payloadJson: "{}",
      expectedTotal: "50000",
      cashReceived: "50000",
      businessDate: "2026-11-29",
      catalogId: 501,
      offline: true,
    });
    await coord.drainOnce(true);
    const updated = await durable.getQueueItem(item.id);
    expect(updated?.status).toBe("review");
    expect(updated?.orderId).toBe(99);
    coord.dispose();
  });

  test("401 session expiry pauses queue and notifies callback", async () => {
    const storage = new MemoryPosStorage(true);
    const onExpired = vi.fn();
    const rpc = new RpcClient(async () => new Response('{"message":"Expired"}', { status: 401 }), () => {});
    const coord = new PosQueueCoordinator({
      storage,
      rpc,
      partition: PART,
      context: { allowed_company_ids: [10] },
      onSessionExpired: onExpired,
    });
    const item = await coord.enqueueFromDraft({
      draftId: "active",
      cartKey: "k-exp",
      payloadJson: "{}",
      expectedTotal: "50000",
      cashReceived: "50000",
      businessDate: "2026-11-29",
      catalogId: null,
      offline: false,
    });
    await coord.drainOnce(true);
    expect(onExpired).toHaveBeenCalledOnce();
    expect((await storage.getQueueItem(item.id))?.status).toBe("unknown");
    coord.dispose();
    expect(ClientError).toBeDefined();
  });
});
