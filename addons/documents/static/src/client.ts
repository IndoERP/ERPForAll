/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import {
  attachmentViewerFile,
  button,
  createFolderPanel,
  createDropzone,
  el,
  errorMessage,
  openDocumentViewer,
  readViewerLimits,
  loadPdfRenderer,
  registerClientAction,
  relatedId,
  icon,
  workspacePage,
  type ClientActionEnvironment,
  type ClientActionHandle,
  type WorkspaceRecord,
  type WorkspaceQuery,
} from "@erpforall/client";

export async function workspace(env: ClientActionEnvironment): Promise<ClientActionHandle> {
  const tr = (en: string, id: string) => (env.editorLocale.lang.startsWith("id") ? id : en);
  const company = env.currentCompanyId;
  if (!company) throw Error(tr("Choose a company.", "Pilih perusahaan."));
  const context = { allowed_company_ids: [company], active_test: false };
  let limits: ReturnType<typeof readViewerLimits> | undefined;
  let limitsUntil = 0;
  let rendererWarmup: number | undefined;
  function viewerLimits() {
    if (!limits || performance.now() >= limitsUntil) {
      limitsUntil = performance.now() + 30_000;
      limits = readViewerLimits(env.rpc);
    }
    return limits;
  }
  const root = el("section", undefined, "documents-workspace"),
    main = el("section"),
    details = el("aside");
  details.className = "document-details";
  details.hidden = true;
  const table = el("table"),
    body = el("tbody"),
    head = el("thead"),
    headings = el("tr");
  const pager = el("div", undefined, "document-pager"),
    summary = el("span");
  const search = el("input");
  search.type = "search";
  search.maxLength = 200;
  search.placeholder = tr("Search files", "Cari berkas");
  search.setAttribute("aria-label", search.placeholder);
  const scope = el("select");
  scope.setAttribute("aria-label", tr("Search in", "Cari dalam"));
  for (const [value, name] of [
    ["name", tr("Filename", "Nama berkas")],
    ["content", tr("Extracted text", "Teks hasil ekstraksi")],
  ])
    scope.add(new Option(name, value));
  const mode = el("select");
  mode.setAttribute("aria-label", tr("File status", "Status berkas"));
  mode.add(new Option(tr("Active files", "Berkas aktif"), "active"));
  mode.add(new Option(tr("Archive", "Arsip"), "archive"));
  mode.add(new Option(tr("Favorites", "Favorit"), "favorites"));
  mode.add(new Option(tr("File requests", "Permintaan berkas"), "requests"));
  let favorites: Set<number> | undefined;
  async function readFavorites() {
    const ids = await env.rpc.call("documents.document", "erp_favorites", { context });
    if (!Array.isArray(ids) || !ids.every(Number.isSafeInteger)) throw Error("Invalid favorites response.");
    favorites = new Set(ids as number[]);
    return favorites;
  }
  const limit = 50,
    selected = new Map<number, number>();
  let folder: number | null = null,
    offset = 0,
    ticket = 0,
    detailTicket = 0,
    total = 0,
    busy = false,
    disposed = false;
  const signal = new AbortController();
  const read = (
    model: string,
    domain: unknown[],
    fields: WorkspaceQuery["fields"],
    order: string,
    count: number,
    skip = 0,
  ) =>
    workspacePage(env.rpc, {
      model,
      domain,
      fields,
      order,
      limit: count,
      offset: skip,
      context,
      signal: signal.signal,
    });
  const call = (model: string, method: string, args: Record<string, unknown>) =>
    env.rpc.call(model, method, { ...args, context }, { write: true });
  function control(label: string, job: () => Promise<void>, primary = false) {
    return button(
      label,
      () =>
        env.run(async () => {
          if (busy || disposed) return;
          busy = true;
          try {
            await job();
          } finally {
            busy = false;
          }
        }),
      primary ? "erp-button erp-button-primary" : "erp-button",
    );
  }
  function reset() {
    offset = 0;
    selected.clear();
    details.hidden = true;
    detailTicket++;
    env.run(refresh);
  }
  const privateFolders = new Set<number>();
  const folders = createFolderPanel({
    title: tr("Folders", "Folder"),
    rootLabel: tr("All documents", "Semua dokumen"),
    moreLabel: tr("More folders", "Folder lainnya"),
    async children(parent, cursor) {
      const page = await read(
        "documents.folder",
        [
          ["active", "=", true],
          ["company_id", "=", company],
          ["parent_id", "=", parent ?? false],
        ],
        ["name", "private"],
        "name asc,id asc",
        60,
        cursor,
      );
      for (const record of page.records) {
        if (record["private"] === true) privateFolders.add(record.id);
        else privateFolders.delete(record.id);
      }
      return { items: page.records.map((r) => ({ id: r.id, name: String(r["name"]) })), total: page.total };
    },
    select(id) {
      folder = id;
      privateFolder.checked = id === null;
      privateFolder.disabled = id !== null;
      const isPrivate = id !== null && privateFolders.has(id);
      folderForm.hidden = isPrivate;
      sharing.hidden = !isPrivate;
      sharing.open = false;
      login.value = "";
      reset();
    },
    report(error) {
      if (!disposed) env.notice(errorMessage(error));
    },
  });
  const newFolder = el("input");
  newFolder.placeholder = tr("Folder name", "Nama folder");
  newFolder.setAttribute("aria-label", newFolder.placeholder);
  newFolder.maxLength = 255;
  const privateFolder = el("input");
  privateFolder.type = "checkbox";
  privateFolder.checked = true;
  const privacy = el("label", tr("Private folder", "Folder pribadi"));
  privacy.prepend(privateFolder);
  const create = control(tr("Create folder", "Buat folder"), async () => {
    const name = newFolder.value.trim();
    if (!name) {
      newFolder.focus();
      return;
    }
    await call("documents.folder", "create", {
      vals_list: [{ name, company_id: company, private: privateFolder.checked, parent_id: folder ?? false }],
    });
    newFolder.value = "";
    await folders.refresh();
  });
  const folderForm = el("div", undefined, "folder-create");
  folderForm.append(newFolder, privacy, create);
  const sharing = el("details");
  sharing.hidden = true;
  const login = el("input");
  login.type = "text";
  login.maxLength = 254;
  login.autocomplete = "off";
  login.placeholder = tr("Account login", "Login pengguna");
  login.setAttribute("aria-label", login.placeholder);
  const setReader = (enabled: boolean) => async () => {
    const target = login.value.trim();
    if (!target || !folder) {
      login.focus();
      return;
    }
    await call("documents.folder", "erp_share_reader", { ids: [folder], login: target, enabled });
    login.value = "";
    env.notice(enabled ? tr("Reader added.", "Akses baca diberikan.") : tr("Reader removed.", "Akses baca dicabut."));
  };
  const readers = el("div", undefined, "folder-create");
  readers.append(
    login,
    control(tr("Grant access", "Beri akses"), setReader(true)),
    control(tr("Revoke access", "Cabut akses"), setReader(false)),
  );
  sharing.append(el("summary", tr("Manage readers", "Kelola pembaca")), readers);
  folders.element.append(folderForm, sharing);
  const inputs = new Set<HTMLInputElement>();
  function upload(revision?: WorkspaceRecord, request?: WorkspaceRecord) {
    if (!folder && !revision && !request) {
      env.notice(tr("Open a destination folder first.", "Buka folder tujuan terlebih dahulu."));
      return;
    }
    const destination = folder,
      file = el("input");
    file.type = "file";
    file.multiple = !revision && !request;
    inputs.add(file);
    file.oncancel = () => {
      inputs.delete(file);
    };
    file.onchange = () => {
      inputs.delete(file);
      const files = Array.from(file.files ?? []);
      env.run(() => uploadFiles(files, destination, revision, request));
    };
    file.click();
  }
  async function uploadFiles(
    files: readonly File[],
    destination: number | null,
    revision?: WorkspaceRecord,
    request?: WorkspaceRecord,
  ) {
    if (!env.csrfToken) throw Error(tr("Sign in to upload.", "Masuk untuk mengunggah."));
    let completed = 0;
    try {
      for (const f of files) {
        const { upload_id } = await env.rpc.postAttachmentUpload(f, env.csrfToken, signal.signal);
        if (request) {
          await call("documents.request", "erp_submit", { ids: [request.id], name: f.name, upload_id });
          completed++;
          continue;
        }
        const args = revision
          ? {
              ids: [revision.id],
              expected_version_id: relatedId(revision["current_version_id"]),
              name: f.name,
              upload_id,
            }
          : { folder_id: destination, name: f.name, upload_id };
        await call("documents.document", revision ? "erp_add_version" : "erp_create_file", args);
        completed++;
      }
    } finally {
      if (!disposed) {
        if (completed) env.notice(tr("Files uploaded", "Berkas diunggah") + " · " + completed);
        await refresh();
      }
    }
  }
  const dropzone = createDropzone({
    target: main,
    signal: signal.signal,
    disabled: () => folder === null || mode.value !== "active",
    onDrop(event) {
      const files = Array.from(event.dataTransfer?.files ?? []),
        destination = folder;
      if (files.length && destination) env.run(() => uploadFiles(files, destination));
    },
  });
  dropzone.node.textContent = tr("Drop files into this folder", "Lepaskan berkas ke folder ini");
  main.append(dropzone.node);
  const toolbar = el("div", undefined, "document-tools");
  const mergeName = el("input");
  mergeName.value = "Merged.pdf";
  mergeName.setAttribute("aria-label", tr("Merged filename", "Nama PDF gabungan"));
  const merge = control(tr("Merge selected PDFs", "Gabungkan PDF terpilih"), async () => {
    await call("documents.version", "erp_pdf_merge", {
      version_ids: [...selected.values()],
      name: mergeName.value,
    });
    env.notice(tr("Merge queued.", "Penggabungan masuk antrean."));
    selected.clear();
    await refresh();
  });
  const selection = el("div", undefined, "document-tools");
  selection.append(mergeName, merge);
  selection.hidden = true;
  function updateSelection() {
    selection.hidden = selected.size < 2;
    merge.textContent = tr("Merge PDFs", "Gabungkan PDF") + " (" + selected.size + ")";
  }
  const uploadButton = button(tr("Upload files", "Unggah berkas"), () => upload(), "erp-button erp-button-primary");
  const newRequest = control(tr("Request a file", "Minta berkas"), async () => {
    await env.open({
      type: "ir.actions.act_window",
      res_model: "documents.request",
      views: [[false, "form"]],
      target: "current",
      context: { ...context, ...(folder ? { default_folder_id: folder } : {}) },
    });
  }, true);
  toolbar.append(search, scope, mode, uploadButton, newRequest);
  for (const label of ["", tr("File", "Berkas"), tr("Type", "Jenis"), tr("Size", "Ukuran")])
    headings.append(el("th", label));
  head.append(headings);
  table.append(head, body);
  const prev = button(
    tr("Previous", "Sebelumnya"),
    () => {
      offset = Math.max(0, offset - limit);
      env.run(refresh);
    },
    "erp-button",
  );
  const next = button(
    tr("Next", "Berikutnya"),
    () => {
      offset += limit;
      env.run(refresh);
    },
    "erp-button",
  );
  pager.append(prev, summary, next);
  main.append(toolbar, selection, table, pager);
  root.append(folders.element, main, details);
  env.host.append(root);
  const size = (n: unknown) =>
    typeof n === "number" ? (n >= 1048576 ? (n / 1048576).toFixed(1) + " MB" : Math.ceil(n / 1024) + " KB") : "—";
  async function inspect(row: WorkspaceRecord) {
    const seq = ++detailTicket;
    const history = await read(
      "documents.version",
      [["document_id", "=", row.id]],
      ["name", "sequence", "attachment_id", "mimetype", "file_size"],
      "sequence desc",
      50,
    );
    if (disposed || seq !== detailTicket) return;
    details.hidden = false;
    details.replaceChildren();
    const close = button(
      tr("Close", "Tutup"),
      () => {
        details.hidden = true;
        detailTicket++;
      },
      "erp-button",
    );
    const tools = el("div", undefined, "document-tools");
    tools.append(
      button(
        tr("Open record", "Buka detail"),
        () =>
          env.run(() =>
            env.open({
              type: "ir.actions.act_window",
              res_model: "documents.document",
              res_id: row.id,
              views: [[false, "form"]],
              target: "current",
            }),
          ),
        "erp-button",
      ),
    );
    if (mode.value !== "archive")
      tools.append(button(tr("New version", "Versi baru"), () => upload(row), "erp-button"));
    tools.append(
      control(mode.value !== "archive" ? tr("Archive", "Arsipkan") : tr("Restore", "Pulihkan"), async () => {
        await call("documents.document", "write", { ids: [row.id], vals: { active: mode.value === "archive" } });
        details.hidden = true;
        await refresh();
      }),
    );
    const saved = favorites ?? (await readFavorites());
    if (disposed || seq !== detailTicket) return;
    tools.append(
      control(
        saved.has(row.id)
          ? tr("Remove favorite", "Hapus dari favorit")
          : tr("Add to favorites", "Tambah ke favorit"),
        async () => {
          await call("documents.document", "erp_favorite", { ids: [row.id], enabled: !saved.has(row.id) });
          favorites = undefined;
          await refresh();
          await inspect(row);
        },
      ),
    );
    details.append(close, el("h2", String(row["name"])), tools, el("h3", tr("Version history", "Riwayat versi")));
    for (const version of history.records) {
      const group = el("section", undefined, "document-version"),
        bar = el("div", undefined, "document-tools");
      group.append(el("strong", "v" + String(version["sequence"]) + " · " + String(version["name"])));
      bar.append(control(tr("Version details", "Detail versi"), async () => {
        await env.open({ type: "ir.actions.act_window", res_model: "documents.version", res_id: version.id,
          views: [[false, "form"]], target: "current" });
      }));
      const attachment = relatedId(version["attachment_id"]);
      if (attachment) {
        const link = el("a", tr("Download", "Unduh"));
        link.href = "/erp/content/" + attachment + "?download=true";
        link.className = "erp-button";
        bar.append(link);
        const file = attachmentViewerFile({
          id: attachment,
          name: String(version["name"]),
          mimetype: String(version["mimetype"]),
        });
        if (file)
          bar.prepend(
            button(
              tr("Preview", "Pratinjau"),
              () => openDocumentViewer({ rpc: env.rpc, dialogs: env.messages.dialogs, limits: viewerLimits }, [file]),
              "erp-button",
            ),
          );
      }
      if (mode.value !== "archive") {
        const current = relatedId(row["current_version_id"]);
        if (current && version.id !== current)
          bar.append(
            control(tr("Restore this version", "Pulihkan versi ini"), async () => {
              await call("documents.version", "erp_restore_version", {
                ids: [version.id],
                expected_version_id: current,
              });
              details.hidden = true;
              await refresh();
            }),
          );
        bar.append(
          control(tr("Share link", "Tautan berbagi"), async () => {
            const path = await call("documents.version", "erp_share_public", {
              ids: [version.id],
              lifetime_seconds: 86400,
            });
            if (typeof path !== "string" || !path.startsWith("/erp/shared-file#"))
              throw Error("Invalid file link.");
            const copy = el("input");
            copy.readOnly = true;
            copy.value = location.origin + path;
            copy.setAttribute("aria-label", tr("Link valid for 24 hours", "Tautan berlaku 24 jam"));
            group.append(copy);
            copy.select();
          }),
          control(tr("Revoke links", "Cabut tautan"), async () => {
            await call("documents.version", "erp_revoke_public", { ids: [version.id] });
            await inspect(row);
          }),
        );
        if (/^(application\/pdf|image\/(jpeg|png))$/.test(String(version["mimetype"]))) {
          for (const structured of [false, true])
            bar.append(
              control(
                structured ? tr("Extract layout", "Ekstrak tata letak") : tr("Extract text", "Ekstrak teks"),
                async () => {
                  await call("documents.version", "erp_extract_text", { ids: [version.id], structured });
                  env.notice(tr("Extraction queued.", "Ekstraksi masuk antrean."));
                },
              ),
            );
        }
        if (version["mimetype"] === "application/pdf") {
          const pages = el("input");
          pages.placeholder = tr("Pages e.g. 1,2", "Halaman mis. 1,2");
          pages.setAttribute("aria-label", pages.placeholder);
          const selection = () => {
            const nums = pages.value.split(",").map((s) => Number(s.trim()));
            if (!nums.every((n) => Number.isSafeInteger(n) && n > 0))
              throw Error(tr("Enter positive page numbers.", "Masukkan nomor halaman positif."));
            return nums;
          };
          bar.append(
            pages,
            control(tr("Split every page", "Pisahkan semua halaman"), async () => {
              await call("documents.version", "erp_pdf_split", { ids: [version.id], groups: [] });
              env.notice(tr("Split queued.", "Pemisahan masuk antrean."));
            }),
            control(tr("Rotate 90°", "Putar 90°"), async () => {
              await call("documents.version", "erp_pdf_rotate", {
                ids: [version.id],
                pages: selection(),
                degrees: 90,
              });
              env.notice(tr("Rotation queued.", "Pemutaran masuk antrean."));
            }),
          );
        }
      }
      group.append(bar);
      details.append(group);
    }
  }
  async function requests(seq: number) {
    const domain: unknown[] = [["folder_id.company_id", "=", company]];
    if (folder) domain.push(["folder_id", "=", folder]);
    if (search.value.trim()) domain.push(["name", "ilike", search.value.trim()]);
    const docs = await read(
      "documents.request",
      domain,
      ["name", "state", "deadline", "folder_id"],
      "id desc",
      limit,
      offset,
    );
    if (disposed || seq !== ticket) return;
    body.replaceChildren();
    selection.hidden = true;
    for (const row of docs.records) {
      const line = el("tr"),
        name = el("td"),
        actions = el("td");
      actions.colSpan = 2;
      name.append(
        button(
          String(row["name"]),
          () =>
            env.run(() =>
              env.open({
                type: "ir.actions.act_window",
                res_model: "documents.request",
                res_id: row.id,
                views: [[false, "form"]],
                target: "current",
              }),
            ),
          "document-filename",
        ),
      );
      if (row["state"] === "open") {
        const assign = el("details");
        const assignee = el("input");
        assignee.maxLength = 254;
        assignee.placeholder = tr("Account login", "Login pengguna");
        assignee.setAttribute("aria-label", assignee.placeholder);
        assign.append(el("summary", tr("Assign request", "Tugaskan permintaan")), assignee,
          control(tr("Assign", "Tugaskan"), async () => {
            const target = assignee.value.trim();
            if (!target) {
              assignee.focus();
              return;
            }
            await call("documents.request", "erp_assign_user", { ids: [row.id], login: target });
            env.notice(tr("Request assigned.", "Permintaan ditugaskan."));
            await refresh();
          }));
        actions.append(
          button(tr("Submit file", "Serahkan berkas"), () => upload(undefined, row), "erp-button"),
          control(tr("Create upload link", "Buat tautan unggah"), async () => {
            const path = await call("documents.request", "erp_share_public", {
              ids: [row.id],
              lifetime_seconds: 86400,
            });
            if (typeof path !== "string" || !path.startsWith("/erp/shared-file#"))
              throw Error("Invalid upload link.");
            const output = el("input");
            output.readOnly = true;
            output.value = location.origin + path;
            output.setAttribute(
              "aria-label",
              tr("Upload link valid for 24 hours", "Tautan unggah berlaku 24 jam"),
            );
            actions.append(output);
            output.select();
          }),
          control(tr("Revoke links", "Cabut tautan"), async () => {
            await call("documents.request", "erp_revoke_public", { ids: [row.id] });
            await refresh();
          }),
          assign,
        );
      }
      line.append(el("td", String(row["state"])), name, actions);
      body.append(line);
    }
    if (!docs.records.length) {
      const line = el("tr"),
        cell = el("td", tr("No file requests.", "Tidak ada permintaan berkas."));
      cell.colSpan = 4;
      line.append(cell);
      body.append(line);
    }
    summary.textContent = docs.total
      ? offset + 1 + "–" + Math.min(offset + limit, docs.total) + " / " + docs.total
      : "0";
    prev.disabled = offset === 0;
    next.disabled = offset + limit >= docs.total;
  }
  async function refresh() {
    const seq = ++ticket,
      isRequests = mode.value === "requests";
    table.tHead!.hidden = isRequests;
    scope.hidden = isRequests;
    newRequest.hidden = !isRequests;
    uploadButton.hidden = mode.value !== "active";
    if (isRequests) {
      await requests(seq);
      return;
    }
    const active = mode.value !== "archive",
      domain: unknown[] = [
        ["active", "=", active],
        ["company_id", "=", company],
      ];
    if (folder) domain.push(["folder_id", "=", folder]);
    if (mode.value === "favorites") domain.push(["id", "in", Array.from(await readFavorites())]);
    const q = search.value.trim();
    if (q) {
      if (scope.value === "content") {
        if (q.length < 2) {
          body.replaceChildren();
          summary.textContent = tr("Enter at least two characters.", "Masukkan minimal dua karakter.");
          return;
        }
        domain.push(["current_version_id.extraction_ids.text", "ilike", q]);
      } else domain.push(["name", "ilike", q]);
    }
    const page = await read(
      "documents.document",
      domain,
      { name: {}, mimetype: {}, file_size: {}, current_version_id: { fields: { attachment_id: {} } } },
      "write_date desc,id desc",
      limit,
      offset,
    );
    if (disposed || seq !== ticket) return;
    body.replaceChildren();
    total = page.total;
    if (page.records.some((row) => row["mimetype"] === "application/pdf")) {
      // Warm only settings. Each preview reads its attachment under the current user's rights.
      if (rendererWarmup === undefined && typeof window.requestIdleCallback === "function") {
        rendererWarmup = window.requestIdleCallback(() => {
          // The viewer also reports import failures when a user opens a file.
          void loadPdfRenderer().catch(() => { rendererWarmup = undefined; });
        });
      }
      const pending = viewerLimits();
      void pending.catch(() => { if (limits === pending) limits = undefined; });
    }
    updateSelection();
    for (const row of page.records) {
      const line = el("tr"),
        check = el("input");
      check.type = "checkbox";
      check.checked = selected.has(row.id);
      const head = relatedId(row["current_version_id"]);
      check.disabled = row["mimetype"] !== "application/pdf" || !head;
      check.setAttribute("aria-label", tr("Select", "Pilih") + " " + String(row["name"]));
      check.onchange = () => {
        if (check.checked && head) selected.set(row.id, head);
        else selected.delete(row.id);
        updateSelection();
      };
      const cell = el("td"),
        name = el("td");
      cell.append(check);
      name.append(button(String(row["name"]), () => env.run(() => inspect(row)), "document-filename"));
      const version = row["current_version_id"];
      const attachment =
        version && typeof version === "object" && "attachment_id" in version
          ? relatedId(version.attachment_id)
          : undefined;
      if (attachment) {
        const file = attachmentViewerFile({
          id: attachment,
          name: String(row["name"]),
          mimetype: String(row["mimetype"]),
        });
        if (file) {
          const label = tr("Preview", "Pratinjau") + " " + String(row["name"]);
          const show = button(
            "",
            () => openDocumentViewer({ rpc: env.rpc, dialogs: env.messages.dialogs, limits: viewerLimits }, [file]),
            "document-quick-preview",
          );
          show.title = label;
          show.setAttribute("aria-label", label);
          show.append(icon("zoom-in"));
          name.prepend(show);
        }
      }
      line.append(cell, name, el("td", String(row["mimetype"] || "—")), el("td", size(row["file_size"])));
      body.append(line);
    }
    if (!page.records.length) {
      const cell = el("td", tr("No files in this selection.", "Tidak ada berkas dalam pilihan ini."));
      cell.colSpan = 4;
      const line = el("tr");
      line.append(cell);
      body.append(line);
    }
    summary.textContent = total ? offset + 1 + "–" + Math.min(offset + limit, total) + " / " + total : "0";
    prev.disabled = offset === 0;
    next.disabled = offset + limit >= total;
  }
  let timer: ReturnType<typeof setTimeout> | undefined;
  search.oninput = () => {
    clearTimeout(timer);
    timer = setTimeout(reset, 100);
  };
  scope.onchange = reset;
  mode.onchange = reset;
  try {
    await Promise.all([folders.refresh(), refresh()]);
  } catch (error) {
    if (!disposed) env.notice(errorMessage(error));
  }
  return {
    dispose() {
      disposed = true;
      clearTimeout(timer);
      if (rendererWarmup !== undefined) window.cancelIdleCallback(rendererWarmup);
      signal.abort();
      inputs.clear();
      folders.dispose();
      root.remove();
    },
  };
}
registerClientAction("documents.workspace", { create: workspace });
