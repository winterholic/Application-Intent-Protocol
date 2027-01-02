// A page fetch is one stable-key effect (fetch-<url>) plus one event per execution attempt (fetch-run-<url>-<attempt>).
// "slow*" takes 2.5s so tests can cancel, expire or restart the service in the middle of a fan-out; "bad" is refused.
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

export async function fetchPage(input, ctx) {
  await ctx.events.publish("notifications", `fetch-run-${input.url}-${ctx.job.attempt}`, {run: input.url, attempt: ctx.job.attempt});
  if (input.url.startsWith("slow")) await sleep(input.url.startsWith("slowest") ? 9000 : 2500);
  else await sleep(150);
  if (input.url === "bad") throw ctx.reject("NOT_READY", "page refused");
  await ctx.events.publish("notifications", `fetch-${input.url}`, {url: input.url});
  return {length: input.url.length};
}
export async function normalPage(input, ctx) {
  await ctx.events.publish("notifications", `normal-run-${input.url}-${ctx.job.attempt}`, {run: input.url, attempt: ctx.job.attempt});
  if (input.url.startsWith("slow")) await sleep(input.url.startsWith("slowest") ? 6000 : 2500);
  return {length: input.url.length};
}
export async function merge(input) {
  return {total: input.lengths.reduce((sum, n) => sum + n, 0)};
}
export async function strict(input) {
  return {n: input.n};
}
export async function echo(input) {
  if (input.doc.startsWith("slow")) await sleep(1500);
  return {doc: input.doc};
}

// FLOW-02 saga proof (workflow-saga-worker.aip): every call leaves one event naming what it did, so the test reads the real order in
// which a real Worker ran the forward steps and their undo. An order of 13 or more cannot be shipped; an order of 14 cannot be refunded.
export async function sagaReserve(input, ctx) {
  await ctx.events.publish("notifications", `do-reserve-${input.order}`, {op: "reserve", order: input.order});
  return {hold: input.order * 100};
}
export async function sagaPay(input, ctx) {
  await ctx.events.publish("notifications", `do-pay-${input.order}`, {op: "pay", order: input.order});
  return {chargeId: input.order * 10};
}
export async function sagaShip(input, ctx) {
  if (input.order >= 13) throw ctx.reject("NOT_READY", "carrier refused");
  await ctx.events.publish("notifications", `do-ship-${input.order}`, {op: "ship", order: input.order});
  return {tracking: input.order + 1};
}
export async function sagaRelease(input, ctx) {
  await ctx.events.publish("notifications", `undo-release-${input.order}`, {op: "release", order: input.order, hold: input.hold});
  return {ok: true};
}
export async function sagaRefund(input, ctx) {
  if (input.order === 14) throw ctx.reject("NOT_READY", "provider refused the refund");
  await ctx.events.publish("notifications", `undo-refund-${input.order}`, {op: "refund", order: input.order, chargeId: input.chargeId});
  return {ok: true};
}
