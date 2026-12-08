#!/usr/bin/env node
/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

const validInt = value => Number.isSafeInteger(value) && value >= 0;
const hasText = value => typeof value === "string" && value.trim().length > 0 && value.length <= 2000;
const key = (task, width) => JSON.stringify([task, width]);

/** Deliberately separate independent functional evidence from UX observations.
 * A self-reported completed task is not evidence of correct ERP state.
 */
export function evaluate(manifest, report) {
  if (manifest?.schema !== 1 || !Array.isArray(manifest.tasks) || !manifest.tasks.length) throw new Error("Invalid task manifest.");
  if (report?.schema !== 1 || !Array.isArray(report.runs) || !/^[0-9a-f]{40}$/.test(report.revision ?? "")) {
    throw new Error("Report must carry schema 1, runs and the exact tested Git revision.");
  }
  const tasks = new Map();
  const required = new Set();
  for (const task of manifest.tasks) {
    if (!hasText(task.id) || tasks.has(task.id) || !validInt(task.maxInteractions) || !Array.isArray(task.widths) ||
        !task.widths.length || task.widths.some(width => !validInt(width) || width === 0) ||
        new Set(task.widths).size !== task.widths.length) throw new Error("Invalid or duplicate task.");
    tasks.set(task.id, task);
    for (const width of task.widths) required.add(key(task.id, width));
  }
  const seen = new Set();
  const results = [];
  for (const run of report.runs) {
    const task = tasks.get(run?.task);
    const id = key(run?.task, run?.width);
    if (!task || !required.has(id) || seen.has(id)) throw new Error("Unknown or duplicate task/viewport.");
    if (!["completed", "blocked", "abandoned"].includes(run.outcome) || !validInt(run.interactions) ||
        !validInt(run.hints) || !hasText(run.observation) || typeof run.oracle?.verified !== "boolean" ||
        !hasText(run.oracle?.evidence)) throw new Error("Missing or invalid observation and independent oracle evidence.");
    seen.add(id);
    let result;
    if (!run.oracle.verified) result = "functional_unverified_or_failed";
    else if (run.outcome !== "completed" || run.hints > 0 || run.interactions > task.maxInteractions) result = "ux_needs_improvement";
    else result = "accepted";
    results.push({ task: run.task, width: run.width, result, interactions: run.interactions,
      target: task.maxInteractions, hints: run.hints, observation: run.observation, oracleEvidence: run.oracle.evidence });
  }
  const missing = [...required].filter(id => !seen.has(id)).map(id => JSON.parse(id));
  return { revision: report.revision, accepted: missing.length === 0 && results.every(run => run.result === "accepted"), missing, results };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    if (process.argv.length !== 3) throw new Error("Usage: node web/scripts/ux-acceptance.mjs observations.json");
    const manifest = JSON.parse(readFileSync(new URL("./ux-acceptance-tasks.json", import.meta.url), "utf8"));
    const report = JSON.parse(readFileSync(process.argv[2], "utf8"));
    const result = evaluate(manifest, report);
    console.log(JSON.stringify(result, null, 2));
    process.exitCode = result.accepted ? 0 : 1;
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 2;
  }
}
