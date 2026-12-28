export async function settle(input, ctx) {
  const page = await ctx.data.read({ read: "Order", select: ["id", "paid"] });
  let paid = 0;
  for (const row of page.rows) {
    if (row.paid) continue;
    const result = await ctx.data.apply("Order", "pay", [row.id], `pay-${row.id}`);
    paid += result.changed.length;
  }
  let denied = "none";
  try {
    await ctx.data.apply("Order", "pay", [input.other], "pay-other");
  } catch (error) {
    denied = error.code;
  }
  const first = page.rows[0].id;
  const again = await ctx.data.apply("Order", "pay", [first], `pay-${first}`);
  return { paid, visible: page.rows.length, denied, replayed: again.changed.length === 1 };
}
export async function sneaky(input, ctx) {
  const result = await ctx.data.apply("Order", "pay", ["11"], "sneak");
  return { paid: result.changed.length };
}
export async function crashy(input, ctx) {
  const before = await ctx.data.read({ read: "Order", select: ["id", "paid"] });
  const seenPaid = before.rows.find((row) => row.id === 11).paid;
  const result = await ctx.data.apply("Order", "pay", [11], "crash-pay");
  // The first attempt dies after the committed transition; the retry must replay the journal.
  if (!seenPaid) process.exit(1);
  return { seenPaid, changed: result.changed.length };
}
export async function receive(input, ctx) {
  const event = JSON.parse(input.body);
  const result = await ctx.data.apply("Order", "pay", [event.order], `hook-${event.order}`);
  return { paid: result.changed.length };
}
export async function sweep(input, ctx) {
  const page = await ctx.data.read({ read: "Order", select: ["id", "paid"] });
  let paid = 0;
  for (const row of page.rows.filter((row) => !row.paid)) {
    paid += (await ctx.data.apply("Order", "pay", [row.id], `sweep-${row.id}`)).changed.length;
  }
  return { paid };
}
export async function fulfil(input, ctx) {
  const event = JSON.parse(input.event);
  const result = await ctx.data.apply("Order", "ship", [event.sourceId], `ship-${event.id}`);
  return { shipped: result.changed.length };
}
export async function modifyNote(input, ctx) {
  const values = {owner: 1, title: "initial", version: 0, stock: 10};
  const id = await ctx.data.create("JobNote", values, "create");
  const duplicate = await ctx.data.create("JobNote", values, "create");
  const edited = await ctx.data.apply("JobNote", "edit", [id], "edit", {title: "edited"}, {version: 0});
  const replay = await ctx.data.apply("JobNote", "edit", [id], "edit", {title: "edited"}, {version: 0});
  let conflict = false;
  try {
    await ctx.data.apply("JobNote", "edit", [id], "stale", {title: "stale"}, {version: 0});
  } catch (error) {
    conflict = error.code === "WIRE.CONFLICT";
  }
  await ctx.data.apply("JobNote", "take", [id], "take", undefined, undefined, {qty: 3});
  let denied = "none";
  try {
    await ctx.data.create("JobNote", {...values, owner: 2}, "hidden-owner");
  } catch (error) {
    denied = error.code;
  }
  return {id, replayed: id === duplicate && edited.changed.length === 1 && replay.changed.length === 1, conflict, denied};
}

export async function collectWindow(input, ctx) {
  const query = { read: "CollectionCursor", select: ["id", "cursor", "collected", "version"], filter: [{ field: "id", op: "eq", value: input.checkpoint }] };
  const before = (await ctx.data.read(query)).rows[0];
  // A fresh advance must move forward. On replay, the journal decides whether
  // the old version was already applied; do not reconstruct it from current state.
  if (before?.version === input.version && (input.cursor <= before.cursor || input.collected < before.collected)) {
    throw ctx.reject("BAD_WINDOW", "collection checkpoint must advance");
  }
  // Reconstruct the exact effect from immutable job input, not the latest cursor.
  const receipt = await ctx.data.apply("CollectionCursor", "advance", [input.checkpoint], "advance-window",
    { cursor: input.cursor, collected: input.collected }, { version: input.version });
  if (before?.version === input.version) process.exit(1);
  // Report this effect's receipt, not another collector's later checkpoint.
  return { changed: receipt.changed.length, cursor: input.cursor, collected: input.collected, version: input.version + 1 };
}

export async function normalizeDocument(input, ctx) {
  const bytes = Buffer.from(input.text.replace(/\r\n?/g, "\n"), "utf8");
  const file = await ctx.files.put("documents", {
    name: "normalized.txt", mediaType: "text/plain", base64: bytes.toString("base64"),
  }, "document-v1");
  const receipt = await ctx.events.publish("documentReady", "ready-v1", { fileId: file.id, bytes: bytes.length });
  if (ctx.job.attempt === 1) process.exit(1);
  return { fileId: file.id, cursor: receipt.cursor, bytes: bytes.length };
}
