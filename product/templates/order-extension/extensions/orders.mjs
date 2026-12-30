// A write extension: both orders are confirmed in the caller's transaction, under the caller's policy.
export async function confirmPair(input, ctx) {
  await ctx.data.apply("Order", "confirm", [input.a, input.b]);
  return { confirmed: 2 };
}
