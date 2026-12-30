// Two ways to fan an event out, differing only in whether a subscription's state is read again right before its send. A
// deactivation that commits after the list was read is invisible to `fanoutListed`; `fanoutChecked` narrows the window to the
// gap between its re-read and the send. A send already in flight cannot be recalled by either, and the subscriber dedupes on
// `webhook-id`, which is the same on every retry.
export async function fanoutListed(input, ctx) {
  const event = { type: "order.paid", event: input.event };
  const page = await ctx.data.read({ read: "Subscription", select: ["id", "url", "active"] });
  let delivered = 0;
  for (const subscription of page.rows.filter((row) => row.active)) {
    await ctx.webhooks.deliver("subscribers", subscription.url, event, `${input.event}-${subscription.id}`);
    delivered++;
  }
  return { delivered, skipped: 0 };
}

export async function fanoutChecked(input, ctx) {
  const event = { type: "order.paid", event: input.event };
  const page = await ctx.data.read({ read: "Subscription", select: ["id", "url", "active"] });
  let delivered = 0, skipped = 0;
  for (const subscription of page.rows.filter((row) => row.active)) {
    const fresh = await ctx.data.read({ read: "Subscription", select: ["id", "active"], filter: [{ field: "id", op: "eq", value: subscription.id }] });
    if (!fresh.rows[0]?.active) { skipped++; continue; }
    await ctx.webhooks.deliver("subscribers", subscription.url, event, `${input.event}-${subscription.id}`);
    delivered++;
  }
  return { delivered, skipped };
}
