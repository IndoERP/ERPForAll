/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
/**
 * POS barcode & scanner input engine:
 * - Preserves leading zeros ("000123")
 * - Distinguishes keyboard-wedge bursts/prefix/terminator from human typing, paste, IME & focused inputs
 * - Prevents scan terminator Enter from leaking to Pay / form buttons
 * - Deduplicates bridge frames by `scan_event_id` while allowing consecutive physical scans
 * - Validates EAN-8 / EAN-13 / UPC-A check digits and flags unsupported weight/lot/serial GS1 barcodes
 */
import type { CatalogProduct } from "./wire.js";

export type ScanMode = "item" | "member" | "voucher";
export type ScanTerminator = "Enter" | "Tab";

export interface BridgeScanFrame {
  readonly device_id: string;
  readonly scan_event_id: string;
  readonly value: string;
  readonly symbology?: string;
}

export type ScanResolution =
  | { readonly kind: "product"; readonly product: CatalogProduct; readonly raw: string }
  | { readonly kind: "ambiguous"; readonly matches: readonly CatalogProduct[]; readonly raw: string }
  | { readonly kind: "not_found"; readonly raw: string }
  | { readonly kind: "member"; readonly code: string }
  | { readonly kind: "voucher"; readonly code: string }
  | { readonly kind: "unsupported"; readonly raw: string; readonly reason: string };

const MAX_BARCODE_LENGTH = 128;
const MAX_SEEN_EVENT_IDS = 512;

export function verifyGtinCheckDigit(digits: string): boolean {
  if (!/^\d+$/.test(digits)) return false;
  if (digits.length !== 8 && digits.length !== 12 && digits.length !== 13) return true;
  let sum = 0;
  const payloadLen = digits.length - 1;
  for (let i = 0; i < payloadLen; i++) {
    const d = Number(digits[payloadLen - 1 - i]);
    sum += i % 2 === 0 ? d * 3 : d;
  }
  const expected = (10 - (sum % 10)) % 10;
  return expected === Number(digits[payloadLen]);
}

/** Normalize raw scanned bytes as pure data (never execute or navigate URLs). */
export function sanitizeScanValue(raw: string): { readonly value: string; readonly gs1: boolean } {
  const gs1 = raw.includes("\x1d");
  // Preserve leading zeros; strip CR/LF and non-printable control chars except GS1 separator handling
  const stripped = raw
    .replace(/\r|\n/g, "")
    .replace(/\x1d/g, "")
    .replace(/[\x00-\x1f\x7f]/g, "")
    .trim();
  return { value: stripped.slice(0, MAX_BARCODE_LENGTH), gs1 };
}

export function buildBarcodeIndex(products: readonly CatalogProduct[]): ReadonlyMap<string, readonly CatalogProduct[]> {
  const index = new Map<string, CatalogProduct[]>();
  for (const product of products) {
    if (!product.barcode) continue;
    const key = product.barcode.trim();
    if (!key) continue;
    const bucket = index.get(key) ?? [];
    bucket.push(product);
    index.set(key, bucket);
  }
  return index;
}

export function resolveScannedCode(
  rawInput: string,
  mode: ScanMode,
  barcodeIndex: ReadonlyMap<string, readonly CatalogProduct[]>,
  options: { readonly symbology?: string; readonly offline?: boolean } = {},
): ScanResolution {
  const { value, gs1 } = sanitizeScanValue(rawInput);
  if (!value) return { kind: "not_found", raw: "" };

  // Never navigate scanned URLs; treat strictly as data or refuse administrative actions.
  if (/^(https?:|javascript:|data:)/i.test(value)) {
    return {
      kind: "unsupported",
      raw: value,
      reason: "Scanned URLs are treated as data and never opened automatically.",
    };
  }

  if (mode === "member") {
    return { kind: "member", code: value };
  }
  if (mode === "voucher") {
    if (options.offline) {
      return { kind: "unsupported", raw: value, reason: "Voucher scanning requires an online connection." };
    }
    return { kind: "voucher", code: value };
  }

  // Flag unsupported GS1 variable-weight / lot / serial barcodes explicitly instead of silent match failure.
  if (gs1 || /^\(?(310\d|392\d|10|21)\)?/.test(value) && value.length > 16) {
    return {
      kind: "unsupported",
      raw: value,
      reason: "Weight-embedded, lot, or serial barcodes are not enabled on this register.",
    };
  }

  // Check exact match in catalog first (so custom leading-zero internal SKUs like "000123" always resolve).
  const matches = barcodeIndex.get(value);
  if (matches && matches.length === 1) {
    return { kind: "product", product: matches[0]!, raw: value };
  }
  if (matches && matches.length > 1) {
    return { kind: "ambiguous", matches, raw: value };
  }

  // Validate check digit if scanner explicitly claims EAN/UPC or looks like 12/13-digit GTIN.
  const sym = (options.symbology ?? "").toLowerCase();
  const checkGtin =
    sym.includes("ean") ||
    sym.includes("upc") ||
    (/^\d{12,13}$/.test(value));
  if (checkGtin && !verifyGtinCheckDigit(value)) {
    return {
      kind: "unsupported",
      raw: value,
      reason: `Barcode "${value}" failed EAN/UPC check-digit validation.`,
    };
  }

  return { kind: "not_found", raw: value };
}

export interface WedgeScannerOptions {
  readonly target?: EventTarget;
  readonly terminator?: ScanTerminator;
  readonly prefix?: string;
  readonly maxInterKeyMs?: number;
  readonly minLength?: number;
  readonly shouldIgnoreTarget?: (target: EventTarget | null) => boolean;
  readonly onScan: (value: string) => void;
  readonly now?: () => number;
}

function defaultIgnoreTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  if (target.closest("[role='dialog'], dialog[open], .erp-modal")) return true;
  if (target.dataset["posScanInput"] === "true") return false;
  const tag = target.tagName;
  if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || target.isContentEditable) return true;
  return false;
}

/**
 * Keyboard-wedge listener that captures rapid scanner bursts or configured-prefix scans
 * without stealing input from amount/promo/note fields or dialogs.
 */
export class KeyboardWedgeScanner {
  private buffer = "";
  private lastKeyAt = 0;
  private prefixActive = false;
  private disposed = false;
  private readonly target: EventTarget;
  private readonly terminator: ScanTerminator;
  private readonly prefix: string;
  private readonly maxInterKeyMs: number;
  private readonly minLength: number;
  private readonly ignore: (target: EventTarget | null) => boolean;
  private readonly now: () => number;

  constructor(private readonly opts: WedgeScannerOptions) {
    this.target = opts.target ?? document;
    this.terminator = opts.terminator ?? "Enter";
    this.prefix = opts.prefix ?? "";
    this.maxInterKeyMs = opts.maxInterKeyMs ?? 60;
    this.minLength = opts.minLength ?? 3;
    this.ignore = opts.shouldIgnoreTarget ?? defaultIgnoreTarget;
    this.now = opts.now ?? (() => Date.now());
    this.target.addEventListener("keydown", this.handleKeyDown as EventListener, true);
  }

  private handleKeyDown = (event: KeyboardEvent): void => {
    if (this.disposed) return;
    if (event.isComposing || event.ctrlKey || event.metaKey || event.altKey) return;
    if (this.ignore(event.target)) {
      this.reset();
      return;
    }

    const nowMs = this.now();
    if (event.key === this.terminator) {
      const candidate = this.prefix && this.buffer.startsWith(this.prefix)
        ? this.buffer.slice(this.prefix.length)
        : this.buffer;
      const valid = candidate.length >= this.minLength && (!this.prefix || this.prefixActive);
      if (valid) {
        // Never allow the scan terminator Enter/Tab to trigger Pay or another focused button.
        event.preventDefault();
        event.stopPropagation();
        this.reset();
        this.opts.onScan(candidate);
        return;
      }
      this.reset();
      return;
    }

    if (event.key.length !== 1) return;
    if (this.buffer.length > 0 && nowMs - this.lastKeyAt > this.maxInterKeyMs && !this.prefixActive) {
      this.buffer = "";
    }
    this.lastKeyAt = nowMs;
    this.buffer += event.key;
    if (this.prefix && this.buffer === this.prefix) {
      this.prefixActive = true;
    }
    if (this.buffer.length > MAX_BARCODE_LENGTH + this.prefix.length) {
      this.reset();
    }
  };

  reset(): void {
    this.buffer = "";
    this.lastKeyAt = 0;
    this.prefixActive = false;
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.target.removeEventListener("keydown", this.handleKeyDown as EventListener, true);
    this.reset();
  }
}

/**
 * Bounded deduplicator for hardware bridge scan frames (`scan_event_id`).
 * Two physical scans carry different IDs (both accepted); a retried frame with the same ID is ignored.
 */
export class ScanEventDeduplicator {
  private readonly seen = new Set<string>();
  private readonly order: string[] = [];

  admit(frame: BridgeScanFrame): boolean {
    const key = `${frame.device_id}:${frame.scan_event_id}`;
    if (this.seen.has(key)) return false;
    this.seen.add(key);
    this.order.push(key);
    while (this.order.length > MAX_SEEN_EVENT_IDS) {
      const oldest = this.order.shift();
      if (oldest !== undefined) this.seen.delete(oldest);
    }
    return true;
  }

  clear(): void {
    this.seen.clear();
    this.order.length = 0;
  }
}
