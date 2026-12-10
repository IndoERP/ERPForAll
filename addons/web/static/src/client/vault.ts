/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import type { DialogService } from "./dialog-service.js";
import { el } from "./dom.js";

const actions = {
  open: "Unlock for this session",
  lock: "Lock this session",
  redeem: "Accept an invitation",
  invite: "Invite a member",
  revoke: "Revoke a member",
  recover: "Use a recovery code",
  rotate: "Rotate the vault key",
  found: "Found the vault and seal existing fields",
} as const;
type Action = keyof typeof actions;

export function openVaultDialog(dialogs: DialogService, vault: string, title: string, steward: boolean, active: boolean, csrf: string, refresh: () => void): void {
  const form = el("form");
  const select = el("select");
  const options: Action[] = active ? ["open", "lock", "redeem"] : [];
  if (steward) options.push(...(active ? ["invite", "revoke", "recover", "rotate"] as const : ["found"] as const));
  for (const value of options) {
    const option = el("option", actions[value]);
    option.value = value;
    select.append(option);
  }
  const actionLabel = el("label", "Operation");
  actionLabel.append(select);
  const fields = el("div");
  const note = el("p");
  const status = el("p");
  status.setAttribute("role", "status");
  const result = el("pre");
  const submit = el("button", "Continue", "primary");
  submit.type = "submit";
  form.append(actionLabel, fields, note, submit, status, result);
  let busy = false;
  let changed = false;
  function render(): void {
    fields.replaceChildren();
    const action = select.value as Action;
    note.textContent = "";
    const field = (name: string, label: string, type: string): void => {
      const input = el("input");
      input.name = name;
      input.type = type;
      input.required = true;
      if (type === "number") { input.min = "1"; input.step = "1"; }
      else { input.autocomplete = action === "open" && name === "passphrase" ? "current-password" : "off"; input.spellcheck = false; }
      const wrapper = el("label", label);
      wrapper.append(input);
      fields.append(wrapper);
    };
    if (action === "invite" || action === "revoke") field("target", "Member user ID", "number");
    if (action === "recover" || action === "redeem") field("code", action === "recover" ? "Recovery code" : "Invitation code", "password");
    if (["open", "found", "redeem", "recover", "rotate"].includes(action)) field("passphrase", action === "open" ? "Vault passphrase" : "New vault passphrase (at least 12 bytes)", "password");
    if (action === "rotate") note.textContent = "Rotation queues a reseal job. Keep this session open until the job finishes, then unlock with your new passphrase.";
    if (action === "revoke") note.textContent = "Revocation closes this member’s vault sessions and cancels their outstanding job tickets.";
    if (!options.length) note.textContent = "A steward must found the vault before it can be opened.";
    submit.disabled = !options.length;
  }
  select.onchange = render;
  render();
  const dialog = dialogs.open({title, body: form, size: "sm", dismiss: () => !busy, onClose: () => {
    form.reset();
    result.replaceChildren();
    if (changed) refresh();
  }});
  form.onsubmit = async event => {
    event.preventDefault();
    if (busy || changed || !form.reportValidity()) return;
    busy = true;
    select.disabled = true;
    submit.disabled = true;
    const request: Record<string, string | number> = {vault, action: select.value};
    for (const input of fields.querySelectorAll("input")) {
      request[input.name] = input.name === "target" ? Number(input.value) : input.value;
      input.value = "";
    }
    status.textContent = "Submitting…";
    try {
      const response = await fetch("/erp/vault", { method: "POST", credentials: "same-origin", cache: "no-store", redirect: "error",
        headers: {"Content-Type": "application/json", "x-csrf-token": csrf}, body: JSON.stringify(request) });
      if (!response.ok) {
        status.textContent = response.status === 422 ? await response.text() : "The vault operation was refused. Check the credentials, membership and session.";
        return;
      }
      const receipt = await response.json() as {ok: boolean; job_id?: string; epoch?: number; code?: string; recovery_code?: string; invitations?: {user: number; code: string}[]};
      if (receipt.ok !== true) { status.textContent = "Unable to confirm the vault operation."; return; }
      changed = true;
      const lines: string[] = [];
      if (receipt.job_id) lines.push("Rotation job: " + receipt.job_id + " (target epoch " + receipt.epoch + ")");
      if (receipt.code) lines.push("Invitation code: " + receipt.code);
      if (receipt.recovery_code) lines.push("Recovery code: " + receipt.recovery_code);
      for (const invitation of receipt.invitations ?? []) lines.push("User " + invitation.user + ": " + invitation.code);
      if (lines.length) {
        status.textContent = receipt.job_id
          ? "The rotation is queued. Any codes below appear once and take effect when the job commits. Keep the recovery code offline and hand each invitation to its recipient."
          : "These codes appear once. Keep the recovery code offline and deliver each invitation privately.";
        result.textContent = lines.join("\n");
        fields.replaceChildren();
        select.disabled = true;
        submit.hidden = true;
      } else { busy = false; dialog.close(); }
    } catch {
      status.textContent = "The response was interrupted. Check the vault state before repeating the operation.";
    } finally {
      busy = false;
      select.disabled = changed;
      submit.disabled = changed;
    }
  };
}
