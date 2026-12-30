export function measure(input) {
  return { length: [...input.text].length };
}

async function codeOf(call) {
  try {
    await call();
    return "none";
  } catch (error) {
    return error.code ?? "UNKNOWN";
  }
}

export async function sweep(input, ctx) {
  const base = { read: "Ticket", select: ["id", "seq"], filter: [{ field: "seq", op: "lte", value: input.upTo }], sort: [{ field: "seq", dir: "asc" }, { field: "id", dir: "asc" }], limit: 2 };
  // Offset pages: the policy and the declared budget bound every page; the caller never sees the other owner's rows.
  const offsetIds = [];
  for (let offset = 0; offset < 100; offset += 2) {
    const page = await ctx.data.read({ ...base, offset });
    offsetIds.push(...page.rows.map((row) => row.id));
    if (page.rows.length < 2) break;
  }
  // Keyset pages: the next boundary is derived from the last visible row.
  const cursorIds = [];
  let after;
  for (let guard = 0; guard < 50; guard++) {
    const page = await ctx.data.read(after ? { ...base, after } : base);
    cursorIds.push(...page.rows.map((row) => row.id));
    if (page.rows.length < 2) break;
    const last = page.rows[page.rows.length - 1];
    after = { seq: last.seq, id: last.id };
  }
  // An aggregate resolves to `{ value }`: exactly one scalar, null for an empty population.
  const { value: total } = await ctx.data.aggregate("Ticket", "openSeq", {});
  const first = offsetIds[0];
  const closed = (await ctx.data.apply("Ticket", "close", [first], `close-${first}`)).changed.length;
  const hidden = await codeOf(() => ctx.data.read({ read: "Ticket", select: ["id", "note"] }));
  const overBudget = await codeOf(() => ctx.data.read({ read: "Ticket", select: ["id"], limit: 4 }));
  return { offsetIds: offsetIds.join(","), cursorIds: cursorIds.join(","), total, closed, hidden, overBudget };
}

// `read.Ticket` is the only read grant: the host ends the whole invocation on another resource, whatever the extension catches.
export async function peek(input, ctx) {
  let caught = "none";
  try {
    // An aggregate smuggled into a read grant is the planner's entry point, not the read's.
    await ctx.data.read(input.which === "secret" ? { read: "Secret", select: ["id", "body"] } : { read: "Ticket", select: ["id"], aggregate: "Ticket.openSeq" });
  } catch (error) {
    caught = error.code ?? "UNKNOWN";
  }
  return { caught };
}

// An unstable write key ends the run before any SQL; the extension cannot catch it and continue.
export async function unkeyed(input, ctx) {
  let caught = "none";
  try {
    await ctx.data.apply("Ticket", "close", [input.id], "x".repeat(101));
  } catch (error) {
    caught = error.code ?? "UNKNOWN";
  }
  return { caught };
}

// The declared `check` on Ticket decides this transition exactly as it does for a direct /apply.
export async function renameTicket(input, ctx) {
  return { outcome: await codeOf(() => ctx.data.apply("Ticket", "rename", [input.id], input.key, { title: input.title })) };
}
