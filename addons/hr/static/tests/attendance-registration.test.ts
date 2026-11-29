/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { expect, test } from "vitest";
import { clientActions } from "../../../web/static/src/client/registry.js";
import { attendance } from "../src/attendance.js";

test("loading the HR entry registers the attendance action declared by the server", async () => {
  await import("../src/client.js");
  const xml = readFileSync(resolve(process.cwd(), "../addons/hr/views/hr_attendance_views.xml"), "utf8");
  const view = new DOMParser().parseFromString(xml, "application/xml");
  const tag = view.querySelector("record[id='attendance_self'] field[name='tag']")?.textContent;
  expect.assert(tag);
  expect(clientActions.get(tag).create).toBe(attendance);
});
