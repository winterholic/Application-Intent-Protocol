export async function ping(input, ctx) {
  try {
    const sent = await ctx.http.call("crm", {}, "only");
    return { status: sent.status, code: "" };
  } catch (error) {
    return { status: 0, code: error.code };
  }
}
