export async function payThenFail(input, ctx) {
  await ctx.data.apply("Order", "pay", [input.id]);
  throw new Error("failure after the transition");
}
export async function payThenCall(input, ctx) {
  const result = await ctx.data.apply("Order", "pay", [input.id], "pay-first");
  // The provider drops the connection after reading the request: the outcome is unknown and the job fails.
  await ctx.http.call("crm", {}, "notify");
  return { paid: result.changed.length };
}
