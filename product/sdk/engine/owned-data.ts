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
