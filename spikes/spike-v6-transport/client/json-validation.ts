// Rust strings and JSON wire keys consist of Unicode scalar values, not
// isolated UTF-16 surrogates. The u flag preserves valid supplementary pairs.
export function unicodeScalarText(value: string): boolean {
  return !/[\uD800-\uDFFF]/u.test(value);
}

export function validJson(value: unknown, seen = new Set<object>()): boolean {
  if (typeof value === "string") return unicodeScalarText(value);
  if (value === null || typeof value === "boolean") return true;
  if (typeof value === "number") return Number.isFinite(value);
  if (typeof value !== "object" || seen.has(value)) return false;
  const prototype = Object.getPrototypeOf(value);
  if (!Array.isArray(value) && prototype !== Object.prototype && prototype !== null) return false;
  if (Object.getOwnPropertySymbols(value).length !== 0) return false;
  seen.add(value);
  const keys = Object.keys(value);
  const valid = Array.isArray(value)
    ? keys.length === value.length && keys.every((key, index) => key === String(index)) && value.every((item) => validJson(item, seen))
    : Object.entries(value).every(([key, item]) => unicodeScalarText(key) && validJson(item, seen));
  seen.delete(value);
  return valid;
}

// Managed payloads are JSON values, not arbitrary objects with implicit
// JSON.stringify conversions. Optional properties of outer request envelopes
// are handled separately by the transport.
export function snapshotJsonValue(value: unknown, maxBytes: number): unknown {
  if (!validJson(value)) throw new Error("invalid JSON value");
  const encoded = JSON.stringify(value);
  if (typeof encoded !== "string" || new TextEncoder().encode(encoded).byteLength > maxBytes) {
    throw new Error("JSON payload exceeds byte limit");
  }
  const snapshot = JSON.parse(encoded);
  if (!validJson(snapshot)) throw new Error("invalid JSON snapshot");
  return snapshot;
}
