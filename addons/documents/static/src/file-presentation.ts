/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { button, el, icon, type IconName } from "@erpforall/client";

type Translate = (en: string, id: string) => string;

export function fileType(name: string, mime: unknown, tr: Translate) {
  const extension = name.includes(".") ? name.split(".").pop()!.toUpperCase() : "";
  const type = typeof mime === "string" ? mime : "";
  if (type === "application/pdf") return { tone: "pdf", glyph: "file-text", label: "PDF" } as const;
  if (type.startsWith("image/")) return { tone: "image", glyph: "image", label: tr("Image", "Gambar") } as const;
  if (/spreadsheet|excel|csv/.test(type)) return { tone: "sheet", glyph: "layout-grid", label: tr("Spreadsheet", "Lembar kerja") } as const;
  if (/word|opendocument.text|^text\//.test(type)) return { tone: "text", glyph: "notepad-text", label: tr("Document", "Dokumen") } as const;
  return { tone: "other", glyph: "file-text", label: extension || tr("File", "Berkas") } as const;
}

export function fileMark(type: ReturnType<typeof fileType>) {
  const mark = el("span", undefined, "document-mark");
  mark.dataset["type"] = type.tone;
  mark.append(icon(type.glyph));
  return mark;
}

export function iconButton(label: string, glyph: IconName, action: () => void) {
  const item = button("", action, "document-icon-button");
  item.title = label;
  item.setAttribute("aria-label", label);
  item.append(icon(glyph));
  return item;
}
