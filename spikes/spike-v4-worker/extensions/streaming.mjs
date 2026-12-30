// Fixtures of the `operation stream` worker tests. Each export is one behaviour of an extension.
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

export async function count(input, ctx) {
  for (let i = 1; i <= input.n; i++) await ctx.stream.emit({ text: `t${i}` });
  return { count: input.n };
}
export async function badType(input, ctx) {
  await ctx.stream.emit({ text: 5 });
  return { count: 0 };
}
export async function extraKey(input, ctx) {
  await ctx.stream.emit({ text: "a", extra: 1 });
  return { count: 0 };
}
export async function bigChunk(input, ctx) {
  await ctx.stream.emit({ text: "x".repeat(100) });
  return { count: 1 };
}
export async function slow(input, ctx) {
  for (let i = 1; i <= input.n; i++) {
    await sleep(150);
    await ctx.stream.emit({ text: `t${i}` });
  }
  return { count: input.n };
}
export async function swallow(input, ctx) {
  try {
    for (let i = 1; i <= input.n; i++) await ctx.stream.emit({ text: `t${i}` });
  } catch (error) {
    // A caller that is gone must not be turned into a normal outcome by catching the error.
  }
  return { count: 0 };
}
export async function usesData(input, ctx) {
  await ctx.data.read({ read: "Missing", select: ["id"] });
  return { count: 0 };
}
export async function reject(input, ctx) {
  await ctx.stream.emit({ text: "first" });
  throw ctx.reject("NOT_TODAY", "오늘은 안 됨");
}
export async function crash(input, ctx) {
  await ctx.stream.emit({ text: "first" });
  throw new Error("boom");
}
export async function badOutput(input, ctx) {
  await ctx.stream.emit({ text: "first" });
  return { count: "many" };
}
export async function hang(input, ctx) {
  await ctx.stream.emit({ text: "first" });
  await new Promise(() => {});
}
export async function parallelEmits(input, ctx) {
  await Promise.all([ctx.stream.emit({ text: "a" }), ctx.stream.emit({ text: "b" }), ctx.stream.emit({ text: "c" })]);
  return { count: 3 };
}
export async function rawEmit(input, ctx) {
  await ctx._raw({ op: "stream", name: "emit", input: { chunk: { text: "a" }, other: 1 } });
  return { count: 0 };
}
