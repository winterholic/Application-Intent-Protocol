// Worker for warehouse.aip. Every business rule lives in the definition; this code only calls the declared transition, create, read and
// child job, and reports what the parent saw when a child is refused.
const seen = (error) => ({ code: String(error.code ?? ""), app: String(error.appCode ?? "") });
export function quote() { return { ok: true }; }
export function reserve() { return { ok: true }; }
export async function dispatchVia(input, ctx) {
  await ctx.data.apply("Pallet", "dispatch", [input.pallet], "via-" + input.pallet, undefined, undefined, { boxes: input.boxes });
  return { code: "DISPATCHED" };
}
export async function dispatchJob(input, ctx) {
  await ctx.data.apply("Pallet", "dispatch", [input.pallet], "dispatch-" + input.pallet, undefined, undefined, { boxes: input.boxes });
  return { ok: true };
}
export async function scanJob(input, ctx) {
  await ctx.data.create("Scan", { pallet: input.pallet }, "scan-" + input.pallet);
  return { ok: true };
}
export async function readJob(input, ctx) {
  try {
    const page = await ctx.data.read({ read: "Pallet", select: ["id"], limit: input.limit });
    return { rows: page.rows.length, code: "OK" };
  } catch (error) { return { rows: 0, code: seen(error).code }; }
}
const child = (name, pick) => async (input, ctx) => {
  try { await ctx.jobs.run(name, pick(input), "child"); return { ok: true, code: "OK", app: "" }; }
  catch (error) { return { ok: false, ...seen(error) }; }
};
export const viaDispatch = child("dispatchJob", (i) => ({ pallet: i.pallet, boxes: i.boxes }));
export const viaReserve = child("reserve", (i) => ({ weight: i.weight }));
export const viaScan = child("scanJob", (i) => ({ pallet: i.pallet }));
export async function viaRead(input, ctx) {
  try { const out = await ctx.jobs.run("readJob", { limit: input.limit }, "child"); return { rows: out.rows, code: out.code }; }
  catch (error) { return { rows: 0, code: seen(error).code }; }
}
export async function rawReserve(input, ctx) { await ctx.jobs.run("reserve", { weight: input.weight }, "child"); return { ok: true }; }
export async function rawDispatch(input, ctx) { await ctx.jobs.run("dispatchJob", { pallet: input.pallet, boxes: input.boxes }, "child"); return { ok: true }; }
