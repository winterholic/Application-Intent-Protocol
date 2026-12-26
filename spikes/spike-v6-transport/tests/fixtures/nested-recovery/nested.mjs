// Each leaf body execution emits leaf-run-<attempt>; leaf-effect has a stable key so a journal replay is not another event.
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

export async function leaf(input, ctx) {
  await ctx.events.publish("notifications", `leaf-run-${ctx.job.attempt}`, {run: ctx.job.attempt});
  await ctx.events.publish("notifications", "leaf-effect", {n: input.n});
  return {n: input.n};
}
export async function root(input, ctx) {
  await ctx.events.publish("notifications", `root-started-${ctx.job.attempt}`, {attempt: ctx.job.attempt});
  if (input.holdMs > 0 && ctx.job.attempt === 1) await sleep(input.holdMs);
  return await ctx.jobs.run("nestLeaf", {n: input.n}, "child");
}
export async function crashLeaf(input, ctx) {
  await ctx.events.publish("notifications", `leaf-run-${ctx.job.attempt}`, {run: ctx.job.attempt});
  await ctx.events.publish("notifications", "leaf-effect", {n: input.n});
  if (ctx.job.attempt === 1) process.exit(7);
  return {n: input.n};
}
export async function crashRoot(input, ctx) {
  return await ctx.jobs.run("nestCrashLeaf", {n: input.n}, "child");
}
export async function slowLeaf(input, ctx) {
  await ctx.events.publish("notifications", `leaf-run-${ctx.job.attempt}`, {run: ctx.job.attempt});
  await ctx.events.publish("notifications", "leaf-effect", {n: input.n});
  if (ctx.job.attempt === 1) await sleep(40000);
  return {n: input.n};
}
export async function slowRoot(input, ctx) {
  return await ctx.jobs.run("nestSlowLeaf", {n: input.n}, "child");
}
export async function driftRoot(input, ctx) {
  if (ctx.job.attempt === 1) {
    await ctx.jobs.run("nestLeaf", {n: input.n}, "child");
    throw ctx.retryLater("retry with a drifted child input");
  }
  return await ctx.jobs.run("nestLeaf", {n: input.n + 1}, "child");
}
