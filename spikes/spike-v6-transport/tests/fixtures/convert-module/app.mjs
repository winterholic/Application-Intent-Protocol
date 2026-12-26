import { createConverter } from "./lib/aip-convert.mjs";

const thumbnails = createConverter({ source: "uploads", output: "thumbnails" });
const documents = createConverter({ source: "uploads", output: "documents" });

export async function thumbnail(input, ctx) { return thumbnails.thumbnail(ctx, input.fileId, { maxSide: input.maxSide }); }
export async function normalize(input, ctx) { return documents.normalizeText(ctx, input.fileId); }
export async function summarize(input, ctx) { return thumbnails.summarizeCsv(ctx, input.fileId, { sumColumn: 1 }); }
export async function pdfinfo(input, ctx) { return documents.pdfInfo(ctx, input.fileId); }
export async function pdftext(input, ctx) { return documents.extractPdfText(ctx, input.fileId, { maxPages: input.maxPages }); }
export async function spin(input, ctx) {
  await ctx.files.get("uploads", input.fileId);
  for (;;) { /* only the deadline stops it */ }
}
export async function hog(input, ctx) {
  await ctx.files.get("uploads", input.fileId);
  const held = [];
  for (;;) held.push(Buffer.alloc(16 * 1024 * 1024, 1));
}
