/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { expect, it } from "vitest";
import { createPosStandaloneController } from "../src/pwa.js";

it("installs the terminal at its own action and restores the workspace manifest on exit", () => {
  const shell = document.createElement("link");
  shell.rel = "manifest";
  shell.href = "/erp/manifest.webmanifest";
  document.head.append(shell);
  const previous = location.href;
  history.replaceState(null, "", "/erp/terminal-12/customer-7?cids=9#private");
  const controller = createPosStandaloneController({ appName: "Restaurant", shortName: "POS", surface: "restaurant" });
  try {
    const url = new URL(document.querySelector<HTMLLinkElement>('link[rel="manifest"]')!.href);
    expect(url.origin).toBe(location.origin);
    expect(url.pathname).toBe("/erp/manifest.webmanifest");
    expect([...url.searchParams]).toEqual([["surface", "restaurant"], ["start", "/erp/terminal-12"]]);
  } finally {
    controller.dispose();
    history.replaceState(null, "", previous);
  }
  expect(document.querySelector('link[rel="manifest"]')).toBe(shell);
  shell.remove();
});
