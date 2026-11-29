/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { ClientError, registerFieldWidget, resolveFieldWidget, t, type WidgetEnvironment } from "@erpforall/client";

export function staffPicker(env: WidgetEnvironment) {
  const directory = env.values?.["directory"];
  const supplied: unknown = typeof directory === "string" ? JSON.parse(directory) : null;
  if (!Array.isArray(supplied) || !supplied.every(pair =>
    Array.isArray(pair) && pair.length === 2 && pair.every(value => typeof value === "string")
  )) {
    throw new ClientError("validation", t("Open the agent picker from a ticket, team, or routing tag."));
  }
  const choices = supplied as [string, string][];
  return resolveFieldWidget("selection", "form").render({
    ...env, field: { ...env.field, kind: "selection", widget: "selection", selection: choices },
  });
}

registerFieldWidget("helpdesk.agent_picker", { kinds: ["char"], render: staffPicker });
