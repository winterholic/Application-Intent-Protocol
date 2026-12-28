const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

export async function nap(input) {
  await sleep(input.ms);
  return {length: input.ms};
}

// The event key is the job's journaled effect: it must exist exactly once however many attempts the run takes.
// Only the first attempt holds, so a takeover finishes at once.
export async function holdJob(input, ctx) {
  await ctx.events.publish("notifications", `hold-run-${input.n}-${ctx.job.attempt}`, {hold: input.n, attempt: ctx.job.attempt});
  await ctx.events.publish("notifications", `hold-effect-${input.n}`, {effect: input.n});
  if (ctx.job.attempt === 1) await sleep(input.holdMs);
  return {n: input.n};
}
