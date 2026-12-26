// A job that calls an integration which acts with the submitting user's own OAuth link. A refusal is reported as data.
export async function whoami(input, ctx) {
  try {
    const response = await ctx.http.call("drive", { n: input.n }, `who-${input.n}-${ctx.job.attempt}`);
    return { who: String(response.body?.user ?? response.body?.preferred_username ?? ""), status: response.status, code: "" };
  } catch (error) {
    return { who: "", status: 0, code: error.code };
  }
}
