/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { el, openWorkspacePdf, type ClientActionEnvironment } from "@erpforall/client";
import { action, dialog, field, group, input, select } from "./controls.js";
import type { LayoutStore, Revision } from "./store.js";
import type { Row } from "./layout.js";

interface Installed {
  report: string;
  model: string;
  name: string;
}
interface Part {
  id: string;
  label: string;
  kind: string;
  source: string;
  text: boolean;
  style: boolean;
  group?: string | null;
}
interface Template {
  series: string;
  name: string;
  model: string;
  digest: string;
  parts: Part[];
}
interface Change {
  text?: string;
  size?: number;
  bold?: boolean;
  color?: string;
}
interface Patch {
  schema: 1;
  digest: string;
  changes: Record<string, Change>;
  order?: Record<string, string[]>;
}
const target = "ir.actions.report";

export async function installed(env: ClientActionEnvironment, store: LayoutStore): Promise<void> {
  const context = { allowed_company_ids: [store.company] };
  const call = (method: string, args: Record<string, unknown> = {}) =>
    env.rpc.call("report.design", method, { ...args, context });
  const catalogue = (await call("erp_installed_reports")) as Installed[];
  const picker = dialog(
    "Edit existing report",
    "Select a report from the Print menu. Changes apply to documents of this company.",
  );
  const search = el("input");
  search.type = "search";
  search.placeholder = "Find a report or model";
  search.setAttribute("aria-label", "Filter installed reports");
  const list = el("div", undefined, "rd-library");
  search.oninput = () => {
    list.replaceChildren();
    for (const entry of catalogue) {
      if (![entry.name, entry.model, entry.report].join(" ").toLowerCase().includes(search.value.trim().toLowerCase()))
        continue;
      const choice = action(
        entry.name,
        () =>
          env.run(async () => {
            const template = (await call("erp_template_parts", { report: entry.report })) as Template;
            if (!picker.open) return;
            await edit(template, entry.report);
            picker.close();
          }),
        "file-text",
      );
      choice.append(el("small", entry.model + "  ·  " + entry.report));
      list.append(choice);
    }
    if (!list.childElementCount) list.append(el("p", "No matching reports available with your access."));
  };
  picker.append(search, list);
  search.dispatchEvent(new Event("input"));
  search.focus();

  async function edit(t: Template, report: string) {
    const history = async () =>
      (await env.rpc.call("report.design", "search_read", {
        domain: [
          ["target", "=", target],
          ["series", "=", t.series],
          ["company_id", "=", store.company],
        ],
        fields: ["id", "revision", "state", "create_date"],
        order: "revision desc",
        limit: 100,
        context,
      })) as Revision[];
    let versions = await history();
    const blank = (): Patch => ({ schema: 1, digest: t.digest, changes: {} });
    const read = async (v?: Revision): Promise<Patch> => {
      if (!v || v.state === "retired") return blank();
      const rows = (await env.rpc.call("report.design", "read", { ids: [v.id], fields: ["layout"], context })) as {
        layout: string;
      }[];
      if (!rows[0]) throw new Error("Revision unavailable.");
      return JSON.parse(rows[0].layout) as Patch;
    };
    let patch = await read(versions[0]);
    let saved = JSON.stringify(patch);
    const d = dialog(t.name, "Installed report · " + report + " · " + t.model);
    d.classList.add("rd-native");
    const status = el("span", undefined, "rd-status");
    status.setAttribute("role", "status");
    const warn = (message: string) => {
      status.textContent = message;
      status.classList.add("rd-warning");
    };
    if (patch.digest !== t.digest) {
      patch = blank();
      warn("The source has changed. Review these updated labels or restore the installed version.");
    }
    const dirty = () => JSON.stringify(patch) !== saved;
    const close = () => {
      if (!dirty() || window.confirm("Discard unsaved changes to this report?")) d.close();
    };
    d.querySelector("header button")?.replaceWith(action("Close", close, "x", "", true));
    d.oncancel = (e) => {
      e.preventDefault();
      close();
    };
    const rows = el("div", undefined, "rd-native-parts");
    const editor = el("div", undefined, "rd-native-editor");
    const tools = el("div", undefined, "rd-native-bar");
    const footer = el("div", undefined, "rd-native-bar");
    const filter = el("input");
    filter.type = "search";
    filter.placeholder = "Find titles, labels or fields";
    filter.setAttribute("aria-label", "Filter report content");
    let current = t.parts[0];
    const details = () => {
      const count = Object.keys(patch.changes).length + Object.keys(patch.order ?? {}).length;
      status.classList.remove("rd-warning");
      status.textContent =
        (dirty() ? "Unsaved" : versions[0] ? "v" + versions[0].revision + " · " + versions[0].state : "Original") +
        " · " +
        count +
        " changes";
    };
    const refresh = () => {
      rows.replaceChildren();
      let section = "";
      for (const p of t.parts) {
        const change = patch.changes[p.id] ?? {};
        const label = change.text ?? p.label;
        if (![p.kind, p.label, p.source, label].join(" ").toLowerCase().includes(filter.value.toLowerCase())) continue;
        if (p.source !== section) {
          rows.append(el("h3", p.source.replaceAll("_", " ")));
          section = p.source;
        }
        const btn = action(label, () => {
          current = p;
          refresh();
          properties();
        });
        btn.prepend(el("small", p.kind));
        if (p.id === current?.id) btn.classList.add("is-on");
        if (patch.changes[p.id]) btn.append(el("small", "Edited"));
        rows.append(btn);
      }
      if (!rows.childElementCount) rows.append(el("p", "No matching editable parts."));
    };
    const arrange = (name: string) => {
      const members = t.parts.filter((p) => p.group === name);
      if (members.length < 2) return;
      const ids = members.map((p) => p.id);
      const order = patch.order?.[name] ?? ids;
      const box = el("div", undefined, "rd-native-order");
      box.append(
        el("h3", "Information order"),
        el("p", "Drag a label to move its value and visibility rule together."),
      );
      const move = (a: number, b: number) => {
        if (a < 0 || a >= order.length || b < 0 || b >= order.length || a === b) return;
        const next = order.slice();
        next.splice(b, 0, ...next.splice(a, 1));
        patch.order ??= {};
        if (next.join() === ids.join()) delete patch.order[name];
        else patch.order[name] = next;
        if (!Object.keys(patch.order).length) delete patch.order;
        details();
        properties();
      };
      for (const [i, id] of order.entries()) {
        const item = members.find((p) => p.id === id)!;
        const label = patch.changes[id]?.text ?? item.label;
        const up = action("Move " + label + " up", () => move(i, i - 1));
        up.textContent = "↑";
        up.disabled = i === 0;
        const down = action("Move " + label + " down", () => move(i, i + 1));
        down.textContent = "↓";
        down.disabled = i === order.length - 1;
        const line = group(el("span", label), up, down);
        line.draggable = true;
        line.ondragstart = (e) => e.dataTransfer?.setData("application/x-erp-report-part", id);
        line.ondragover = (e) => {
          if (e.dataTransfer?.types.includes("application/x-erp-report-part")) {
            e.preventDefault();
            line.classList.add("rd-drop");
          }
        };
        line.ondragleave = () => line.classList.remove("rd-drop");
        line.ondrop = (e) => {
          e.preventDefault();
          line.classList.remove("rd-drop");
          move(order.indexOf(e.dataTransfer?.getData("application/x-erp-report-part") ?? ""), i);
        };
        box.append(line);
      }
      editor.append(box);
    };
    const properties = () => {
      editor.replaceChildren();
      const p = current;
      if (!p) {
        editor.append(el("p", "This report has no editable titles, labels or fields."));
        return;
      }
      const sample = el("div", undefined, "rd-native-sample");
      const show = () => {
        const change = patch.changes[p.id] ?? {};
        sample.textContent = change.text ?? p.label;
        sample.style.color = change.color ?? "";
        sample.style.fontWeight = change.bold === undefined ? "" : change.bold ? "700" : "400";
        sample.style.fontSize = (change.size ?? 12) + "pt";
      };
      const update = (change: Change) => {
        const result = { ...patch.changes[p.id], ...change };
        if (result.text === p.label) delete result.text;
        if (Object.values(result).every((x) => x === undefined)) delete patch.changes[p.id];
        else patch.changes[p.id] = result;
        show();
        refresh();
        details();
      };
      show();
      editor.append(el("h3", p.kind), sample, el("p", "Original · " + p.label));
      const change = patch.changes[p.id] ?? {};
      if (p.text) {
        const text = input(change.text ?? p.label, () => {});
        text.maxLength = 250;
        text.oninput = () => update({ text: text.value });
        editor.append(field("Printed text", text));
      } else editor.append(el("p", "The report reads this field from ERP. Its data binding is protected."));
      if (p.group) arrange(p.group);
      if (p.style) {
        const size = input(String(change.size ?? 12), () => {}, "range");
        size.min = "6";
        size.max = "48";
        size.step = "1";
        const caption = el("span", size.value + " pt");
        size.oninput = () => {
          caption.textContent = size.value + " pt";
          update({ size: Number(size.value) });
        };
        const bold = select(
          change.bold === undefined ? "" : String(change.bold),
          [
            ["", "Original weight"],
            ["true", "Bold"],
            ["false", "Regular"],
          ],
          (value) => update({ bold: value === "" ? undefined : value === "true" }),
        );
        const color = input(change.color ?? "#172b3d", (color) => update({ color }), "color");
        editor.append(group(field("Size", size), caption), group(field("Weight", bold), field("Ink", color)));
      }
      editor.append(
        action(
          "Reset this part",
          () => {
            delete patch.changes[p.id];
            refresh();
            properties();
            details();
          },
          "undo-2",
        ),
      );
    };
    function versionMenu() {
      const revisions = select(
        String(versions[0]?.id ?? 0),
        [
          ...versions.map((v) => [String(v.id), "v" + v.revision + " · " + v.state + " · " + v.create_date] as const),
          ["0", "Installed original"],
        ],
        (value) => {
          env.run(async () => {
            if (dirty() && !window.confirm("Discard edits and open this revision?")) {
              versionMenu();
              return;
            }
            const old = await read(versions.find((v) => String(v.id) === value));
            if (old.digest !== t.digest) {
              warn("This revision is based on a different source. Choose the installed original.");
              return;
            }
            patch = old;
            refresh();
            properties();
            details();
          });
        },
      );
      revisions.setAttribute("aria-label", "Source revision");
      tools.replaceChildren(filter, revisions);
    }
    async function save(state: Revision["state"]) {
      if (
        state !== "draft" &&
        !window.confirm(
          state === "retired"
            ? "Restore the original report for this company?"
            : "Publish these changes to the existing report for this company?",
        )
      )
        return;
      const next = state === "retired" ? blank() : patch;
      const data = {
        name: t.name.slice(0, 120),
        target,
        company_id: store.company,
        series: t.series,
        layout: JSON.stringify(next),
        revision: (versions[0]?.revision ?? 0) + 1,
        state,
      };
      d.inert = true;
      try {
        const ids = await env.rpc.call("report.design", "create", { vals_list: [data], context }, { write: true });
        if (!Array.isArray(ids) || ids.length !== 1) throw new Error("Check the revision before retrying.");
        saved = data.layout;
        patch = next;
        versions = await history();
        versionMenu();
        refresh();
        properties();
        details();
      } catch (e) {
        warn(e instanceof Error ? e.message : String(e));
      } finally {
        d.inert = false;
      }
    }
    filter.oninput = refresh;
    versionMenu();
    refresh();
    properties();
    if (!status.textContent) details();
    const panes = el("div", undefined, "rd-native-panes");
    panes.append(rows, editor);
    footer.append(
      status,
      action(
        "Preview PDF",
        () =>
          choosePreview(store, t.model, async (id) => {
            const raw = await call("erp_preview_template", { report, record_id: id, patch: JSON.stringify(patch) });
            if (typeof raw !== "string") throw new Error("Report preview unavailable.");
            const bytes = Uint8Array.from(atob(raw), (c) => c.charCodeAt(0));
            const pdf = await openWorkspacePdf(bytes.buffer);
            const dialogBox = dialog(t.name, "Preview · current edits");
            dialogBox.classList.add("rd-native-pdf");
            const canvas = el("canvas"),
              nav = el("span");
            let page = 1;
            const controller = new AbortController();
            dialogBox.addEventListener(
              "close",
              () => {
                controller.abort();
                void pdf.close();
              },
              { once: true },
            );
            const draw = async (n: number) => {
              page = n;
              nav.textContent = n + " / " + pdf.pages;
              back.disabled = next.disabled = true;
              const size = await pdf.size(n);
              await pdf.draw(n, canvas, Math.min(2, 1440 / size.width), 0, controller.signal);
              back.disabled = page === 1;
              next.disabled = page === pdf.pages;
            };
            const back = action("Previous", () => env.run(() => draw(page - 1)), "arrow-left"),
              next = action("Next", () => env.run(() => draw(page + 1)));
            dialogBox.append(group(back, nav, next), canvas);
            await draw(page);
          }),
        "printer",
      ),
      action("Restore original", () => void save("retired"), "undo-2"),
      action("Save draft", () => void save("draft"), "save"),
      action("Publish", () => void save("published"), "send", "rd-primary"),
    );
    d.append(tools, panes, footer);
  }
}

function choosePreview(store: LayoutStore, model: string, render: (id: number) => Promise<void>) {
  const d = dialog("Preview PDF", "Select a record of the current company. No changes will be saved.");
  const q = el("input");
  q.type = "search";
  q.placeholder = "Find a record";
  q.setAttribute("aria-label", "Find a record");
  const items = el("div", undefined, "rd-library"),
    notice = el("p");
  async function search() {
    try {
      const choices: Row[] = await store.candidates(model, q.value);
      items.replaceChildren();
      notice.textContent = choices.length ? "" : "No records found.";
      for (const row of choices)
        items.append(
          action(String(row["display_name"] || row["id"]), async () => {
            d.inert = true;
            notice.textContent = "Preparing PDF…";
            try {
              await render(Number(row["id"]));
              d.close();
            } catch (e) {
              notice.textContent = e instanceof Error ? e.message : String(e);
            } finally {
              d.inert = false;
            }
          }),
        );
    } catch (e) {
      notice.textContent = e instanceof Error ? e.message : String(e);
    }
  }
  q.onkeydown = (e) => {
    if (e.key === "Enter") void search();
  };
  d.append(
    group(
      q,
      action("Search", () => void search(), "search"),
    ),
    notice,
    items,
  );
  void search();
}
