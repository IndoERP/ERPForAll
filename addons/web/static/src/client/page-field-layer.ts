/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { button, el } from "./dom.js";
import type { PdfDocument, PdfOpen } from "./pdf-document.js";

export interface PageFieldBox {
  key: string;
  x: number;
  y: number;
  width: number;
  height: number;
}
export async function loadPdfRenderer(): Promise<PdfOpen> {
  return (await import("./pdf-engine.js")).openPdf;
}
export async function openWorkspacePdf(data: ArrayBuffer): Promise<PdfDocument> {
  return (await loadPdfRenderer())(data);
}
/** Place normalized rectangles over a rendered page. Coordinates remain relative to the displayed crop box at every zoom. */
export function createPageFieldLayer(options: {
  label: string;
  add(x: number, y: number): void;
  select(key: string): void;
  update(key: string, box: PageFieldBox): void;
  title(box: PageFieldBox): string;
}) {
  const element = el("div", undefined, "erp-page-field-layer");
  element.setAttribute("role", "group");
  element.setAttribute("aria-label", options.label);
  Object.assign(element.style, { position: "absolute", inset: "0" });
  element.onclick = (event) => {
    if (event.target !== element) return;
    const rect = element.getBoundingClientRect();
    if (rect.width && rect.height)
      options.add((event.clientX - rect.left) / rect.width, (event.clientY - rect.top) / rect.height);
  };
  const clamp = (value: number, low: number, high: number) => Math.min(high, Math.max(low, value));
  function move(box: PageFieldBox, dx: number, dy: number, resize: boolean): PageFieldBox {
    if (resize)
      return {
        ...box,
        width: clamp(box.width + dx, 0.01, 1 - box.x),
        height: clamp(box.height + dy, 0.01, 1 - box.y),
      };
    return { ...box, x: clamp(box.x + dx, 0, 1 - box.width), y: clamp(box.y + dy, 0, 1 - box.height) };
  }
  function position(node: HTMLElement, box: PageFieldBox) {
    Object.assign(node.style, {
      left: box.x * 100 + "%",
      top: box.y * 100 + "%",
      width: box.width * 100 + "%",
      height: box.height * 100 + "%",
    });
  }
  function paint(boxes: readonly PageFieldBox[], active?: string) {
    element.replaceChildren();
    for (const box of boxes) {
      const field = button(options.title(box), () => options.select(box.key), "erp-page-field");
      field.setAttribute("aria-pressed", String(box.key === active));
      field.dataset["field"] = box.key;
      position(field, box);
      const handle = el("span", undefined, "erp-page-resize");
      handle.setAttribute("aria-hidden", "true");
      field.append(handle);
      field.onpointerdown = (event) => {
        if (event.button !== 0 || !event.isPrimary) return;
        const rect = element.getBoundingClientRect();
        if (!rect.width || !rect.height) return;
        const startX = event.clientX,
          startY = event.clientY,
          pointer = event.pointerId,
          resize = event.target === handle;
        let next = box,
          moved = false;
        field.setPointerCapture(pointer);
        field.onpointermove = (e) => {
          if (e.pointerId !== pointer) return;
          const dx = e.clientX - startX,
            dy = e.clientY - startY;
          if (!moved && Math.abs(dx) + Math.abs(dy) < 3) return;
          moved = true;
          next = move(box, dx / rect.width, dy / rect.height, resize);
          position(field, next);
        };
        const finish = (commit: boolean) => {
          field.onpointermove = null;
          field.onpointercancel = null;
          field.onpointerup = null;
          field.onlostpointercapture = null;
          if (field.hasPointerCapture(pointer)) field.releasePointerCapture(pointer);
          if (commit && moved) options.update(box.key, next);
          else position(field, box);
        };
        field.onpointerup = (e) => {
          if (e.pointerId === pointer) finish(true);
        };
        field.onlostpointercapture = field.onpointercancel = () => finish(false);
      };
      field.onkeydown = (event) => {
        const motion: Record<string, [number, number]> = {
          ArrowLeft: [-1, 0],
          ArrowRight: [1, 0],
          ArrowUp: [0, -1],
          ArrowDown: [0, 1],
        };
        const delta = motion[event.key];
        if (!delta) return;
        event.preventDefault();
        const next = move(box, delta[0] / 100, delta[1] / 100, event.shiftKey);
        options.update(box.key, next);
        (
          Array.from(element.children).find((child) => (child as HTMLElement).dataset["field"] === box.key) as
            HTMLElement | undefined
        )?.focus();
      };
      element.append(field);
    }
  }
  return { element, paint };
}
