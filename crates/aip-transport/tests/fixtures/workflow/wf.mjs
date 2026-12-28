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
