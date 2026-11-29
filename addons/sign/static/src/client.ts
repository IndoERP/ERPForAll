/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import {
  button,
  createPageFieldLayer,
  el,
  errorMessage,
  openWorkspacePdf,
  registerClientAction,
  relatedId,
  workspacePage,
  type ClientActionEnvironment,
  type ClientActionHandle,
  type PageFieldBox,
  type PdfDocument,
} from "@erpforall/client";

import { batchFromRows } from "./batch.js";

interface Field extends PageFieldBox {
  page: number;
  role: string;
  kind: string;
  required: boolean;
  options?: string[];
}
interface Recipient {
  name: string;
  email: string;
  role: string;
  sequence: number;
}
interface Source {
  id: number;
  name: string;
  attachment: number;
  fields: Field[];
}
const kinds = ["signature", "initials", "text", "date", "checkbox", "selection", "radio", "stamp"] as const;
export async function editor(env: ClientActionEnvironment): Promise<ClientActionHandle> {
  const tr = (en: string, id: string) => (env.editorLocale.lang.startsWith("id") ? id : en);
  const template = env.action.params["template"] !== undefined;
  const owner = relatedId(env.action.params[template ? "template" : "request"]),
    company = env.currentCompanyId;
  if (!owner || !company)
    throw Error(
      tr(
        "Select a saved request or template and a company.",
        "Pilih permintaan atau templat tersimpan serta perusahaan.",
      ),
    );
  const context = { allowed_company_ids: [company] },
    model = template ? "sign.template" : "sign.request";
  const controller = new AbortController(),
    sources: Source[] = [],
    recipients: Recipient[] = [];
  const changed = new Set<number>();
  let recipientChanged = false,
    busy = false,
    disposed = false,
    serial = 0,
    drawing: AbortController | undefined,
    pdf: PdfDocument | undefined;
  let source: Source | undefined,
    page = 1,
    zoom = 1,
    active = "",
    pendingPdf = false;
  const text = (label: string, value = "") => {
    const input = el("input");
    input.value = value;
    input.setAttribute("aria-label", label);
    input.placeholder = label;
    return input;
  };
  const call = (method: string, args: Record<string, unknown>) =>
    env.rpc.call(model, method, { ids: [owner], context, ...args }, { write: true });
  const root = el("section", undefined, "sign-editor"),
    header = el("div", undefined, "sign-editor-toolbar"),
    side = el("aside"),
    viewer = el("section");
  const select = el("select"),
    kind = el("select"),
    role = text(tr("Field role", "Peran bidang"), "signer"),
    choices = text(tr("Choices, comma-separated", "Pilihan, pisahkan dengan koma"));
  select.setAttribute("aria-label", tr("PDF document", "Dokumen PDF"));
  kind.setAttribute("aria-label", tr("Field type", "Jenis bidang"));
  const names: Record<string, string> = {
    signature: tr("Signature", "Tanda tangan"),
    initials: tr("Initials", "Paraf"),
    text: tr("Text", "Teks"),
    date: tr("Date", "Tanggal"),
    checkbox: tr("Checkbox", "Kotak centang"),
    selection: tr("Selection", "Pilihan"),
    radio: tr("Radio group", "Pilihan tunggal"),
    stamp: tr("Stamp", "Stempel"),
  };
  for (const k of kinds) kind.add(new Option(names[k], k));
  const required = el("input");
  required.type = "checkbox";
  required.checked = true;
  const requiredLabel = el("label", tr("Required", "Wajib"));
  requiredLabel.prepend(required);
  const pageLabel = el("span"),
    status = el("p");
  status.setAttribute("role", "status");
  const surface = el("div", undefined, "sign-pdf-surface"),
    canvas = el("canvas"),
    reader = el("div", undefined, "sign-pdf-scroll");
  const roleList = el("div", undefined, "sign-recipients"),
    fieldsList = el("div", undefined, "sign-field-list");
  const updateStatus = (s: string) => {
    if (!disposed) status.textContent = s;
  };
  const generic = (label: string, action: () => Promise<void>, primary = false) =>
    button(
      label,
      () =>
        env.run(async () => {
          if (busy) return;
          busy = true;
          try {
            await action();
          } finally {
            busy = false;
          }
        }),
      primary ? "erp-button erp-button-primary" : "erp-button",
    );
  function paint() {
    const fields = source?.fields.filter((f) => f.page === page) ?? [];
    layer.paint(fields, active);
    fieldsList.replaceChildren();
    for (const f of fields)
      fieldsList.append(
        button(
          (names[f.kind] ?? f.kind) + " · " + f.role,
          () => {
            selectField(f.key);
          },
          "erp-button",
        ),
      );
  }
  function selectField(key: string) {
    const value = source?.fields.find((f) => f.key === key);
    if (!value) return;
    active = key;
    kind.value = value.kind;
    role.value = value.role;
    required.checked = value.required;
    choices.value = value.options?.join(", ") ?? "";
    toggleOptions();
    paint();
  }
  function toggleOptions() {
    choices.hidden = !(kind.value === "selection" || kind.value === "radio");
  }
  function properties() {
    const r = role.value.trim();
    if (!/^[a-zA-Z0-9_-]{1,48}$/.test(r))
      throw Error(
        tr(
          "Enter a role using letters, numbers, dash or underscore.",
          "Isi peran dengan huruf, angka, tanda hubung, atau garis bawah.",
        ),
      );
    const options = choices.hidden ? [] : choices.value.split(",").map((x) => x.trim());
    if (
      !choices.hidden &&
      (options.length < 2 || options.some((v) => !v) || new Set(options).size !== options.length)
    )
      throw Error(tr("Enter at least two distinct choices.", "Masukkan minimal dua pilihan berbeda."));
    return { role: r, required: required.checked, kind: kind.value, options };
  }
  function add(x: number, y: number) {
    if (!source || !pdf || pendingPdf) return;
    const f: Field = {
      ...properties(),
      key: "field_" + crypto.randomUUID().slice(0, 8),
      page,
      x: Math.max(0, Math.min(0.77, x)),
      y: Math.max(0, Math.min(0.94, y)),
      width: 0.23,
      height: 0.06,
    };
    source.fields.push(f);
    changed.add(source.id);
    active = f.key;
    paint();
  }
  const layer = createPageFieldLayer({
    label: tr("PDF fields", "Bidang PDF"),
    add(x, y) {
      try {
        add(x, y);
      } catch (error) {
        env.notice(errorMessage(error));
      }
    },
    select: selectField,
    title(box) {
      const f = source?.fields.find((f) => f.key === box.key);
      return f ? (names[f.kind] ?? f.kind) + " · " + f.role : box.key;
    },
    update(key, box) {
      if (!source) return;
      const f = source.fields.find((f) => f.key === key);
      if (!f) return;
      Object.assign(f, box);
      changed.add(source.id);
      active = key;
      paint();
    },
  });
  function changeProperties() {
    if (!source || !active) return;
    const f = source.fields.find((f) => f.key === active);
    if (!f) return;
    Object.assign(f, properties());
    changed.add(source.id);
    paint();
  }
  kind.onchange = toggleOptions;
  toggleOptions();
  function nav(label: string, fn: () => void) {
    return button(label, fn, "erp-button");
  }
  async function draw() {
    const doc = pdf;
    if (!doc) return;
    drawing?.abort();
    const token = new AbortController();
    drawing = token;
    pendingPdf = true;
    layer.element.hidden = true;
    try {
      const target = page,
        size = await doc.size(target);
      if (token.signal.aborted || disposed) return;
      const w = Math.max(240, Math.min(820, reader.clientWidth || 720)) * zoom;
      const next = el("canvas");
      await doc.draw(target, next, (w / size.width) * (window.devicePixelRatio || 1), 0, token.signal);
      if (token.signal.aborted || disposed) return;
      canvas.width = next.width;
      canvas.height = next.height;
      canvas.getContext("2d")?.drawImage(next, 0, 0);
      surface.style.width = w + "px";
      surface.style.aspectRatio = size.width + "/" + size.height;
      pageLabel.textContent = target + " / " + doc.pages + " · " + Math.round(zoom * 100) + "%";
      paint();
      layer.element.hidden = false;
    } catch (error) {
      if (!token.signal.aborted) throw error;
    } finally {
      if (drawing === token) pendingPdf = false;
    }
  }
  async function view(id: number) {
    const ticket = ++serial;
    drawing?.abort();
    const old = pdf;
    pdf = undefined;
    if (old) await old.close();
    if (ticket !== serial || disposed) return;
    source = sources.find((s) => s.id === id);
    page = 1;
    zoom = 1;
    active = "";
    paint();
    surface.hidden = true;
    if (!source) {
      pageLabel.textContent = "";
      updateStatus(tr("Add a PDF to place signing fields.", "Tambahkan PDF untuk menempatkan bidang."));
      return;
    }
    updateStatus(tr("Opening PDF…", "Membuka PDF…"));
    const { blob } = await env.rpc.getFile("/erp/content/" + source.attachment, "application/pdf");
    if (ticket !== serial || disposed) return;
    const opened = await openWorkspacePdf(await blob.arrayBuffer());
    if (ticket !== serial || disposed) {
      await opened.close();
      return;
    }
    if (opened.pages > 1000) {
      await opened.close();
      throw Error(tr("PDF exceeds 1,000 pages.", "PDF melebihi 1.000 halaman."));
    }
    pdf = opened;
    surface.hidden = false;
    updateStatus("");
    await draw();
  }
  function recipientRows() {
    roleList.replaceChildren();
    recipients.forEach((r, i) => {
      const row = el("fieldset"),
        legend = el("legend", tr("Recipient", "Penerima") + " " + (i + 1));
      row.append(legend);
      for (const [key, label] of [
        ["name", tr("Full name", "Nama lengkap")],
        ["email", tr("Email", "Email")],
        ["role", tr("Role", "Peran")],
        ["sequence", tr("Signing order", "Urutan tanda tangan")],
      ] as const) {
        const input = text(label, String(r[key]));
        input.type = key === "email" ? "email" : key === "sequence" ? "number" : "text";
        if (key === "sequence") {
          input.min = "1";
          input.max = "32";
        }
        input.oninput = () => {
          recipientChanged = true;
          if (key === "sequence") r.sequence = Number(input.value);
          else r[key] = input.value;
        };
        row.append(input);
      }
      row.append(
        nav(tr("Remove recipient", "Hapus penerima"), () => {
          recipients.splice(i, 1);
          recipientChanged = true;
          recipientRows();
        }),
      );
      roleList.append(row);
    });
  }
  async function save() {
    if (recipientChanged) {
      await call("erp_set_recipients", { recipients });
      recipientChanged = false;
    }
    for (const id of Array.from(changed)) {
      const doc = sources.find((s) => s.id === id);
      if (!doc) throw Error("Missing draft PDF.");
      await call("erp_set_fields", { document_id: id, fields: doc.fields });
      changed.delete(id);
    }
    updateStatus(tr("Draft saved.", "Draf tersimpan."));
  }
  const read = (m: string, domain: unknown[], fields: string[], limit: number) =>
    workspacePage(env.rpc, {
      model: m,
      domain,
      fields,
      limit,
      context,
      order: "id asc",
      signal: controller.signal,
    });
  async function load(preferred?: number) {
    const [docs, people] = await Promise.all([
      read(
        "sign.document",
        [[template ? "template_id" : "request_id", "=", owner]],
        ["name", "source_attachment_id", "fields"],
        12,
      ),
      template
        ? Promise.resolve({ records: [] })
        : read("sign.recipient", [["request_id", "=", owner]], ["name", "email", "role", "sequence"], 32),
    ]);
    if (disposed) return;
    sources.splice(0);
    select.replaceChildren();
    for (const row of docs.records) {
      const a = relatedId(row["source_attachment_id"]);
      const values = row["fields"];
      if (!a || !Array.isArray(values)) throw Error("Invalid signing document.");
      sources.push({
        id: row.id,
        name: String(row["name"]),
        attachment: a,
        fields: structuredClone(values) as Field[],
      });
      select.add(new Option(String(row["name"]), String(row.id)));
    }
    recipients.splice(0);
    for (const r of people.records)
      recipients.push({
        name: String(r["name"]),
        email: String(r["email"]),
        role: String(r["role"]),
        sequence: Number(r["sequence"]),
      });
    recipientRows();
    const id = preferred ?? sources[0]?.id ?? 0;
    select.value = String(id);
    await view(id);
  }
  select.onchange = () => env.run(() => view(Number(select.value)));
  const file = el("input");
  file.type = "file";
  file.accept = "application/pdf,.pdf";
  file.hidden = true;
  file.onchange = () =>
    env.run(async () => {
      const f = file.files?.[0];
      if (!f || busy) return;
      busy = true;
      try {
        if (!env.csrfToken) throw Error("Missing upload session.");
        await save();
        const staged = await env.rpc.postAttachmentUpload(f, env.csrfToken, controller.signal);
        const id = await call("erp_add_document", { name: f.name, upload_id: staged.upload_id });
        await load(relatedId(id));
      } finally {
        file.value = "";
        busy = false;
      }
    });
  header.append(
    select,
    file,
    nav(tr("Add PDF", "Tambah PDF"), () => file.click()),
    generic(tr("Save draft", "Simpan draf"), save, !template),
  );
  if (!template)
    header.append(
      generic(
        tr("Send for signature", "Kirim untuk ditandatangani"),
        async () => {
          await save();
          await call("action_send", {});
          await env.open({
            type: "ir.actions.act_window",
            res_model: model,
            res_id: owner,
            views: [[false, "form"]],
            target: "current",
          });
        },
        true,
      ),
    );
  const tools = el("div", undefined, "sign-editor-toolbar");
  tools.append(
    nav("−", () => {
      zoom = Math.max(0.5, zoom - 0.25);
      env.run(draw);
    }),
    nav("+", () => {
      zoom = Math.min(2, zoom + 0.25);
      env.run(draw);
    }),
    nav(tr("Previous page", "Halaman sebelumnya"), () => {
      if (page > 1) {
        page--;
        env.run(draw);
      }
    }),
    pageLabel,
    nav(tr("Next page", "Halaman berikut"), () => {
      if (pdf && page < pdf.pages) {
        page++;
        env.run(draw);
      }
    }),
  );
  surface.append(canvas, layer.element);
  reader.append(surface);
  viewer.append(tools, reader);
  side.append(
    el("h2", tr("PDF fields", "Bidang PDF")),
    kind,
    role,
    choices,
    requiredLabel,
    el(
      "p",
      tr(
        "Click the page to place a field. Use the arrow keys to move it, or Shift and arrows to resize.",
        "Klik halaman untuk menaruh bidang. Gunakan tombol panah untuk memindahkan, atau Shift dan panah untuk mengubah ukuran.",
      ),
    ),
    generic(tr("Add field", "Tambah bidang"), async () => add(0.1, 0.1)),
    generic(tr("Apply to selected", "Terapkan ke pilihan"), async () => changeProperties()),
    nav(tr("Remove field", "Hapus bidang"), () => {
      if (source && active) {
        source.fields = source.fields.filter((f) => f.key !== active);
        active = "";
        changed.add(source.id);
        paint();
      }
    }),
    fieldsList,
  );
  if (!template)
    side.append(
      el("h2", tr("Recipients", "Penerima")),
      roleList,
      nav(tr("Add recipient", "Tambah penerima"), () => {
        recipients.push({
          name: "",
          email: "",
          role: recipients.length ? "signer_" + (recipients.length + 1) : "signer",
          sequence: recipients.length + 1,
        });
        recipientChanged = true;
        recipientRows();
      }),
    );
  if (template) {
    const panel = el("details"),
      caption = el("summary", tr("Prepare a batch", "Siapkan permintaan massal"));
    const instructions = el(
      "p",
      tr(
        "Paste five spreadsheet columns per recipient in this order — request, name, email, role, signing order. Repeat the request name for additional signers.",
        "Tempel lima kolom per penerima dengan urutan permintaan, nama, email, peran, dan urutan tanda tangan. Ulangi nama permintaan untuk penerima berikutnya.",
      ),
    );
    const rows = el("textarea");
    rows.rows = 6;
    rows.setAttribute("aria-label", tr("Recipient rows", "Baris penerima"));
    const days = text(tr("Validity in days", "Masa berlaku (hari)"), "30");
    days.type = "number";
    days.min = "1";
    days.max = "90";
    const result = el("ul");
    result.setAttribute("aria-live", "polite");
    async function batch(send: boolean) {
      const requests = batchFromRows(rows.value, Number(days.value));
      await save();
      const data = await call("erp_prepare_batch", { requests, send });
      if (!Array.isArray(data)) throw Error("Invalid batch response.");
      result.replaceChildren();
      const failed = new Set<string>();
      for (const record of data) {
        const r = requests[Number(record.row) - 1];
        if (!r) throw Error("Invalid batch row.");
        const line = el("li");
        if (record.status === "refused") {
          failed.add(r.name);
          line.textContent = r.name + " · " + String(record.message);
        } else
          line.append(
            nav(r.name + " · " + String(record.status), () =>
              env.run(() =>
                env.open({
                  type: "ir.actions.act_window",
                  res_model: "sign.request",
                  res_id: record.request,
                  views: [[false, "form"]],
                  target: "current",
                }),
              ),
            ),
          );
        result.append(line);
      }
      rows.value = rows.value
        .split(/\r?\n/)
        .filter((line) => failed.has(line.split("\t")[0]?.trim() ?? ""))
        .join("\n");
    }
    panel.append(
      caption,
      instructions,
      rows,
      days,
      generic(tr("Create batch drafts", "Buat draf massal"), () => batch(false)),
      generic(tr("Send invitations", "Kirim undangan"), () => batch(true)),
      result,
    );
    side.append(panel);
  }
  root.append(header, status, viewer, side);
  env.host.append(root);
  try {
    await load();
  } catch (error) {
    updateStatus(errorMessage(error));
  }
  return {
    edits: {
      busy: () => busy,
      dirty: () => recipientChanged || !!changed.size,
      save,
      discard() {
        changed.clear();
        recipientChanged = false;
        env.run(() => load());
      },
    },
    dispose() {
      disposed = true;
      serial++;
      controller.abort();
      drawing?.abort();
      if (pdf) void pdf.close().catch((e) => env.notice(errorMessage(e)));
      root.remove();
    },
  };
}
registerClientAction("sign.editor", { create: editor });
