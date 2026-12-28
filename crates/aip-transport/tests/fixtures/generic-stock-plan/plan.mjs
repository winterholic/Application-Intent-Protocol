export async function stock(input, ctx) {
  const page = await ctx.data.read({read: "StockBin", select: ["id", "on_hand", "target", "planned"]});
  const selected = page.rows.filter(r => r.on_hand < r.target)
    .sort((a,b) => (a.on_hand - a.target) - (b.on_hand - b.target) || a.id - b.id)
    .slice(0, input.limit);
  const ids = selected.map(r => r.id);
  const shortage = selected.reduce((sum,r) => sum + r.target - r.on_hand, 0);
  const pending = selected.filter(r => !r.planned).map(r => r.id);
  const changed = pending.length ? (await ctx.data.apply("StockBin", "plan", pending, "plan-bins")).changed.length : 0;
  const receipt = await ctx.events.publish("stockPlan", "planned", {selected: ids, shortage, changed});
  return {selected: ids, shortage, changed, cursor: receipt.cursor};
}
