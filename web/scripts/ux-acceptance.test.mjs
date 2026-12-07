/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { test } from "node:test";
import assert from "node:assert/strict";
import { evaluate } from "./ux-acceptance.mjs";

const manifest = { schema: 1, tasks: [{ id: "receipt", widths: [1440, 390], maxInteractions: 10 }] };
const run = width => ({ task: "receipt", width, outcome: "completed", interactions: 8, hints: 0,
  observation: "Finished using the UI", oracle: { verified: true, evidence: "Independent fixture state matches" } });
const report = (...runs) => ({ schema: 1, revision: "a".repeat(40), runs });

test("both viewports and independent evidence are required", () => {
  assert.equal(evaluate(manifest, report(run(1440), run(390))).accepted, true);
  const partial = evaluate(manifest, report(run(1440)));
  assert.equal(partial.accepted, false);
  assert.deepEqual(partial.missing, [["receipt", 390]]);
  assert.equal(evaluate(manifest, report()).accepted, false);
});

test("successful functional oracle does not hide poor discoverability", () => {
  for (const change of [{ hints: 1 }, { interactions: 11 }, { outcome: "blocked" }]) {
    const result = evaluate(manifest, report({ ...run(1440), ...change }, run(390)));
    assert.equal(result.accepted, false);
    assert.equal(result.results[0].result, "ux_needs_improvement");
  }
});

test("UI success does not override failed or absent independent verification", () => {
  const result = evaluate(manifest, report({ ...run(1440), oracle: { verified: false, evidence: "Wrong stock quantity" } }, run(390)));
  assert.equal(result.results[0].result, "functional_unverified_or_failed");
  assert.equal(result.accepted, false);
  assert.throws(() => evaluate(manifest, report({ ...run(1440), oracle: null })), /evidence/);
});

test("malformed and duplicate observations fail loudly", () => {
  assert.throws(() => evaluate(manifest, report(run(1440), run(1440))), /duplicate/);
  assert.throws(() => evaluate(manifest, report(run(900))), /Unknown/);
  assert.throws(() => evaluate(manifest, report({ ...run(1440), interactions: -1 })), /invalid/);
  assert.throws(() => evaluate(manifest, { ...report(run(1440)), revision: "main" }), /revision/);
});
