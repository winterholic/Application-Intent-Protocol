// Worker for clinic.aip. Every business rule lives in the definition; this code only calls the declared transition, create, read and
// child job, and reports what the parent saw when a child is refused.
const seen = (error) => ({ code: String(error.code ?? ""), app: String(error.appCode ?? "") });
export function checkRoom() { return { ok: true }; }
export function holdSlot() { return { ok: true }; }
export async function closeVia(input, ctx) {
  await ctx.data.apply("Visit", "close", [input.visit], "via-" + input.visit, undefined, undefined, { billed: input.billed });
  return { code: "CLOSED" };
}
export async function closeJob(input, ctx) {
  await ctx.data.apply("Visit", "close", [input.visit], "close-" + input.visit, undefined, undefined, { billed: input.billed });
  return { ok: true };
}
export async function invoiceJob(input, ctx) {
  await ctx.data.create("Invoice", { visit: input.visit }, "invoice-" + input.visit);
  return { ok: true };
}
export async function rosterJob(input, ctx) {
  try {
    const page = await ctx.data.read({ read: "Visit", select: ["id"], limit: input.limit });
    return { rows: page.rows.length, code: "OK" };
  } catch (error) { return { rows: 0, code: seen(error).code }; }
}
const child = (name, pick) => async (input, ctx) => {
  try { await ctx.jobs.run(name, pick(input), "child"); return { ok: true, code: "OK", app: "" }; }
  catch (error) { return { ok: false, ...seen(error) }; }
};
export const viaClose = child("closeJob", (i) => ({ visit: i.visit, billed: i.billed }));
export const viaHold = child("holdSlot", (i) => ({ minutes: i.minutes }));
export const viaInvoice = child("invoiceJob", (i) => ({ visit: i.visit }));
export async function viaRoster(input, ctx) {
  try { const out = await ctx.jobs.run("rosterJob", { limit: input.limit }, "child"); return { rows: out.rows, code: out.code }; }
  catch (error) { return { rows: 0, code: seen(error).code }; }
}
export async function rawHold(input, ctx) { await ctx.jobs.run("holdSlot", { minutes: input.minutes }, "child"); return { ok: true }; }
export async function rawClose(input, ctx) { await ctx.jobs.run("closeJob", { visit: input.visit, billed: input.billed }, "child"); return { ok: true }; }
