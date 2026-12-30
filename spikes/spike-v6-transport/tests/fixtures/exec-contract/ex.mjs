const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function codeOf(call) {
  try {
    await call();
    return "none";
  } catch (error) {
    return error.code ?? "UNKNOWN";
  }
}

// One body for the transactional write extension and the durable job: read the caller's row, apply the internal `add`.
async function run(input, ctx) {
  const row = (await ctx.data.read({ read: "Tally", select: ["id", "total", "version"], filter: [{ field: "id", op: "eq", value: input.id }], limit: 1 })).rows[0];
  // A row the caller cannot see is simply absent: this dereference is the extension failing on what the policy hid from it.
  void row.id;
  if (input.mode === "pages") {
    const ids = [];
    let after;
    for (let guard = 0; guard < 20; guard++) {
      const page = await ctx.data.read({ read: "Tally", select: ["id"], sort: [{ field: "id", dir: "asc" }], limit: 2, ...(after ? { after } : {}) });
      ids.push(...page.rows.map((r) => r.id));
      if (page.rows.length < 2) break;
      after = { id: page.rows[page.rows.length - 1].id };
    }
    return { total: 0, seen: ids.join(",") };
  }
  // The request is a function of the input alone (absolute total, the version the caller saw): a retried attempt of a job sends the same
  // bytes under the same key and gets the journaled receipt back instead of a second add.
  const key = `add-${input.id}-${input.mode}`;
  const apply = (id) => ctx.data.apply("Tally", "add", [id], key, { total: input.amount }, { version: input.version });
  let seen = "";
  if (input.mode === "check") {
    seen = await codeOf(() => apply(input.id));
    return { total: row.total, seen };
  }
  await apply(input.id);
  switch (input.mode) {
    case "ok":
      break;
    case "throw":
      throw new Error("private-marker-7f3a");
    case "reject":
      throw ctx.reject("NOT_ALLOWED", "business rule refused");
    case "reject_bad":
      // Outside the limits of `ctx.reject` (lower case code): the platform must not pass this text on as a business reason.
      throw ctx.reject("not allowed", "private-marker-7f3a");
    case "exit":
      process.exit(7);
    case "foreign":
      // A row the caller cannot see: the extension may not reach it, whatever it does with the refusal.
      await ctx.data.apply("Tally", "add", [21], "foreign-key", { total: 1 }, { version: 0 });
      break;
    case "stall":
      await sleep(2000);
      await ctx.data.read({ read: "Tally", select: ["id"], limit: 1 });
      break;
    default:
      break;
  }
  return { total: input.amount, seen };
}

export const bump = run;
export const bumpJob = run;
export async function noInternal(input, ctx) {
  const seen = await codeOf(() => ctx.data.apply("Tally", "add", [input.id], "no-grant", { total: 1 }, { version: 0 }));
  return { total: 0, seen };
}
export async function probe(input, ctx) {
  if (input.mode === "reject") throw ctx.reject("NOT_READY", "business rule refused");
  if (input.mode === "throw") throw new Error("private-marker-7f3a");
  if (input.mode === "exit") process.exit(7);
  return { ok: true };
}
