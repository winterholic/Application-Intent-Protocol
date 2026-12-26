// SEC-02 surfaces: every handler reads the notes its run is allowed to see and leaves them as an event of its own tenant, so a
// test can tell which tenant a trigger, a message handler or an outbox handler really executed in.
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function observe(ctx, key, extra) {
  const page = await ctx.data.read({ read: "Note", select: ["id"] });
  const ids = page.rows.map((row) => row.id).sort((a, b) => a - b);
  await ctx.events.publish("documentReady", key, { ids, ...extra });
  return ids.length;
}

export async function drainOrders(input, ctx) {
  return { n: 0 };
}
export async function consumeOrder(input, ctx) {
  const message = JSON.parse(input.message);
  return { seen: await observe(ctx, `order-${message.payload.order}`, { order: message.payload.order }) };
}
export async function onSealed(input, ctx) {
  const event = JSON.parse(input.event);
  return { seen: await observe(ctx, `sealed-${event.id}`, { source: "outbox" }) };
}
export async function onHook(input, ctx) {
  return { seen: await observe(ctx, `hook-${Date.now()}`, { source: "webhook" }) };
}
export async function tick(input, ctx) {
  return { seen: await observe(ctx, `tick-${Date.now()}`, { source: "schedule" }) };
}
export async function ticker(input, ctx) {
  for (let i = 1; i <= 100000; i++) {
    await ctx.stream.emit({ text: `tick${i}` });
    await sleep(50);
  }
  return { count: 100000 };
}

// The same probe as tests/fixtures/tenancy: a run reads inside its tenant and leaves a file and an event that belong to it only.
export async function tenantProbe(input, ctx) {
  const page = await ctx.data.read({ read: "Note", select: ["id"] });
  const file = await ctx.files.put("documents", { name: "probe.txt", mediaType: "text/plain", base64: Buffer.from("probe").toString("base64") }, "probe-v1");
  const receipt = await ctx.events.publish("documentReady", "probe-v1", { seen: page.rows.length });
  return { seen: page.rows.length, fileId: file.id, cursor: receipt.cursor };
}
