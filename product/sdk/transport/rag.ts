import type { ManagedSend } from "./infrastructure.ts";
import { failure } from "./request-id.ts";

export type RagCitation = Readonly<{ sourceId: string; documentId: string; chunkIndex: number; source: string }>;
export type RagHit = Readonly<{ text: string; score: number; citation: RagCitation }>;
export type RagAnswer = Readonly<{ answer: string; citations: readonly RagCitation[] }>;
export type RagSearchOptions = Readonly<{ topK?: number; minScore?: number }>;

// Absolute native RAG engine bounds, independent of each deployment's
// configured corpus size and chunk length. Rust counts Unicode scalars,
// not UTF-16 code units or rendered graphemes.
const MAX_CHUNK_SCALARS = 2048;
const MAX_CORPUS_CHUNKS = 100_000;

function fail(code: string, response?: unknown): never { throw failure(code, code, response); }
function record(value: unknown): value is Record<string, unknown> { return value !== null && typeof value === "object" && !Array.isArray(value); }
function text(value: unknown, max: number): value is string {
  if (typeof value !== "string" || value.length === 0 || value.length > max || value.includes("\0") || /[\uD800-\uDFFF]/u.test(value)) return false;
  return new TextEncoder().encode(value).length <= max;
}
function nonBlank(value: string): boolean {
  // Rust str::trim uses Unicode White_Space, unlike ECMAScript trim (FEFF/NEL).
  return /[^\p{White_Space}]/u.test(value);
}
// A JSON array has a data property at every index. Do not trust injected
// transport arrays to implement map or invoke element accessors.
function resultArray(value: unknown, max: number, response: unknown): unknown[] {
  if (!Array.isArray(value) || value.length > max) fail("CLIENT.PROTOCOL_ERROR", response);
  const length = value.length;
  const items: unknown[] = [];
  for (let index = 0; index < length; index++) {
    const descriptor = Object.getOwnPropertyDescriptor(value, String(index));
    if (!descriptor || !descriptor.enumerable || !("value" in descriptor)) fail("CLIENT.PROTOCOL_ERROR", response);
    items.push(descriptor.value);
  }
  return items;
}
function citation(value: unknown, response: unknown): RagCitation {
  if (!record(value) || !text(value.sourceId,256) || !text(value.documentId,256) || !text(value.source,2048) ||
    !Number.isSafeInteger(value.chunkIndex) || (value.chunkIndex as number) < 0 || (value.chunkIndex as number) >= MAX_CORPUS_CHUNKS) fail("CLIENT.PROTOCOL_ERROR", response);
  return Object.freeze({sourceId:value.sourceId,documentId:value.documentId,source:value.source,chunkIndex:value.chunkIndex as number});
}
function citations(values: readonly unknown[], response: unknown): readonly RagCitation[] {
  const documents = new Map<string, Set<number>>();
  return Object.freeze(values.map((value,index)=>{
    const item = citation(value, response);
    if (item.sourceId !== `S${index+1}`) fail("CLIENT.PROTOCOL_ERROR", response);
    let chunks = documents.get(item.documentId);
    if (!chunks) { chunks = new Set(); documents.set(item.documentId,chunks); }
    if (chunks.has(item.chunkIndex)) fail("CLIENT.PROTOCOL_ERROR", response);
    chunks.add(item.chunkIndex);
    return item;
  }));
}
function options(value: RagSearchOptions): RagSearchOptions {
  if (!record(value)) fail("WIRE.BAD_VALUE");
  // Validate the exact enumerable snapshot that will be sent, not repeat reads
  // of caller-controlled accessors or inherited fields.
  const snapshot = {...value};
  if (Reflect.ownKeys(snapshot).some(key=>key !== 'topK' && key !== 'minScore') ||
    (snapshot.topK !== undefined && (!Number.isSafeInteger(snapshot.topK) || snapshot.topK < 1 || snapshot.topK > 100)) ||
    (snapshot.minScore !== undefined && (!Number.isFinite(snapshot.minScore) || snapshot.minScore < -1 || snapshot.minScore > 1))) fail("WIRE.BAD_VALUE");
  return snapshot;
}

export function createRagClient(send: ManagedSend, fingerprint: string) {
  if (typeof send !== "function" || typeof fingerprint !== "string" || /^[a-f0-9]{64}$/.exec(fingerprint)?.[0] !== fingerprint) fail("WIRE.BAD_VALUE");
  async function call(path: string, body: Record<string, unknown>) {
    if (!text(body.corpus,128) || /^[A-Za-z_][A-Za-z0-9_.-]*$/.exec(body.corpus)?.[0] !== body.corpus) fail("WIRE.BAD_VALUE");
    const result = await send(path,body);
    if (!record(result)) fail("CLIENT.PROTOCOL_ERROR");
    if (result.ok === false && typeof result.code === "string") throw failure(result.code, result.code, result);
    if (result.ok !== true) throw failure("CLIENT.PROTOCOL_ERROR", "CLIENT.PROTOCOL_ERROR", result);
    if (result.contractFingerprint !== fingerprint) fail("WIRE.CONTRACT_MISMATCH", result);
    return result;
  }
  return Object.freeze({
    async search(corpus: string, query: string, searchOptions: RagSearchOptions = {}): Promise<readonly RagHit[]> {
      if (!text(query,8192) || !nonBlank(query)) fail("WIRE.BAD_VALUE");
      const opts=options(searchOptions);
      const result=await call("/rag/search",{corpus,query,...opts});
      const values = resultArray(result.hits, opts.topK ?? 5, result);
      let previous = Infinity;
      const hits = values.map((hit: unknown)=>{
        if (!record(hit) || !text(hit.text,8192) || [...hit.text].length > MAX_CHUNK_SCALARS || typeof hit.score !== "number" || !Number.isFinite(hit.score) || Math.abs(hit.score)>1 ||
            Math.fround(hit.score)>Math.fround(previous) ||
            (opts.minScore !== undefined && Math.fround(hit.score)<Math.fround(opts.minScore))) fail("CLIENT.PROTOCOL_ERROR", result);
        previous = hit.score;
        return {text:hit.text,score:hit.score,citation:hit.citation};
      });
      const checked = citations(hits.map(hit=>hit.citation), result);
      return Object.freeze(hits.map((hit,index)=>Object.freeze({...hit,citation:checked[index]})));
    },
    async answer(corpus: string, question: string, searchOptions: RagSearchOptions = {}): Promise<RagAnswer> {
      if (!text(question,8192) || !nonBlank(question)) fail("WIRE.BAD_VALUE");
      const opts=options(searchOptions);
      const result=await call("/rag/answer",{corpus,question,...opts});
      if (!text(result.answer,1<<20)) fail("CLIENT.PROTOCOL_ERROR", result);
      return Object.freeze({answer:result.answer,citations:citations(resultArray(result.citations, opts.topK ?? 5, result), result)});
    },
    async index(corpus: string, documentId: string, source: string, content: string): Promise<number> {
      if (!text(documentId,256) || !text(source,2048) || !text(content,900*1024) || !nonBlank(content)) fail("WIRE.BAD_VALUE");
      const result=await call("/rag/index",{corpus,documentId,source,text:content});
      if (!Number.isSafeInteger(result.chunks) || (result.chunks as number)<1 || (result.chunks as number)>MAX_CORPUS_CHUNKS) fail("CLIENT.PROTOCOL_ERROR", result);
      return result.chunks as number;
    },
    async delete(corpus: string, documentId: string): Promise<number> {
      if (!text(documentId,256)) fail("WIRE.BAD_VALUE");
      const result=await call("/rag/delete",{corpus,documentId});
      if (!Number.isSafeInteger(result.deleted) || (result.deleted as number)<0 || (result.deleted as number)>MAX_CORPUS_CHUNKS) fail("CLIENT.PROTOCOL_ERROR", result);
      return result.deleted as number;
    },
  });
}
