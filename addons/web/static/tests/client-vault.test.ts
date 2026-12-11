/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { afterEach, beforeAll, expect, test, vi } from "vitest";
import { DialogService } from "../src/client/dialog-service.js";
import { openVaultDialog } from "../src/client/vault.js";

// jsdom does not implement the native dialog methods used by DialogService.
beforeAll(() => {
  Object.defineProperty(HTMLDialogElement.prototype, "showModal", {
    configurable: true, value(this: HTMLDialogElement) { this.open = true; },
  });
  Object.defineProperty(HTMLDialogElement.prototype, "close", {
    configurable: true, value(this: HTMLDialogElement) { this.open = false; },
  });
});

afterEach(() => { vi.unstubAllGlobals(); document.body.replaceChildren(); });

test("unlock sends the passphrase only in the same-origin body and clears the input", async () => {
  const send = vi.fn().mockResolvedValue(new Response(JSON.stringify({ok: true})));
  vi.stubGlobal("fetch", send);
  const refresh = vi.fn();
  openVaultDialog(new DialogService(error => { throw error; }), "hr_payroll.payroll", "Payroll vault", false, true, "fixture", refresh);
  const form = document.querySelector<HTMLFormElement>("dialog form")!;
  expect([...form.querySelectorAll("option")].map(o => o.value)).toEqual(["open", "lock", "redeem"]);
  const phrase = form.querySelector<HTMLInputElement>("input[name=passphrase]")!;
  phrase.value = "fixture separate unlock phrase";
  form.requestSubmit();
  await vi.waitFor(() => expect(refresh).toHaveBeenCalledOnce());
  const [path, init] = send.mock.calls[0]!;
  expect(path).toBe("/erp/vault");
  expect(init.credentials).toBe("same-origin");
  expect(init.cache).toBe("no-store");
  expect(init.headers["x-csrf-token"]).toBe("fixture");
  expect(JSON.parse(init.body)).toEqual({action: "open", vault: "hr_payroll.payroll", passphrase: "fixture separate unlock phrase"});
  expect(phrase.value).toBe("");
});

test("only the steward sees founding and keeps the one-time recovery code until closing", async () => {
  vi.stubGlobal("fetch", vi.fn().mockResolvedValue(new Response(JSON.stringify({ok: true, recovery_code: "synthetic-recovery"}))));
  const refresh = vi.fn();
  openVaultDialog(new DialogService(error => { throw error; }), "hr_payroll.payroll", "Payroll vault", true, false, "fixture", refresh);
  const form = document.querySelector<HTMLFormElement>("dialog form")!;
  expect([...form.querySelectorAll("option")].map(o => o.value)).toEqual(["found"]);
  form.querySelector<HTMLInputElement>("input[name=passphrase]")!.value = "a separate fixture passphrase";
  form.requestSubmit();
  await vi.waitFor(() => expect(form.querySelector("pre")?.textContent).toContain("synthetic-recovery"));
  expect(refresh).not.toHaveBeenCalled();
});
