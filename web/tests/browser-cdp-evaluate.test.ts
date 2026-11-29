/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
// @vitest-environment node
import { expect, test, vi } from "vitest";
import { browserEvaluator } from "../scripts/browser-cdp-evaluate.mjs";

test("browser functions receive inputs separately from code and release the page reference", async () => {
  const call = vi.fn()
    .mockResolvedValueOnce({ result: { objectId: "page" } })
    .mockResolvedValueOnce({ result: { value: true } })
    .mockResolvedValueOnce({});
  const evaluate = browserEvaluator(call, details => new Error(details.text));
  const inspect = (selector: string, expected: string) => document.querySelector(selector)?.textContent === expected;
  const selector = '[data-label="Customer"]';
  const label = 'Customer A "Company"\nInternational';

  await expect(evaluate(inspect, selector, label)).resolves.toBe(true);
  expect(call.mock.calls).toEqual([
    ["Runtime.evaluate", { expression: "globalThis", objectGroup: "erp-browser-evaluation-1" }],
    ["Runtime.callFunctionOn", {
      objectId: "page", functionDeclaration: inspect.toString(),
      arguments: [{ value: selector }, { value: label }],
      returnByValue: true, awaitPromise: true,
    }],
    ["Runtime.releaseObjectGroup", { objectGroup: "erp-browser-evaluation-1" }],
  ]);
});

test("browser function errors surface after releasing the page reference", async () => {
  const call = vi.fn()
    .mockResolvedValueOnce({ result: { objectId: "page" } })
    .mockResolvedValueOnce({ exceptionDetails: { text: "Missing fixture element" } })
    .mockResolvedValueOnce({});
  const evaluate = browserEvaluator(call, details => new Error(details.text));

  await expect(evaluate(() => document.querySelector(".fixture")!.textContent)).rejects.toThrow("Missing fixture element");
  expect(call).toHaveBeenLastCalledWith("Runtime.releaseObjectGroup", { objectGroup: "erp-browser-evaluation-1" });
});
