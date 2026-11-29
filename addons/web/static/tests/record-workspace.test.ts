/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { expect, it, vi } from "vitest";
import {
  createFolderPanel,
  createPageFieldLayer,
  relatedId,
  workspacePage,
  type RpcClient,
} from "@erpforall/client";

it("loads the selected level and ignores a late response after navigation", async () => {
  let finish!: (value: { items: { id: number; name: string }[]; total: number }) => void;
  const select = vi.fn(),
    report = vi.fn();
  const panel = createFolderPanel({
    title: "Folders",
    rootLabel: "All",
    moreLabel: "More",
    select,
    report,
    async children(parent, offset) {
      if (parent === 8)
        return new Promise((resolve) => {
          finish = resolve;
        });
      return { items: offset ? [{ id: 9, name: "Archive" }] : [{ id: 8, name: "Sales" }], total: 2 };
    },
  });
  await panel.refresh();
  const find = (name: string) =>
    [...panel.element.querySelectorAll("button")].find((b) => b.textContent === name)!;
  find("More").click();
  await vi.waitFor(() => expect(find("Archive")).toBeDefined());
  find("Sales").click();
  find("All").click();
  finish({ items: [{ id: 10, name: "Private results" }], total: 1 });
  await vi.waitFor(() => expect(find("Sales")).toBeDefined());
  expect(panel.element.textContent).not.toContain("Private results");
  expect(select.mock.calls).toEqual([[8], [null]]);
  panel.dispose();
});
it("keeps coordinates normalized at different display sizes, constraining keyboard resize to the page", () => {
  const add = vi.fn(),
    update = vi.fn(),
    select = vi.fn();
  const layer = createPageFieldLayer({ label: "Fields", add, update, select, title: (b) => b.key });
  const box = { key: "approval", x: 0.8, y: 0.1, width: 0.2, height: 0.1 };
  layer.paint([box], "approval");
  for (const width of [400, 1200]) {
    vi.spyOn(layer.element, "getBoundingClientRect").mockReturnValue({
      left: 50,
      top: 20,
      width,
      height: 2 * width,
    } as DOMRect);
    layer.element.dispatchEvent(new MouseEvent("click", { clientX: 50 + width / 2, clientY: 20 + width }));
    expect(add).toHaveBeenLastCalledWith(0.5, 0.5);
  }
  const field = layer.element.querySelector("button")!;
  field.click();
  expect(select).toHaveBeenCalledWith("approval");
  field.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", shiftKey: true }));
  expect(update.mock.lastCall![1].width).toBeCloseTo(0.2);
  field.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown" }));
  expect(update.mock.lastCall![1].y).toBeCloseTo(0.11);
});
it("projects only requested fields, rejects malformed pages, and normalizes supported relation wire values", async () => {
  const call = vi
    .fn()
    .mockResolvedValueOnce({ records: [{ id: 4, name: "A" }], length: 5 })
    .mockResolvedValueOnce({ records: [{ id: 0 }], length: 1 });
  const args = {
    model: "test.folder",
    domain: [],
    fields: ["name"],
    order: "id",
    offset: 2,
    limit: 1,
    context: { allowed_company_ids: [7] },
  };
  const rpc = { call } as unknown as RpcClient;
  expect((await workspacePage(rpc, args)).total).toBe(5);
  expect(call.mock.calls[0]![2]).toMatchObject({
    specification: { name: {} },
    offset: 2,
    limit: 1,
    context: args.context,
  });
  await expect(workspacePage(rpc, args)).rejects.toThrow("Invalid record page");
  expect([4, [4, "One"], { id: 4 }, false, 0].map(relatedId)).toEqual([4, 4, 4, undefined, undefined]);
});

it("commits a dragged box on release and discards a cancelled resize", () => {
  const changes = vi.fn();
  const layer = createPageFieldLayer({
    label: "Page",
    add: vi.fn(),
    select: vi.fn(),
    update: changes,
    title: (b) => b.key,
  });
  vi.spyOn(layer.element, "getBoundingClientRect").mockReturnValue({ width: 400, height: 800 } as DOMRect);
  layer.paint([{ key: "date", x: 0.1, y: 0.1, width: 0.2, height: 0.1 }]);
  const field = layer.element.querySelector("button")!;
  field.setPointerCapture = vi.fn();
  field.releasePointerCapture = vi.fn();
  field.hasPointerCapture = () => true;
  function pointer(node: Element, type: string, x: number, y: number) {
    const e = new Event(type, { bubbles: true });
    Object.assign(e, { pointerId: 1, isPrimary: true, button: 0, clientX: x, clientY: y });
    node.dispatchEvent(e);
  }
  pointer(field, "pointerdown", 40, 80);
  pointer(field, "pointermove", 240, 240);
  pointer(field, "pointerup", 240, 240);
  expect(changes).toHaveBeenCalledWith("date", {
    key: "date",
    x: 0.6,
    y: expect.closeTo(0.3),
    width: 0.2,
    height: 0.1,
  });
  const handle = field.querySelector("span")!;
  pointer(handle, "pointerdown", 20, 20);
  pointer(field, "pointermove", 220, 180);
  pointer(field, "pointercancel", 220, 180);
  expect(changes).toHaveBeenCalledTimes(1);
  expect(field.style.width).toBe("20%");
});
