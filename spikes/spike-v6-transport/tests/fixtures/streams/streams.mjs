import { writeFileSync } from "node:fs";
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

export async function echo(input, ctx) {
  for (let i = 1; i <= input.n; i++) await ctx.stream.emit({ text: `${input.text}-${i}` });
  return { count: input.n };
}
export async function limited(input, ctx) {
  for (let i = 1; i <= input.n; i++) await ctx.stream.emit({ text: `t${i}` });
  return { count: input.n };
}
export async function hold(input, ctx) {
  await ctx.stream.emit({ text: String(process.pid) });
  await sleep(60_000);
  return { count: 1 };
}
export async function ticker(input, ctx) {
  await ctx.stream.emit({ text: String(process.pid) });
  for (let i = 1; i <= 100000; i++) {
    await sleep(50);
    await ctx.stream.emit({ text: `tick${i}` });
  }
  return { count: 100000 };
}
export async function flood(input, ctx) {
  await ctx.stream.emit({ text: String(process.pid) });
  for (let i = 1; i <= input.n; i++) {
    await ctx.stream.emit({ text: `chunk-${i}-${"x".repeat(100)}` });
    if (i % 500 === 0 && input.progress) writeFileSync(input.progress, String(i));
  }
  if (input.progress) writeFileSync(input.progress, String(input.n));
  return { count: input.n };
}
export async function badChunk(input, ctx) {
  await ctx.stream.emit({ text: 1 });
  return { count: 0 };
}
export async function refuses(input, ctx) {
  await ctx.stream.emit({ text: "before" });
  throw ctx.reject("NOT_TODAY", "오늘은 안 됨");
}
export async function crashes(input, ctx) {
  await ctx.stream.emit({ text: "before" });
  throw new Error("internal secret detail");
}
export async function shortDeadline(input, ctx) {
  await ctx.stream.emit({ text: "before" });
  await sleep(60_000);
  return { count: 0 };
}
export async function length(input) {
  return { length: input.text.length };
}

export async function relay(input, ctx) {
  let frames = 0;
  const frame_stream = ctx.http.stream("provider", { prompt: input.prompt }, input.key);
  for await (const frame of frame_stream) {
    if (frames === 0) await ctx.stream.emit({ text: String(process.pid) });
    frames++;
    await ctx.stream.emit({ text: frame.t });
  }
  return { frames, status: frame_stream.summary.status };
}

export async function ask(input, ctx) {
  const request = { messages: [{ role: "user", content: input.prompt }], maxTokens: 100 };
  if (input.mode === "system") request.messages.unshift({ role: "system", content: "x" });
  if (input.mode === "extra") request.tools = [];
  if (input.mode === "tokens") request.maxTokens = 101;
  const reply = ctx.model.stream("assistant", request, input.key);
  let chars = 0;
  for await (const part of reply) {
    await ctx.stream.emit({ type: part.type, text: part.text });
    chars += [...part.text].length;
  }
  const usage = reply.summary.usage;
  return {
    chars,
    charged: usage.chargedTokens,
    input: usage.reported ? usage.inputTokens : -1,
    output: usage.reported ? usage.outputTokens : -1,
    finish: reply.summary.finishReason ?? "",
  };
}
