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
// One recorded execution per attempt (hold-run) and one stable-key effect (hold-effect); only the first attempt holds.
export async function holdJob(input, ctx) {
  await ctx.events.publish("notifications", `hold-run-${input.n}-${ctx.job.attempt}`, {hold: input.n, attempt: ctx.job.attempt});
  await ctx.events.publish("notifications", `hold-effect-${input.n}`, {effect: input.n});
  if (ctx.job.attempt === 1) await sleep(input.holdMs);
  return {n: input.n};
}

// Fan-out/fan-in inside one durable lease: children n=2 is refused on purpose, the others return n*10.
export async function fanChild(input, ctx) {
  await ctx.events.publish("notifications", `fan-run-${input.n}-${ctx.job.attempt}`, {fan: input.n, attempt: ctx.job.attempt});
  await sleep(300);
  if (input.n === 2) throw ctx.reject("NOT_READY", "private child detail");
  return {n: input.n * 10};
}
export async function fanRoot(input, ctx) {
  const indexes = Array.from({length: input.count}, (_, index) => index);
  const settled = await Promise.all(indexes.map(async (index) => {
    try {
      return {index, value: (await ctx.jobs.run("fanChild", {n: index}, `fan-${index}`)).n};
    } catch (error) {
      return {index, code: String(error?.code)};
    }
  }));
  // Results are assembled by declared index, never by completion order.
  if (ctx.job.attempt === 1) throw ctx.retryLater("replay the recorded fan-in");
  const ok = settled.filter((item) => item.code === undefined);
  return {total: ok.reduce((sum, item) => sum + item.value, 0), failed: settled.length - ok.length, order: settled.map((item) => item.code ?? item.value).join(",")};
}
