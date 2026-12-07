/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import type { DebugItem } from "./debug-menu.js";
import type { View } from "./metadata.js";

/** A whitelist of already-admitted presentation metadata, never a record's values or raw context. */
export interface TechnicalScreen {
  readonly model: string;
  readonly actionId: number | null;
  readonly viewType: View["type"];
  readonly viewId: number | null;
  readonly registryVersion: string;
  readonly fields: readonly {
    readonly name: string;
    readonly type: string;
    readonly relation: string | null;
    readonly required: boolean;
    readonly readonly: boolean;
  }[];
}

export function describeTechnicalScreen(model: string, actionId: number | null, view: View, registryVersion: string): TechnicalScreen {
  return {
    model, actionId, viewType: view.type, viewId: view.id ?? null, registryVersion,
    fields: view.fields.map(field => ({
      name: field.name, type: field.kind, relation: field.relation,
      required: field.required, readonly: field.readonly
    }))
  };
}

/** Items share the same snapshot; copying never sends anything to the server or an AI service. */
export function technicalInspectorItems(screen: TechnicalScreen | undefined, recordId: number | undefined,
  copy: (value: string) => Promise<void>): DebugItem[] {
  if (!screen) return [];
  const context = JSON.stringify({ ...screen, recordId: recordId ?? null }, null, 2);
  return [
    {
      id: "erp.current-technical-screen", section: "ui", type: "component", sequence: 5,
      render: () => {
        const panel = document.createElement("div");
        panel.className = "debug-technical-inspector";
        const model = document.createElement("strong");
        model.textContent = screen.model;
        const label = document.createElement("p");
        label.textContent = `${screen.viewType} · View ${screen.viewId ?? "generated"} · Action ${screen.actionId ?? "related/generated"}`;
        const details = document.createElement("details");
        const summary = document.createElement("summary");
        summary.textContent = "Inspect current view and fields";
        const metadata = document.createElement("pre");
        metadata.setAttribute("aria-label", "Technical context");
        metadata.textContent = context;
        details.append(summary, metadata);
        panel.append(model, label, details);
        return { node: panel, dispose: () => panel.remove() };
      }
    },
    {
      id: "erp.copy-technical-context", section: "tools", description: "Copy Technical Context",
      icon: "clipboard-copy", sequence: 5, callback: () => copy(context)
    }
  ];
}
