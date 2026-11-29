/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
/**
 * Exact base-10 decimal arithmetic using BigInt, matching Rust `rust_decimal` and
 * `erp_sdk::money::Increment` (`HalfAwayFromZero` and `Floor`) without binary floats.
 */

const DECIMAL_RE = /^([+-])?(\d+)(?:\.(\d+))?$/;
const MAX_PARSE_LENGTH = 40;
const DIV_SCALE = 28;

function pow10(exp: number): bigint {
  return 10n ** BigInt(exp);
}

function absBig(n: bigint): bigint {
  return n < 0n ? -n : n;
}

function gcd(a: bigint, b: bigint): bigint {
  let x = absBig(a);
  let y = absBig(b);
  while (y !== 0n) {
    const r = x % y;
    x = y;
    y = r;
  }
  return x === 0n ? 1n : x;
}

export type RoundingMode = "half_away_from_zero" | "floor";

/**
 * Exact rational number `num / den` (`den > 0n`), mirroring `erp_sdk::money::ExactRatio`.
 */
export class ExactRatio {
  readonly num: bigint;
  readonly den: bigint;

  constructor(num: bigint, den: bigint) {
    if (den === 0n) throw new RangeError("Division by zero.");
    const sign = den < 0n ? -1n : 1n;
    const g = gcd(num, den);
    this.num = (num * sign) / g;
    this.den = (den * sign) / g;
  }

  static fromDecimal(d: Decimal): ExactRatio {
    return new ExactRatio(d.coeff, pow10(d.scale));
  }

  static quotient(a: Decimal, b: Decimal): ExactRatio {
    if (b.isZero()) throw new RangeError("Division by zero.");
    const scaleDiff = b.scale - a.scale;
    if (scaleDiff >= 0) {
      return new ExactRatio(a.coeff * pow10(scaleDiff), b.coeff);
    }
    return new ExactRatio(a.coeff, b.coeff * pow10(-scaleDiff));
  }

  mul(other: ExactRatio): ExactRatio {
    return new ExactRatio(this.num * other.num, this.den * other.den);
  }

  add(other: ExactRatio): ExactRatio {
    return new ExactRatio(this.num * other.den + other.num * this.den, this.den * other.den);
  }

  /**
   * Quantize this exact ratio onto multiples of `increment` using `mode`.
   * Equivalent to `ExactRatio::quantize(&grid, mode)` in Rust.
   */
  quantize(increment: Decimal, mode: RoundingMode = "half_away_from_zero"): Decimal {
    if (!increment.isPositive()) throw new RangeError("Rounding increment must be positive.");
    // Compute (num / den) / (inc.coeff / 10^inc.scale) = (num * 10^inc.scale) / (den * inc.coeff)
    const scaledNum = this.num * pow10(increment.scale);
    const scaledDen = this.den * increment.coeff;
    const steps = divRoundInt(scaledNum, scaledDen, mode);
    return new Decimal(steps * increment.coeff, increment.scale).normalize();
  }
}

function divRoundInt(num: bigint, den: bigint, mode: RoundingMode): bigint {
  // den is always > 0n
  const q = num / den; // truncates toward zero
  const r = num % den;
  if (r === 0n) return q;
  if (mode === "floor") {
    return num < 0n ? q - 1n : q;
  }
  // half_away_from_zero
  const twiceRem = absBig(r) * 2n;
  if (twiceRem >= den) {
    return num < 0n ? q - 1n : q + 1n;
  }
  return q;
}

export class Decimal {
  static readonly ZERO = new Decimal(0n, 0);
  static readonly ONE = new Decimal(1n, 0);
  static readonly TWO = new Decimal(2n, 0);
  static readonly HUNDRED = new Decimal(100n, 0);

  constructor(
    readonly coeff: bigint,
    readonly scale: number,
  ) {
    if (!Number.isSafeInteger(scale) || scale < 0) {
      throw new RangeError("Decimal scale must be a nonnegative integer.");
    }
  }

  static parse(raw: string): Decimal {
    if (typeof raw !== "string") throw new Error("Expected a decimal string.");
    const trimmed = raw.trim();
    if (!trimmed || trimmed.length > MAX_PARSE_LENGTH) {
      throw new Error(`Invalid decimal string: "${raw.slice(0, 32)}".`);
    }
    const match = DECIMAL_RE.exec(trimmed);
    if (!match) {
      throw new Error(`Invalid decimal string: "${raw.slice(0, 32)}".`);
    }
    const sign = match[1] === "-" ? -1n : 1n;
    const whole = match[2]!;
    const frac = match[3] ?? "";
    const coeff = sign * BigInt(whole + frac);
    return new Decimal(coeff, frac.length);
  }

  static tryParse(raw: string): Decimal | null {
    try {
      return Decimal.parse(raw);
    } catch {
      return null;
    }
  }

  static fromInt(n: number | bigint): Decimal {
    if (typeof n === "number" && !Number.isSafeInteger(n)) {
      throw new RangeError("Decimal integer must be a safe integer.");
    }
    return new Decimal(BigInt(n), 0);
  }

  isZero(): boolean {
    return this.coeff === 0n;
  }

  isNegative(): boolean {
    return this.coeff < 0n;
  }

  isPositive(): boolean {
    return this.coeff > 0n;
  }

  neg(): Decimal {
    return this.coeff === 0n ? Decimal.ZERO : new Decimal(-this.coeff, this.scale);
  }

  abs(): Decimal {
    return this.coeff < 0n ? new Decimal(-this.coeff, this.scale) : this;
  }

  normalize(): Decimal {
    if (this.coeff === 0n) return Decimal.ZERO;
    let c = this.coeff;
    let s = this.scale;
    while (s > 0 && c % 10n === 0n) {
      c /= 10n;
      s -= 1;
    }
    return new Decimal(c, s);
  }

  private align(other: Decimal): [bigint, bigint, number] {
    if (this.scale === other.scale) return [this.coeff, other.coeff, this.scale];
    if (this.scale > other.scale) {
      return [this.coeff, other.coeff * pow10(this.scale - other.scale), this.scale];
    }
    return [this.coeff * pow10(other.scale - this.scale), other.coeff, other.scale];
  }

  cmp(other: Decimal): -1 | 0 | 1 {
    const [a, b] = this.align(other);
    return a < b ? -1 : a > b ? 1 : 0;
  }

  eq(other: Decimal): boolean {
    return this.cmp(other) === 0;
  }

  lt(other: Decimal): boolean {
    return this.cmp(other) < 0;
  }

  lte(other: Decimal): boolean {
    return this.cmp(other) <= 0;
  }

  gt(other: Decimal): boolean {
    return this.cmp(other) > 0;
  }

  gte(other: Decimal): boolean {
    return this.cmp(other) >= 0;
  }

  min(other: Decimal): Decimal {
    return this.lte(other) ? this : other;
  }

  max(other: Decimal): Decimal {
    return this.gte(other) ? this : other;
  }

  add(other: Decimal): Decimal {
    const [a, b, s] = this.align(other);
    return new Decimal(a + b, s);
  }

  sub(other: Decimal): Decimal {
    const [a, b, s] = this.align(other);
    return new Decimal(a - b, s);
  }

  mul(other: Decimal): Decimal {
    return new Decimal(this.coeff * other.coeff, this.scale + other.scale);
  }

  /**
   * High-precision decimal division (28 fractional digits, half-away-from-zero) matching
   * Rust `rust_decimal` precision for intermediate expressions like `net / qty` or `rate / 100`.
   */
  div(other: Decimal, scale = DIV_SCALE): Decimal {
    if (other.isZero()) throw new RangeError("Division by zero.");
    // (this.coeff / 10^this.scale) / (other.coeff / 10^other.scale) * 10^scale
    const shift = scale + other.scale - this.scale;
    const sign = other.coeff < 0n ? -1n : 1n;
    const absDen = absBig(other.coeff);
    const numSigned = this.coeff * sign;
    const scaledNum = shift >= 0 ? numSigned * pow10(shift) : numSigned;
    const scaledDen = shift >= 0 ? absDen : absDen * pow10(-shift);
    const q = divRoundInt(scaledNum, scaledDen, "half_away_from_zero");
    return new Decimal(q, scale).normalize();
  }

  floor(): Decimal {
    if (this.scale === 0) return this;
    const divisor = pow10(this.scale);
    const q = divRoundInt(this.coeff, divisor, "floor");
    return new Decimal(q, 0);
  }

  /** Quantize onto multiples of `increment` using `mode`. */
  quantize(increment: Decimal, mode: RoundingMode = "half_away_from_zero"): Decimal {
    return ExactRatio.fromDecimal(this).quantize(increment, mode);
  }

  isMultipleOf(increment: Decimal): boolean {
    if (!increment.isPositive()) return false;
    return this.quantize(increment, "half_away_from_zero").eq(this);
  }

  /** Exact decimal string without scientific notation; preserves current scale if `canonical` is false. */
  toFixed(digits: number): string {
    if (!Number.isSafeInteger(digits) || digits < 0) throw new RangeError("Invalid fraction digits.");
    const increment = new Decimal(1n, digits);
    const rounded = this.quantize(increment, "half_away_from_zero");
    const neg = rounded.coeff < 0n;
    const scaled = digits >= rounded.scale
      ? absBig(rounded.coeff) * pow10(digits - rounded.scale)
      : divRoundInt(absBig(rounded.coeff), pow10(rounded.scale - digits), "half_away_from_zero");
    const raw = scaled.toString().padStart(digits + 1, "0");
    if (digits === 0) return (neg && scaled !== 0n ? "-" : "") + raw;
    const intPart = raw.slice(0, raw.length - digits);
    const fracPart = raw.slice(raw.length - digits);
    return `${neg && scaled !== 0n ? "-" : ""}${intPart}.${fracPart}`;
  }

  /** Canonical string matching Rust `erp_sdk::money::canonical_string` (normalized, no trailing fractional zeroes). */
  toString(): string {
    const norm = this.normalize();
    if (norm.coeff === 0n) return "0";
    const neg = norm.coeff < 0n;
    const digits = absBig(norm.coeff).toString();
    if (norm.scale === 0) return (neg ? "-" : "") + digits;
    if (digits.length <= norm.scale) {
      return `${neg ? "-" : ""}0.${digits.padStart(norm.scale, "0")}`;
    }
    const split = digits.length - norm.scale;
    return `${neg ? "-" : ""}${digits.slice(0, split)}.${digits.slice(split)}`;
  }
}

export function incrementDecimals(increment: Decimal): number {
  const norm = increment.normalize();
  return norm.scale;
}

/**
 * Format an exact decimal amount for UI display using the active locale (e.g. `id-ID`)
 * and currency symbol, without losing precision on large amounts.
 */
export function formatMoney(
  value: Decimal | string,
  options: {
    locale?: string;
    symbol?: string;
    position?: "before" | "after";
    rounding?: Decimal | string;
  } = {},
): string {
  const dec = typeof value === "string" ? Decimal.parse(value) : value;
  const inc = options.rounding !== undefined
    ? (typeof options.rounding === "string" ? Decimal.parse(options.rounding) : options.rounding)
    : Decimal.ONE;
  const digits = incrementDecimals(inc);
  const fixed = dec.toFixed(digits);
  const negative = fixed.startsWith("-");
  const unsigned = negative ? fixed.slice(1) : fixed;
  const [intPart = "0", fracPart = ""] = unsigned.split(".");

  const locale = (options.locale ?? "id-ID").replaceAll("_", "-");
  const sampleParts = new Intl.NumberFormat(locale).formatToParts(1234.5);
  const groupSep = sampleParts.find(p => p.type === "group")?.value ?? ".";
  const decimalSep = sampleParts.find(p => p.type === "decimal")?.value ?? ",";

  const groupedInt = intPart.replace(/\B(?=(\d{3})+(?!\d))/g, groupSep);
  const formattedNumber = digits > 0 ? `${groupedInt}${decimalSep}${fracPart}` : groupedInt;
  const symbol = options.symbol ?? "Rp";
  const sign = negative ? "-" : "";
  if (!symbol) return `${sign}${formattedNumber}`;
  if (options.position === "after") {
    return `${sign}${formattedNumber}\u00a0${symbol}`;
  }
  return `${sign}${symbol}${formattedNumber}`;
}

/**
 * Parse user-typed currency/quantity text in `id-ID` or `en-US` style into an exact `Decimal`.
 * Strips currency symbol, spaces, and thousands separators safely.
 */
export function parseUserDecimal(input: string, locale = "id-ID"): Decimal | null {
  const cleaned = input.trim().replace(/^Rp\s*/i, "").replace(/\s+/g, "");
  if (!cleaned) return null;
  const loc = locale.replaceAll("_", "-");
  const parts = new Intl.NumberFormat(loc).formatToParts(1234.5);
  const groupSep = parts.find(p => p.type === "group")?.value ?? ".";
  const decimalSep = parts.find(p => p.type === "decimal")?.value ?? ",";

  let normalized = cleaned;
  // If both separators appear, strip groupSep and convert decimalSep -> "."
  if (normalized.includes(groupSep) && normalized.includes(decimalSep)) {
    normalized = normalized.replaceAll(groupSep, "").replace(decimalSep, ".");
  } else if (decimalSep === "," && normalized.includes(",")) {
    normalized = normalized.replaceAll(".", "").replace(",", ".");
  } else if (groupSep === "." && normalized.includes(".")) {
    // Disambiguate "50.000" (thousands in id-ID) vs "1.5" (decimal):
    // Multiple dots or exactly 3 digits after a single dot when integer prefix is 1-3 digits -> thousands.
    const segments = normalized.split(".");
    if (segments.length > 2 || (segments.length === 2 && segments[1]!.length === 3 && /^\d{1,3}$/.test(segments[0]!.replace(/^[+-]/, "")))) {
      normalized = segments.join("");
    }
  } else if (groupSep === "," && normalized.includes(",")) {
    normalized = normalized.replaceAll(",", "");
  }
  return Decimal.tryParse(normalized);
}
