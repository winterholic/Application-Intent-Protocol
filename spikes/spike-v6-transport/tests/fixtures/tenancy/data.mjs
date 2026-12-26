// A worker may only reach data through ctx.data; the server evaluates every call under the request's active tenant.
export async function closeNow(input, ctx) {
  const page = await ctx.data.read({ read: "Note", select: ["id"] });
  const result = await ctx.data.apply("Note", "close", [input.id]);
  return { id: result.changed[0], seen: page.rows.length };
}
