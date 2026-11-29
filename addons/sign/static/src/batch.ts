/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
export interface BatchDraft {
  name: string;
  validity_days: number;
  recipients: { name: string; email: string; role: string; sequence: number }[];
}
/** Spreadsheet paste. One row per recipient; a repeated request name joins its signers in input order. */
export function batchFromRows(input: string, days: number): BatchDraft[] {
  if (!Number.isInteger(days) || days < 1 || days > 90) throw Error("Validity must be between 1 and 90 days.");
  const groups = new Map<string, BatchDraft>();
  for (const [index, line] of input.split(/\r?\n/).entries()) {
    if (!line.trim()) continue;
    const cells = line.split("\t").map((v) => v.trim());
    const [request, name, email, role, sequence] = cells;
    if (
      cells.length !== 5 ||
      !request ||
      !name ||
      !email ||
      !role ||
      !sequence ||
      !Number.isInteger(Number(sequence)) ||
      Number(sequence) < 1
    )
      throw Error("Invalid spreadsheet row " + (index + 1) + ".");
    let group = groups.get(request);
    if (!group) {
      group = { name: request, validity_days: days, recipients: [] };
      groups.set(request, group);
    }
    group.recipients.push({ name, email, role, sequence: Number(sequence) });
  }
  if (groups.size < 1 || groups.size > 25) throw Error("A batch accepts 1–25 requests.");
  return [...groups.values()];
}
