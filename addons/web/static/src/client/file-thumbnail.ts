/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { el } from "./dom.js";
import { openWorkspacePdf } from "./page-field-layer.js";
import type { ViewerFile, ViewerLimits, ViewerServices } from "./document-viewer.js";

/** Read just the selected file. Changing selection cancels its page draw and releases the renderer. */
export async function showFileThumbnail(
  target: HTMLElement,
  file: ViewerFile,
  services: Pick<ViewerServices, "rpc" | "openPdf"> & { limits: () => Promise<ViewerLimits> },
  signal: AbortSignal,
): Promise<void> {
  if (signal.aborted) return;
  if (file.kind === "image") {
    const image = el("img");
    image.alt = "";
    image.src = file.url;
    await image.decode();
    if (!signal.aborted) target.replaceChildren(image);
    return;
  }
  const [limits, { blob }] = await Promise.all([services.limits(), services.rpc.getFile(file.url, "application/pdf")]);
  if (signal.aborted) return;
  const pdf = await (services.openPdf ?? openWorkspacePdf)(await blob.arrayBuffer());
  try {
    if (signal.aborted || pdf.pages > limits.maxPages) return;
    const { width, height } = await pdf.size(1);
    if (signal.aborted) return;
    const canvas = el("canvas");
    await pdf.draw(1, canvas, Math.min(540 / width, 360 / height), 0, signal);
    if (!signal.aborted) target.replaceChildren(canvas);
  } finally {
    await pdf.close();
  }
}
