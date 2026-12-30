import { sumQty } from "./lib/math.mjs";

export async function tally(input, ctx) {
  const page = await ctx.data.read({ read: "Item", select: ["id", "qty"] });
  return { total: sumQty(page.rows), rows: page.rows.length };
}
