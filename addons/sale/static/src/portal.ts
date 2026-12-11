/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import {
  button, el, errorMessage, newRequestId, registerClientAction, t,
  type ClientActionEnvironment, type ClientActionHandle,
} from "@erpforall/client";

interface Summary { id: number; name: string; state: string; total: string; currency: string }
interface Line { description: string; kind: string | null; quantity: string; unit: string | null; unit_price: string; discount: string; total: string }
interface Quote extends Summary {
  customer: string; lines: Line[]; terms: string; payment_terms: string | null; untaxed: string; tax: string;
  valid_until: string | null; signed_by: string | null; signed_on: string | null;
  online_signature: boolean; locked: boolean; expired: boolean; require_payment: boolean; revision: string;
}
interface Page { items: Summary[]; next: number | null }

function termsText(html: string): string {
  const template = document.createElement("template");
  template.innerHTML = html;
  for (const line of template.content.querySelectorAll("p,div,br,li")) line.append(document.createTextNode("\n"));
  return template.content.textContent?.trim() ?? "";
}

export async function quotations(env: ClientActionEnvironment): Promise<ClientActionHandle> {
  const abort = new AbortController();
  const root = el("section", undefined, "sale-portal"), content = el("div");
  const status = el("p");
  status.setAttribute("role", "status");
  root.append(status, content);
  env.host.append(root);
  const context = env.currentCompanyId ? { allowed_company_ids: [env.currentCompanyId] } : {};
  const read = (method: string, args: Record<string, unknown>) =>
    env.rpc.call("sale.order", method, { ...args, context }, { signal: abort.signal });
  let busy = false;
  async function run(job: () => Promise<void>, message = t("Loading quotations…")) {
    if (busy || abort.signal.aborted) return;
    busy = true;
    status.textContent = message;
    content.inert = true;
    try { await job(); status.textContent = ""; }
    catch (err) { if (!abort.signal.aborted) status.textContent = errorMessage(err); }
    finally { content.inert = false; busy = false; }
  }
  function control(label: string, job: () => Promise<void>) {
    return button(label, () => env.run(() => run(job)), "erp-button");
  }
  function address(id?: number) {
    const url = new URL(window.location.href);
    url.pathname = "/erp/action-" + env.action.id;
    if (id === undefined) url.searchParams.delete("active_id");
    else url.searchParams.set("active_id", String(id));
    history.replaceState(history.state, "", url.pathname + url.search);
  }
  const all = () => control(t("All quotations"), () => list(0));
  async function list(before: number) {
    const page = await read("portal_quotations", { before_id: before }) as Page;
    if (abort.signal.aborted) return;
    address();
    const rows = el("ul", undefined, "sale-portal-list");
    content.replaceChildren(el("h1", t("My Quotations")), rows);
    for (const q of page.items) {
      const item = el("li");
      item.append(control(q.name, () => detail(q.id)), el("span", q.total + " " + q.currency),
        el("span", q.state === "sale" ? t("Accepted") : t("Sent")));
      rows.append(item);
    }
    if (!page.items.length) content.append(el("p", t("No quotations to show.")));
    if (before) content.append(control(t("First page"), () => list(0)));
    const next = page.next;
    if (next) content.append(control(t("Older quotations"), () => list(next)));
  }
  async function detail(id: number) {
    const q = await read("portal_quotation", { order_id: id }) as Quote;
    if (abort.signal.aborted) return;
    address(id);
    content.replaceChildren(all(), el("h1", q.name));
    if (q.valid_until) content.append(el("p", t("Valid until") + " " + q.valid_until));
    const table = el("table");
    const head = table.createTHead().insertRow();
    for (const caption of [t("Description"), t("Quantity"), t("Unit price"), t("Discount"), t("Total")]) head.append(el("th", caption));
    const body = table.createTBody();
    for (const line of q.lines) {
      const row = body.insertRow();
      row.insertCell().textContent = line.description;
      if (line.kind) row.cells[0]!.colSpan = 5;
      else {
        row.insertCell().textContent = [line.quantity, line.unit].filter(Boolean).join(" ");
        row.insertCell().textContent = line.unit_price;
        row.insertCell().textContent = (line.discount || "0") + "%";
        row.insertCell().textContent = line.total;
      }
    }
    content.append(table);
    const amounts = el("dl");
    for (const [label, value] of [[t("Untaxed amount"), q.untaxed], [t("Tax"), q.tax], [t("Total"), q.total]] as const)
      amounts.append(el("dt", label), el("dd", value + " " + q.currency));
    content.append(amounts);
    if (q.payment_terms) content.append(el("p", t("Payment terms") + " · " + q.payment_terms));
    if (q.terms) content.append(el("h2", t("Terms and conditions")), el("p", termsText(q.terms), "sale-portal-terms"));
    if (q.state === "sale") {
      content.append(el("p", [t("Accepted"), q.signed_by, q.signed_on].filter(Boolean).join(" · ")));
    } else if (!q.online_signature || q.expired || q.locked || q.require_payment) {
      content.append(el("p", t("Contact your salesperson to continue with this quotation.")));
    } else {
      const form = el("form"), label = el("label"), agree = el("input");
      agree.type = "checkbox"; agree.required = true;
      label.append(agree, document.createTextNode(t("I accept the quotation and its terms.")));
      const sign = el("button", t("Sign and confirm"), "erp-button primary");
      sign.type = "submit";
      form.append(el("p", t("Signing as") + " " + q.customer), label, sign);
      const key = newRequestId();
      form.addEventListener("submit", event => {
        event.preventDefault();
        if (!agree.checked) return;
        env.run(() => run(async () => {
          await env.rpc.call("sale.order", "portal_accept_quotation",
            { order_id: id, revision: q.revision, accept_terms: true, context },
            { write: true, idempotencyKey: key, signal: abort.signal });
          await detail(id);
        }, t("Recording acceptance…")));
      });
      content.append(form, control(t("Refresh quotation"), () => detail(id)));
    }
  }
  content.append(all());
  const url = new URL(window.location.href);
  const hint = url.pathname === "/erp/action-" + env.action.id ? url.searchParams.get("active_id") : null;
  await run(() => hint && /^[1-9]\d*$/.test(hint) && Number.isSafeInteger(Number(hint)) ? detail(Number(hint)) : list(0));
  return { dispose() { abort.abort(); root.remove(); } };
}
registerClientAction("sale.my_quotations", { create: quotations });
