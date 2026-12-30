// Rust strings and JSON wire keys consist of Unicode scalar values, not
// isolated UTF-16 surrogates. The u flag preserves valid supplementary pairs.
export function unicodeScalarText(value: string): boolean {
  return !/[\uD800-\uDFFF]/u.test(value);
}

// Copy the same data properties that were validated, without invoking
// accessors or a caller-controlled toJSON hook during a second traversal.
function copyJson(value: unknown, seen: Set<object>, omitUndefined = false): unknown {
  if (typeof value === "string" && unicodeScalarText(value)) return value;
  if (value === null || typeof value === "boolean") return value;
  if (typeof value === "number" && Number.isFinite(value)) return value;
  if (typeof value !== "object" || seen.has(value)) throw new Error("invalid JSON value");
  const prototype = Object.getPrototypeOf(value);
  const array = Array.isArray(value);
  if (array ? prototype !== Array.prototype : prototype !== Object.prototype && prototype !== null) {
    throw new Error("invalid JSON prototype");
  }
  if (Object.getOwnPropertySymbols(value).length !== 0) throw new Error("invalid JSON symbol");
  seen.add(value);
  try {
    const descriptors = Object.getOwnPropertyDescriptors(value);
    const keys = Object.keys(descriptors).filter(key => descriptors[key].enumerable);
    const hook = descriptors.toJSON;
    if (Object.hasOwn(descriptors, "toJSON") && (!("value" in hook) || typeof hook.value === "function")) {
      throw new Error("invalid JSON serialization hook");
    }
    if (array) {
      const length = descriptors.length?.value;
      if (!Number.isSafeInteger(length) || keys.length !== length || !keys.every((key, index) => key === String(index))) {
        throw new Error("invalid JSON array");
      }
      return keys.map(key => {
        const descriptor = descriptors[key];
        if (!("value" in descriptor)) throw new Error("invalid JSON accessor");
        return copyJson(descriptor.value, seen, omitUndefined);
      });
    }
    const result: Record<string, unknown> = Object.create(null);
    for (const key of keys) {
      const descriptor = descriptors[key];
      if (!unicodeScalarText(key) || !("value" in descriptor)) throw new Error("invalid JSON property");
      if (omitUndefined && descriptor.value === undefined) continue;
      result[key] = copyJson(descriptor.value, seen, omitUndefined);
    }
    return result;
  } finally {
    seen.delete(value);
  }
}

export function validJson(value: unknown, seen = new Set<object>()): boolean {
  try {
    copyJson(value, seen);
    return true;
  } catch {
    return false;
  }
}

// Managed payloads are JSON values, not arbitrary objects with implicit
// JSON.stringify conversions. Optional properties of outer request envelopes
// are handled separately by the transport.
export function snapshotJsonValue(value: unknown, maxBytes: number): unknown {
  const encoded = JSON.stringify(copyJson(value, new Set()));
  if (typeof encoded !== "string" || new TextEncoder().encode(encoded).byteLength > maxBytes) {
    throw new Error("JSON payload exceeds byte limit");
  }
  return JSON.parse(encoded);
}

/** Request envelopes permit omitted optional object fields, not implicit
 * coercion of array elements, accessors or non-JSON objects. */
export function encodeRequestJson(value: unknown): string {
  return JSON.stringify(copyJson(value, new Set(), true));
}

/** Freeze a validated, owned data tree in place. Byte buffers returned by file
 * helpers remain mutable copies; freezing a nonempty typed array throws.
 * A shallow-frozen parent is not evidence that its descendants are frozen.
 * Use an explicit stack so freezing itself does not add a recursion limit. */
export function freezeDataTree<T>(value: T): T {
  const pending: unknown[] = [value];
  const seen = new WeakSet<object>();
  while (pending.length) {
    const next = pending.pop();
    if (next === null || typeof next !== "object" || ArrayBuffer.isView(next) || seen.has(next)) continue;
    seen.add(next);
    for (const child of Object.values(next)) {
      if (child !== null && typeof child === "object") pending.push(child);
    }
    if (!Object.isFrozen(next)) Object.freeze(next);
  }
  return value;
}

// Shared response decoder for HTTP, SSE and both WebSocket protocols.
// JSON.parse establishes grammar, then scan the original text to refuse
// duplicate decoded object members (including escaped spellings). The scan
// is iterative and does not recurse with the nesting of an untrusted reply.
export function parseWireJson(text: string): any {
  const result = JSON.parse(text);
  const stack: (Set<string> | null)[] = [];
  for (let i = 0; i < text.length; i++) {
    const ch = text[i];
    if (ch === "{") stack.push(new Set());
    else if (ch === "[") stack.push(null);
    else if (ch === "}" || ch === "]") stack.pop();
    else if (ch === '"') {
      const start = i;
      // JSON.parse already established valid escape and string termination.
      for (i++; i < text.length; i++) {
        if (text[i] === "\\") i++;
        else if (text[i] === '"') break;
      }
      let next = i + 1;
      while (next < text.length && " \t\r\n".includes(text[next])) next++;
      if (text[next] === ":") {
        const key: string = JSON.parse(text.slice(start, i + 1));
        const keys = stack.at(-1);
        if (!keys || keys.has(key)) throw new Error("duplicate JSON member");
        keys.add(key);
      }
    }
  }
  if (!validJson(result)) throw new Error("invalid JSON response");
  return result;
}
