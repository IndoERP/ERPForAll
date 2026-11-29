/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
// Compare actual browser operations on isolated Documents and Sign fixtures.
import assert from "node:assert/strict";
import { readFile, rm, writeFile } from "node:fs/promises";
import os from "node:os";
import { performance } from "node:perf_hooks";
import { chromium } from "playwright";

const path = process.argv[2];
assert.ok(path, "Usage: node web/scripts/benchmark-document-portals.mjs <fixture.json>");
const config = JSON.parse(await readFile(path, "utf8"));
const repeats = config.repeats ?? 20;
const warmups = config.warmups ?? 3;
const workflows = ["open_folder", "name_search", "preview", "sign_editor"];
const operations = config.operations ?? workflows;
assert.ok(Number.isSafeInteger(repeats) && repeats >= 2 && repeats <= 100);
assert.ok(Number.isSafeInteger(warmups) && warmups >= 1 && warmups <= 10);
assert.ok(Array.isArray(operations) && operations.length && new Set(operations).size === operations.length);
assert.ok(operations.every(key => workflows.includes(key)), "Specify known benchmark workflows.");
if (config.erp && config.odoo) {
  assert.equal(config.erp.pdfBytes, config.odoo.pdfBytes, "Use identical PDF fixtures.");
  assert.equal(config.erp.pdfSha256, config.odoo.pdfSha256, "Use identical PDF fixtures.");
}
const folderName = "Benchmark Files";
const searchName = "Benchmark document 05000.pdf";
const templateName = "Benchmark signature";
const endFrame = (page) => page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
const button = (page, name) => page.getByRole("button", { name, exact: true });
const visible = (page, selector) => page.locator(selector).first().waitFor();

function responseHas(response, model, filter) {
  if (!response.ok() || !response.url().includes(model) || !response.url().includes("web_search_read")) return false;
  const body = response.request().postData();
  return body?.includes(filter) ?? false;
}

async function login(page, name, fixture) {
  const origin = new URL(fixture.origin);
  assert.ok(["127.0.0.1", "[::1]", "localhost"].includes(origin.hostname), "Benchmark only isolated local servers.");
  assert.equal(fixture.documentCount, 10_000, "Each fixture must contain 10,000 benchmark files.");
  assert.match(fixture.pdfSha256, /^[0-9a-f]{64}$/);
  assert.ok(Number.isSafeInteger(fixture.pdfBytes) && fixture.pdfBytes > 0);
  const password = (await readFile(fixture.passwordFile, "utf8")).trim();
  assert.ok(password, "Fixture password file is empty.");
  if (name === "erp") {
    await page.goto(origin + "erp/login");
    await page.locator('input[name="login"]').fill(fixture.login ?? "admin");
    try {
      await page.locator('input[name="password"]').fill(password);
    } catch {
      throw new Error("The ERPForAll fixture password input is unavailable.");
    }
    await button(page, "Sign in").click();
    await visible(page, ".user-button");
  } else {
    assert.match(fixture.database, /^odoo_docsign_bench_[A-Za-z0-9_]+$/);
    try {
      const session = await page.request.post(origin + "web/session/authenticate", {
        data: {
          jsonrpc: "2.0", method: "call",
          params: { db: fixture.database, login: fixture.login ?? "admin", password },
        },
      });
      assert.ok(session.ok() && (await session.json()).result?.uid);
    } catch {
      throw new Error("Odoo fixture authentication failed.");
    }
  }
}

function erpOperations(page, fixture) {
  const search = page.getByRole("searchbox", { name: "Search files" });
  const filename = button(page, searchName);
  const folder = button(page, folderName);
  const editPdf = page.getByRole("button", { name: /^(Prepare PDF and Recipients|Edit PDF Fields)$/ });
  const openWorkspace = async () => {
    await page.goto(fixture.origin + fixture.documentsPath);
    await folder.waitFor();
    await search.waitFor();
  };
  const openFolder = async () => {
    await Promise.all([
      page.waitForResponse(response => responseHas(response, "documents.document", '"folder_id"')),
      folder.click(),
    ]);
    await page.locator(".document-pager").getByText(/\/ 10000$/).waitFor();
    await visible(page, ".documents-workspace tbody .document-filename");
  };
  const nameSearch = async () => {
    await search.fill(searchName);
    await filename.waitFor();
  };
  return {
    open_folder: { setup: openWorkspace, action: openFolder },
    name_search: { setup: async () => { await openWorkspace(); await openFolder(); }, action: nameSearch },
    preview: {
      setup: async () => { await openWorkspace(); await openFolder(); await nameSearch(); },
      action: async () => {
        await button(page, `Preview ${searchName}`).click();
        await visible(page, ".document-viewer-stage canvas[width]:not([width='0'])");
      },
    },
    sign_editor: {
      setup: async () => {
        await page.goto(fixture.origin + fixture.signTemplatePath);
        await editPdf.waitFor();
      },
      action: async () => {
        await editPdf.click();
        await visible(page, ".sign-pdf-surface canvas[width]:not([width='0'])");
        await page.getByRole("button", { name: /Signature · / }).first().waitFor();
      },
    },
  };
}

function odooOperations(page, fixture) {
  const search = page.locator(".o_searchview_input").first();
  const tree = page.locator(".o_documents_search_panel");
  const files = page.locator(".o_documents_view");
  const folder = files.getByText(folderName, { exact: true }).first();
  const filename = files.getByText(searchName, { exact: true }).first();
  const openWorkspace = async () => {
    await page.goto(fixture.origin + fixture.documentsPath, { waitUntil: "domcontentloaded" });
    await tree.getByText("My Drive", { exact: true }).click();
    await folder.waitFor();
    await search.waitFor();
  };
  const openFolder = async () => {
    await Promise.all([
      page.waitForResponse(response => responseHas(response, "documents.document", '"folder_id"')),
      folder.dblclick(),
    ]);
    await page.getByText(/^Benchmark document \d{5}\.pdf$/).first().waitFor();
  };
  const nameSearch = async () => {
    await search.fill(searchName);
    await page.getByRole("menuitem", { name: /^Search\s+Name\s+for:/ }).click();
    await filename.waitFor();
  };
  return {
    open_folder: { setup: openWorkspace, action: openFolder },
    name_search: { setup: async () => { await openWorkspace(); await openFolder(); }, action: nameSearch },
    preview: {
      setup: async () => { await openWorkspace(); await openFolder(); await nameSearch(); },
      action: async () => {
        const card = files.locator(".o_kanban_record").filter({ hasText: searchName }).first();
        await card.locator(".oe_kanban_previewer").click();
        const viewer = page.locator(".o-FileViewer iframe").first();
        await viewer.waitFor();
        await viewer.contentFrame().locator(".page canvas").first().waitFor();
      },
    },
    sign_editor: {
      setup: async () => {
        await page.goto(fixture.origin + fixture.signTemplatePath);
        await page.getByText(templateName, { exact: true }).first().waitFor();
      },
      action: async () => {
        await page.getByText(templateName, { exact: true }).first().click();
        const editor = page.locator(".o_sign_pdf_iframe").first();
        await editor.waitFor();
        const document = editor.contentFrame();
        await document.locator(".page canvas").first().waitFor();
        await document.locator(".o_sign_signature_item").first().waitFor();
      },
    },
  };
}

function statistics(values) {
  const sorted = [...values].sort((a, b) => a - b);
  const middle = Math.floor(sorted.length / 2);
  const median = sorted.length % 2 ? sorted[middle] : (sorted[middle - 1] + sorted[middle]) / 2;
  const round = value => Math.round(value * 10) / 10;
  return { medianMs: round(median), p95Ms: round(sorted[Math.ceil(sorted.length * .95) - 1]), samplesMs: values.map(round) };
}

const browser = await chromium.launch({ executablePath: process.env.CHROME_BIN, headless: true });
try {
  const applications = new Map();
  for (const name of ["erp", "odoo"]) {
    const fixture = config[name];
    if (!fixture) continue;
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 }, locale: "en-US" });
    page.setDefaultTimeout(15_000);
    page.setDefaultNavigationTimeout(45_000);
    await login(page, name, fixture);
    applications.set(name, { page, fixture, operations: (name === "erp" ? erpOperations : odooOperations)(page, fixture) });
  }
  assert.ok(applications.size > 0, "At least one fixture is required.");
  const results = Object.fromEntries([...applications].map(([name]) => [name, {}]));
  const report = {
    measuredAt: new Date().toISOString(), chromium: browser.version(), repeats, warmups,
    host: { platform: os.platform(), architecture: os.arch(), logicalCpus: os.cpus().length, memoryBytes: os.totalmem() },
    fixture: Object.fromEntries([...applications].map(([name, { fixture }]) => [name, {
      documentCount: fixture.documentCount, pdfSha256: fixture.pdfSha256, pdfBytes: fixture.pdfBytes, version: fixture.version,
    }])),
    methodology: "Single serial Chromium client per application, alternating order, warm browser and servers. Timing from dispatch to visible result and double animation frame. Login and navigation to starting state are excluded. p95 uses nearest rank.",
    results,
  };
  const serialized = () => JSON.stringify(report, null, 2) + "\n";
  const partial = config.output && `${config.output}.partial`;
  for (const key of operations) {
    const samples = new Map([...applications].map(([name]) => [name, []]));
    for (let index = -warmups; index < repeats; index++) {
      const order = [...applications];
      if (index % 2) order.reverse();
      for (const [name, { page, operations: steps }] of order) {
        try {
          await page.bringToFront();
          await steps[key].setup();
          await endFrame(page);
          const start = performance.now();
          await steps[key].action();
          await endFrame(page);
          if (index >= 0) samples.get(name).push(performance.now() - start);
        } catch (error) {
          throw new Error(`${name} ${key} trial failed at sample ${index + 1}`, { cause: error });
        }
      }
    }
    for (const [name, values] of samples) {
      const summary = statistics(values);
      results[name][key] = summary;
      console.error(`${name} ${key} median ${summary.medianMs} ms, p95 ${summary.p95Ms} ms (${repeats} trials)`);
    }
    if (partial) await writeFile(partial, serialized());
  }
  if (config.output) {
    await writeFile(config.output, serialized());
    await rm(partial);
  }
  process.stdout.write(serialized());
} finally {
  await browser.close();
}
