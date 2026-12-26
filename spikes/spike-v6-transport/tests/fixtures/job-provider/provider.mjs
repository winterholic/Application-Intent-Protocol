// Managed jobs of an actor-only app: pull a report from an outbound provider, parse it, publish the result as a managed file.
function summarize(topic, body, ctx) {
  const items = body?.items;
  if (!Array.isArray(items) || items.length === 0 || items.length > 100) throw ctx.reject("BAD_REPORT", "items missing");
  let total = 0;
  for (const item of items) {
    if (!Number.isInteger(item.qty) || !Number.isInteger(item.price) || item.qty < 0 || item.price < 0) throw ctx.reject("BAD_REPORT", "item shape");
    total += item.qty * item.price;
  }
  return { topic, items, total };
}

function asFile(report) {
  return { name: "report.json", mediaType: "application/json", base64: Buffer.from(JSON.stringify(report)).toString("base64") };
}

export async function importReport(input, ctx) {
  // One effect key per attempt: a recorded 503 of attempt 1 must not be replayed as attempt 2's answer.
  const response = await ctx.http.call("provider", { topic: input.topic }, `pull-${ctx.job.attempt}`);
  if (response.status === 503) throw ctx.retryLater("provider unavailable");
  const report = summarize(input.topic, response.body, ctx);
  const file = await ctx.files.put("reports", asFile(report), "report-v1");
  return { fileId: file.id, items: report.items.length, total: report.total, attempt: ctx.job.attempt };
}

export async function stageThenRetry(input, ctx) {
  const file = await ctx.files.put("reports", asFile({ topic: input.topic }), "stage-v1");
  if (ctx.job.attempt < 2) throw ctx.retryLater("not yet");
  return { fileId: file.id, attempt: ctx.job.attempt };
}

export async function neverReady(input, ctx) {
  await ctx.files.put("reports", asFile({ topic: input.topic, attempt: ctx.job.attempt }), `never-${ctx.job.attempt}`);
  throw ctx.retryLater("never ready");
}

// Declared `access files.reports` only: the provider endpoint was never granted to this job.
export async function noGrant(input, ctx) {
  const response = await ctx.http.call("provider", { topic: input.topic }, "ungranted");
  const file = await ctx.files.put("reports", asFile({ status: response.status }), "x-v1");
  return { fileId: file.id };
}

// Declared `files.reports` only: another bucket was never granted.
export async function wrongBucket(input, ctx) {
  const file = await ctx.files.put("uploads", asFile({ topic: input.topic }), "x-v1");
  return { fileId: file.id };
}
