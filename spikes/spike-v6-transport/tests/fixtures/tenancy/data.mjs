// A worker may only reach data through ctx.data; the server evaluates every call under the request's active tenant.
export async function closeNow(input, ctx) {
  const page = await ctx.data.read({ read: "Note", select: ["id"] });
  const result = await ctx.data.apply("Note", "close", [input.id]);
  return { id: result.changed[0], seen: page.rows.length };
}

// SEC-10: what a worker inherits from the service. It must be the explicit launch environment and nothing else.
export async function envProbe(input, ctx) {
  return { dump: JSON.stringify(Object.entries(process.env)) };
}

// SEC-02: a durable run reads inside the tenant it was queued under and leaves a file and an event that belong to that tenant only.
export async function tenantProbe(input, ctx) {
  const page = await ctx.data.read({ read: "Note", select: ["id"] });
  const file = await ctx.files.put("documents", { name: "probe.txt", mediaType: "text/plain", base64: Buffer.from("probe").toString("base64") }, "probe-v1");
  const receipt = await ctx.events.publish("documentReady", "probe-v1", { seen: page.rows.length });
  return { seen: page.rows.length, fileId: file.id, cursor: receipt.cursor };
}
