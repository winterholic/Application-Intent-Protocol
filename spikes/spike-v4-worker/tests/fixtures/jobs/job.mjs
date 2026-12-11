export async function managed(input, ctx) {
  return await ctx.http.call("echo", {text: input.text}, "charge");
}
export async function missing(input, ctx) {
  return await ctx.http.call("echo", {text: input.text});
}

export async function refused(input, ctx) {
  await ctx.http.call("echo", {text: input.text}, "charge");
  throw ctx.reject("NOT_READY", "Not ready");
}
