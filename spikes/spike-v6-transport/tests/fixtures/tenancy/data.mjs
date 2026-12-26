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
