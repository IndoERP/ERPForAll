/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import {
  button,
  ClientError,
  el,
  errorMessage,
  icon,
  registerListHeaderExtension,
  registerTranslations,
  t,
  type ListHeaderEnvironment,
  type ListHeaderHandle,
} from "@erpforall/client";

registerTranslations("id_ID", {
  "Upload PDF to sign": "Unggah PDF untuk ditandatangani",
  "Uploading PDF for signature…": "Mengunggah PDF untuk tanda tangan…",
  "Open signing editor": "Buka editor tanda tangan",
  "The request may have been created. Check Signing Requests before uploading again.": "Permintaan mungkin sudah dibuat. Periksa Permintaan Tanda Tangan sebelum mengunggah lagi.",
});

export function createUploadHeader(env: ListHeaderEnvironment): ListHeaderHandle {
  const creation = env.recordCreation;
  const element = el("div", undefined, "sign-list-upload");
  const controller = new AbortController();
  let busy = false;
  let uncertain = false;
  let saved: { action: unknown } | undefined;
  const handle = {
    element,
    async refresh() {},
    dispose() { controller.abort(); element.remove(); },
  };
  element.hidden = !creation;
  if (!creation) return handle;

  const input = el("input");
  input.type = "file";
  input.accept = "application/pdf,.pdf";
  input.hidden = true;
  const status = el("span", undefined, "sign-list-upload-status");
  status.setAttribute("role", "status");
  const begin = button("", () => {
    if (busy || uncertain) return;
    if (saved) void openSaved();
    else input.click();
  }, "erp-button erp-button-normal sign-list-upload-button");
  const setButton = () => {
    begin.replaceChildren(
      icon(saved ? "pen-tool" : "plus"),
      saved ? t("Open signing editor") : t("Upload PDF to sign"),
    );
    begin.disabled = busy || uncertain;
  };
  const setStatus = (message: string, failed = false) => {
    status.textContent = message;
    status.dataset["tone"] = failed ? "error" : "status";
  };
  const openSaved = async () => {
    if (!saved || controller.signal.aborted) return;
    busy = true;
    setButton();
    try {
      await creation.open(saved.action);
      if (!controller.signal.aborted) saved = undefined;
    } catch (error) {
      if (!controller.signal.aborted) setStatus(errorMessage(error), true);
    } finally {
      busy = false;
      if (!controller.signal.aborted) setButton();
    }
  };

  input.onchange = async () => {
    const file = input.files?.[0];
    input.value = "";
    if (!file || busy || uncertain || controller.signal.aborted) return;
    busy = true;
    setButton();
    setStatus(t("Uploading PDF for signature…"));
    try {
      const { upload_id } = await creation.upload(file, controller.signal);
      if (controller.signal.aborted) return;
      const context = { ...env.context, allowed_company_ids: [creation.companyId] };
      const action = await env.rpc.call(env.model, "erp_create_from_upload", {
        context,
        name: file.name,
        upload_id,
      }, { write: true });
      if (controller.signal.aborted) return;
      setStatus("");
      saved = { action };
      await openSaved();
    } catch (error) {
      if (controller.signal.aborted) return;
      uncertain = error instanceof ClientError && error.kind === "ambiguous";
      setStatus(uncertain
        ? t("The request may have been created. Check Signing Requests before uploading again.")
        : errorMessage(error), true);
    } finally {
      busy = false;
      if (!controller.signal.aborted) setButton();
    }
  };
  setButton();
  element.append(begin, input, status);
  return handle;
}

registerListHeaderExtension("sign.upload_request", { model: "sign.request", create: createUploadHeader });
