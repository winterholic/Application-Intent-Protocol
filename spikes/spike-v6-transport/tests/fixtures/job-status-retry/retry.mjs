// A provider call whose answer the extension does not handle itself: a declared status ends the attempt.
export async function charge(input, ctx) {
  const reply = await ctx.http.call("crm", {}, "charge");
  return { status: reply.status, attempt: ctx.job.attempt };
}
// The extension catches the error of the call and reports its code, so the job does not retry.
export async function chargeCatch(input, ctx) {
  try {
    await ctx.http.call("crm", {}, "charge");
    return { code: "OK", attempt: ctx.job.attempt };
  } catch (error) {
    return { code: error.code, attempt: ctx.job.attempt };
  }
}
// A nested step whose own provider call is answered with a declared status: the parent attempt ends with the same retry.
export async function chargeChild(input, ctx) {
  const reply = await ctx.http.call("crm", {}, "charge");
  return { status: reply.status, attempt: ctx.job.attempt };
}
export async function chargeParent(input, ctx) {
  return await ctx.jobs.run("chargeChild", {}, "child");
}
