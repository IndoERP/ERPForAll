/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { button, ClientError, el, errorMessage, newRequestId, type ClientActionEnvironment, type ClientActionHandle } from "@erpforall/client";

type Pending = { key: string; direction: "in" | "out" };

function object(value: unknown): Record<string, unknown> {
  if (value === null || typeof value !== "object" || Array.isArray(value)) throw new Error("Invalid attendance response.");
  return value as Record<string, unknown>;
}

function recover(storage: Storage, name: string): Pending | null {
  const saved = storage.getItem(name);
  if (saved === null) return null;
  const entry = object(JSON.parse(saved));
  if ((entry["direction"] !== "in" && entry["direction"] !== "out") || typeof entry["key"] !== "string" ||
    !/^[a-f\d]{8}(?:-[a-f\d]{4}){3}-[a-f\d]{12}$/i.test(entry["key"])) throw new Error("Invalid pending attendance request.");
  return { key: entry["key"], direction: entry["direction"] };
}

export async function attendance(env: ClientActionEnvironment): Promise<ClientActionHandle> {
  if (!env.userId || !env.currentCompanyId) throw new Error("Attendance requires an active user and company.");
  const context = { allowed_company_ids: [env.currentCompanyId], tz: env.editorLocale.tz, lang: env.editorLocale.lang };
  const format = new Intl.DateTimeFormat(env.editorLocale.lang.replaceAll("_", "-"), {
    dateStyle: "medium", timeStyle: "short", timeZone: env.editorLocale.tz,
  });
  function date(value: unknown): string {
    if (typeof value !== "string") throw new Error("Invalid attendance timestamp.");
    const parsed = new Date(value.replace(" ", "T") + "Z");
    return format.format(parsed);
  }

  // Per tab, user and company. An interrupted write can be recovered after reloading.
  const storageKey = `erp.hr.attendance.${env.userId}.${env.currentCompanyId}`;
  let pending = recover(sessionStorage, storageKey);
  let open = false, ready = false, busy = false, disposed = false;
  let next = "", page = "";
  const previous: string[] = [];
  const abort = new AbortController();
  const root = el("section", undefined, "hr-attendance");
  const clock = el("section", undefined, "hr-attendance-clock");
  const status = el("p");
  status.setAttribute("role", "status");
  const punch = button("", () => env.run(submit), "erp-button erp-button-primary");
  const history = el("section", undefined, "hr-attendance-history");
  const body = el("div");
  const navigation = el("div", undefined, "hr-attendance-pagination");
  const back = button("Previous", () => env.run(() => loadPage("previous")), "erp-button");
  const more = button("Next", () => env.run(() => loadPage("next")), "erp-button");
  const refresh = button("Refresh", () => env.run(reload), "erp-button");
  const alert = el("p");
  alert.setAttribute("role", "alert");
  navigation.append(back, more);
  history.append(el("h2", "My recent attendance"), body, navigation);
  clock.append(el("h2", "Attendance clock"), status, punch, alert);
  root.append(clock, history);
  env.host.append(root);
  env.controls.append(refresh);

  function controls() {
    punch.textContent = pending ? `Retry check-${pending.direction}` : open ? "Check out" : "Check in";
    punch.disabled = busy || (!pending && !ready);
    back.disabled = busy || !previous.length;
    more.disabled = busy || !next;
    refresh.disabled = busy;
  }
  async function fetchPage(cursor: string) {
    const response = object(await env.rpc.call("hr.attendance", "my_history", { after: cursor, limit: 20, context }, { signal: abort.signal }));
    if (!Array.isArray(response["rows"]) || response["rows"].length > 20 || typeof response["next"] !== "string") throw new Error("Invalid attendance history.");
    const table = el("table");
    const header = table.createTHead().insertRow();
    for (const label of ["Check-in", "Check-out"]) { const th = el("th", label); th.scope = "col"; header.append(th); }
    const tbody = table.createTBody();
    for (const item of response["rows"]) {
      const row = object(item), tr = tbody.insertRow();
      tr.insertCell().textContent = date(row["check_in"]);
      tr.insertCell().textContent = row["check_out"] === false || row["check_out"] === null ? "In progress" : date(row["check_out"]);
    }
    if (disposed) return;
    next = response["next"];
    body.replaceChildren(response["rows"].length ? table : el("p", "No attendance recorded yet."));
  }
  async function loadPage(direction: "next" | "previous") {
    const cursor = direction === "next" ? next : previous.at(-1);
    if (busy || cursor === undefined || (direction === "next" && !cursor)) return;
    busy = true; controls();
    try {
      await fetchPage(cursor);
      if (disposed) return;
      if (direction === "next") previous.push(page); else previous.pop();
      page = cursor;
    } finally { busy = false; controls(); }
  }
  async function read() {
    const reply = object(await env.rpc.call("hr.attendance", "my_status", { context }, { signal: abort.signal }));
    if (disposed) return;
    const stamp = reply["checked_in"];
    if (stamp !== null && typeof stamp !== "string") throw new Error("Invalid attendance status.");
    open = stamp !== null;
    ready = true;
    status.textContent = open ? `Checked in since ${date(stamp)}` : "Currently checked out";
    await fetchPage("");
    page = ""; previous.length = 0;
  }
  async function reload() {
    if (busy) return;
    busy = true; controls(); alert.textContent = "";
    try { await read(); } catch (err) { if (!disposed) alert.textContent = errorMessage(err); }
    finally { busy = false; controls(); }
  }
  async function submit() {
    if (busy || (!pending && !ready)) return;
    const intent = pending ?? { key: newRequestId(), direction: open ? "out" : "in" };
    sessionStorage.setItem(storageKey, JSON.stringify(intent));
    pending = intent; busy = true; controls(); alert.textContent = "";
    try {
      const reply = object(await env.rpc.call("hr.attendance", "punch", { direction: intent.direction, request_key: intent.key, context },
        { write: true, idempotencyKey: intent.key }));
      if (reply["direction"] !== intent.direction || !Number.isSafeInteger(reply["attendance_id"])) throw new Error("Invalid attendance acknowledgement.");
      sessionStorage.removeItem(storageKey); pending = null;
      ready = false;
      if (!disposed) await read();
    } catch (err) {
      // A lost response may follow a committed write. Keep its key and direction for retry.
      if (err instanceof ClientError && ["validation", "permission"].includes(err.kind)) {
        sessionStorage.removeItem(storageKey); pending = null; ready = false;
      }
      if (!disposed) alert.textContent = errorMessage(err);
    } finally { busy = false; controls(); }
  }
  await reload();
  return { dispose() { disposed = true; abort.abort(); root.remove(); refresh.remove(); } };
}
