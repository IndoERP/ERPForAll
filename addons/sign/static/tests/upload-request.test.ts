/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { expect, it, vi } from "vitest";
import { ClientError, type ListHeaderEnvironment } from "@erpforall/client";
import { createUploadHeader } from "../src/upload-request.js";

const editorAction = {
  type: "ir.actions.client",
  name: "Edit Signing Request",
  tag: "sign.editor",
  params: { request: 41 },
  target: "current",
};

function headerFixture() {
  const events: string[] = [];
  const upload = vi.fn(async (_file: File, _signal: AbortSignal) => {
    events.push("upload");
    return { upload_id: "staged-fixture" };
  });
  const create = vi.fn(async () => {
    events.push("create");
    return editorAction;
  });
  const open = vi.fn(async (_result: unknown) => {
    events.push("open");
  });
  const env = {
    model: "sign.request",
    title: "Signing Requests",
    rpc: { call: create },
    context: { allowed_company_ids: [7, 8] },
    recordCreation: { companyId: 7, upload, open },
  } as unknown as ListHeaderEnvironment;
  const header = createUploadHeader(env);
  const input = header.element.querySelector("input")!;
  const button = header.element.querySelector("button")!;
  const choose = (files: File[]) => {
    Object.defineProperty(input, "files", { value: files, configurable: true });
    return input.onchange?.(new Event("change"));
  };
  return { header, env, input, button, choose, upload, create, open, events };
}

it("uploads only a chosen file, creates the draft in the current company and opens its editor", async () => {
  const fixture = headerFixture();
  const file = new File(["%PDF-1.7"], "Board resolution.PDF", { type: "application/pdf" });
  await fixture.choose([]);
  expect(fixture.events).toEqual([]);
  const picker = vi.spyOn(fixture.input, "click");
  fixture.button.click();
  expect(picker).toHaveBeenCalledOnce();
  await fixture.choose([file]);
  expect(fixture.events).toEqual(["upload", "create", "open"]);
  expect(fixture.upload).toHaveBeenCalledWith(file, expect.any(AbortSignal));
  expect(fixture.create).toHaveBeenCalledWith("sign.request", "erp_create_from_upload", {
    context: { allowed_company_ids: [7] },
    name: "Board resolution.PDF",
    upload_id: "staged-fixture",
  }, { write: true });
  expect(fixture.open).toHaveBeenCalledWith(editorAction);
  fixture.header.dispose();
});

it("hides upload without create access and avoids creating a draft after leaving a pending upload", async () => {
  const fixture = headerFixture();
  const { recordCreation: _creation, ...readonly } = fixture.env;
  const hidden = createUploadHeader(readonly);
  expect(hidden.element.hidden).toBe(true);
  expect(hidden.element.querySelector("button")).toBeNull();
  const resume = Promise.withResolvers<{ upload_id: string }>();
  fixture.upload.mockReturnValueOnce(resume.promise);
  const selection = fixture.choose([new File(["PDF"], "agreement.pdf")]);
  fixture.header.dispose();
  expect(fixture.upload.mock.calls[0]?.[1].aborted).toBe(true);
  resume.resolve({ upload_id: "late-staged-fixture" });
  await selection;
  expect(fixture.create).not.toHaveBeenCalled();
  expect(fixture.open).not.toHaveBeenCalled();
  hidden.dispose();
});

it("retries navigation without creating another draft when the upload was already attached", async () => {
  const fixture = headerFixture();
  fixture.open.mockRejectedValueOnce(new Error("Navigation interrupted"));
  await fixture.choose([new File(["PDF"], "agreement.pdf")]);
  expect(fixture.button.textContent).toBe("Open signing editor");
  expect(fixture.header.element.querySelector("[role='status']")?.textContent).toBe("Navigation interrupted");
  fixture.button.click();
  await vi.waitFor(() => expect(fixture.open).toHaveBeenCalledTimes(2));
  expect(fixture.upload).toHaveBeenCalledOnce();
  expect(fixture.create).toHaveBeenCalledOnce();
  fixture.header.dispose();
});

it("asks the user to check the list before retrying an uncertain creation", async () => {
  const fixture = headerFixture();
  fixture.create.mockRejectedValueOnce(new ClientError("ambiguous", "Uncertain write"));
  await fixture.choose([new File(["PDF"], "agreement.pdf")]);
  expect(fixture.button.disabled).toBe(true);
  expect(fixture.header.element.querySelector("[role='status']")?.textContent).toContain("Check Signing Requests");
  expect(fixture.open).not.toHaveBeenCalled();
  fixture.header.dispose();
});
