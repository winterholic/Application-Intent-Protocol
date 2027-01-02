export async function uncaught(input, ctx) {
  return await ctx.http.call("echo", {text: input.text}, "charge");
}
export async function caught(input, ctx) {
  try {
    return await ctx.http.call("echo", {text: input.text}, "charge");
  } catch (error) {
    return {length: error.code === "WIRE.INTEGRATION_RETRY_STATUS" ? 1 : 0};
  }
}
// The extension's own refusal of another kind, after a retryable answer it caught: the ordinary outcome.
export async function caughtThenRefused(input, ctx) {
  try {
    await ctx.http.call("echo", {text: input.text}, "charge");
  } catch (error) {
    throw ctx.reject("NOT_READY", "Not ready");
  }
  return {length: 0};
}
export async function parent(input, ctx) {
  return await ctx.jobs.run("uncaughtChild", {text: input.text}, "child");
}
