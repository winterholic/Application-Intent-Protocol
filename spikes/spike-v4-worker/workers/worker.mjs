// AIP 확장 worker(Node). 서버와 stdin/stdout JSON 줄로만 통신한다. DB 연결 정보는 받지 않는다.
import { createInterface } from "node:readline";
import { pathToFileURL } from "node:url";
import path from "node:path";

const extDir = process.argv[1];
// Extension ABI major this worker implements (product/MANAGED-EXECUTION.md "확장 ABI"). A module may declare the ABI it needs with
// `export const aipAbi = 1`; a module without the declaration was written for ABI 1. Within one major the surface only grows.
const ABI = 1;
const pending = new Map();
// Only an error constructed by ctx.reject is an intentional business refusal.
// Ordinary library errors can carry the same property names; do not expose them.
const businessRefusals = new WeakSet();
// Only the worker itself may report an unsupported ABI; an extension throwing the same code is an ordinary error.
const abiRefusals = new WeakSet();
const ABI_UNSUPPORTED = "WIRE.EXTENSION_ABI_UNSUPPORTED";
let seq = 0;
// JSON.stringify silently converts NaN and Infinity into null. They are not
// nullable AIP values, and Python's JSON encoder must reject them as well.
// Lone UTF-16 surrogates are not Unicode scalars. Reject them before the
// Rust JSON decoder sees an invalid escape, including in object keys.
const invalidScalar = (value) => /[\uD800-\uDFFF]/u.test(value);
const encode = (m) => JSON.stringify(m, (key, value) => {
  if (typeof value === "number" && !Number.isFinite(value)) throw new TypeError("non-finite JSON number");
  if (invalidScalar(key) || (typeof value === "string" && invalidScalar(value))) throw new TypeError("invalid Unicode scalar");
  return value;
}) + "\n";
const send = (m) => process.stdout.write(encode(m));
const genericError = () => ({ code: "WIRE.EXTENSION_ERROR", message: "extension exception" });

function errorFrame(error) {
  try {
    const rawCode = error?.code;
    const code = typeof rawCode === "string" ? rawCode : "WIRE.EXTENSION_ERROR";
    const rawAfterMs = code === "WIRE.RETRY_LATER" ? error?.afterMs : undefined;
    const afterMs = Number.isSafeInteger(rawAfterMs) && rawAfterMs >= 0 ? rawAfterMs : undefined;
    if (code === ABI_UNSUPPORTED) return abiRefusals.has(error) ? { code, message: "extension ABI unsupported" } : genericError();
    if (code === "WIRE.EXTENSION_REJECTED") {
      if (!businessRefusals.has(error)) return genericError();
      const appCode = error?.appCode, message = error?.message;
      // Do not coerce malformed business metadata into caller-visible text.
      if (typeof appCode !== "string" || typeof message !== "string") return genericError();
      return { code, message, appCode };
    }
    return { code, message: String(error?.message ?? error), afterMs };
  } catch {
    // Even a thrown null, primitive or object with throwing getters must
    // finish this invocation without taking down the persistent worker.
    return genericError();
  }
}

function sendError(invoke, error) {
  // Fall back only for serialization, never retry an uncertain pipe write.
  let frame;
  try {
    frame = encode({ type: "done", invoke, error: errorFrame(error) });
  } catch {
    frame = encode({ type: "done", invoke, error: genericError() });
  }
  process.stdout.write(frame);
}

function request(frame) {
  return new Promise((resolve, reject) => {
    const id = ++seq;
    pending.set(id, { resolve, reject });
    try {
      send({ ...frame, type: "call", call: id });
    } catch (error) {
      pending.delete(id);
      reject(error);
    }
  });
}

// `opts` is `true` (compensate) or `{compensate, key}`. A durable job names every write with a stable `key`, which the server journals.
const flag = (input, opts) => {
  if (opts === true) return { ...input, compensate: true };
  if (!opts || typeof opts !== "object") return input;
  const out = { ...input };
  if (opts.compensate) out.compensate = true;
  if (opts.key !== undefined) out.key = opts.key;
  return out;
};

// A pull-based async iterator over a host-owned outbound stream (`op` is http_stream or model_stream). Each step is one ctx call, so the
// provider connection is read only as fast as this extension consumes it; leaving the loop early closes the provider request.
function hostStream(call, op, name, opening) {
  const state = { summary: undefined };
  const iterator = (async function* () {
    const opened = await call(op, name, { action: "open", ...opening });
    const handle = opened.handle;
    try {
      for (;;) {
        const step = await call(op, name, { action: "next", handle });
        if (step.done) { state.summary = step.summary ?? null; return; }
        yield step.chunk;
      }
    } finally {
      if (state.summary === undefined) await call(op, name, { action: "close", handle }).catch(() => {});
    }
  })();
  Object.defineProperty(iterator, "summary", { get: () => state.summary });
  return iterator;
}

function makeCtx(token, job, actor) {
  const call = (op, name, input) => request({ token, op, name, input });
  return {
    data: {
      aggregate: (res, name, input) => call("aggregate", `${res}.${name}`, input),
      // 쓰기 확장: 공개 전이를 서버 트랜잭션 안에서 부른다. 커밋은 서버가 한다.
      apply: (res, name, ids, key, values, expect, input) =>
        call("apply", `${res}.${name}`, {
          ids: ids.map(String),
          ...(key === undefined ? {} : { key }),
          ...(values === undefined ? {} : { values }),
          ...(expect === undefined ? {} : { expect }),
          ...(input === undefined ? {} : { input }),
        }),
      // durable job과 MySQL 쓰기 확장: 공개 read 요청을 호출자(job 주체)의 정책으로 실행한다.
      read: (query) => call("read", query?.read, query),
      // durable job과 MySQL 쓰기 확장: 공개된 create(expose create)로 새 행 하나를 만든다. key는 effect 장부에 남는다. 만든 행의 id를 돌려준다.
      create: async (res, values, key) => (await call("create", res, { values, key }))?.created?.[0]?.id,
    },
    http: {
      call: (name, input, key) => call("http", name, {input,key}),
      // `operation stream` with `access http.<name>`: the named stream endpoint as an async iterator of provider frames. `.summary` is set when it ends.
      stream: (name, input, key) => hostStream(call, "http_stream", name, { input, key }),
    },
    // `operation stream` with `access model.<name>`: a typed model call. Yields `{type:"text",text}` frames; `.summary` carries the usage.
    model: { stream: (name, request, key) => hostStream(call, "model_stream", name, { request, key }) },
    // `operation stream`: `await ctx.stream.emit({...})` hands one typed chunk to the caller. It resolves when the caller's connection took the frame
    // and rejects (code WIRE.STREAM_CANCELLED, ...) when the caller is gone, the grant was revoked or a limit ended the stream.
    stream: { emit: (chunk) => call("stream", "emit", { chunk }) },
    // durable job 전용: 업무 데이터의 구독자 URL로 서명한 이벤트를 보낸다(access http.<name>, 서버 설정 outbound_webhooks).
    webhooks: { deliver: (name, url, payload, key) => call("http", name, {input: payload, key, url}) },
    files: { put: (bucket, input, key) => call("files", bucket, {...input,action:"put",key}), get: (bucket, id) => call("files", bucket, {action:"get", id}) },
    events: { publish: (stream, key, payload) => call("events", stream, {key,payload}) },
    messages: { publish: (queue, payload, key) => call("messages", queue, {payload,key}) },
    jobs: { run: (name, input, key) => call("jobs", name, {input,key}) },
    mongo: {
      find: async (collection, filter, projection, limit) => {
        const res = await call("mongo", collection, { command: "find", filter: filter ?? {}, projection, limit });
        return res?.docs ?? res;
      },
      findOne: async (collection, filter, projection) => {
        const res = await call("mongo", collection, { command: "find_one", filter: filter ?? {}, projection });
        return res?.doc;
      },
      countDocuments: async (collection, filter) => {
        const res = await call("mongo", collection, { command: "count_documents", filter: filter ?? {} });
        return res?.count ?? 0;
      },
      // Writes (write extensions and durable jobs, `access mongo.<collection>`). A write extension passes `true` (or `{compensate: true}`) to keep
      // a way back for a failed relational commit; a durable job passes `{key}` and has no saga (a retry converges on the journaled result).
      insertOne: async (collection, document, compensate) =>
        (await call("mongo", collection, flag({ command: "insert_one", document }, compensate)))?.inserted_id,
      updateOne: (collection, filter, update, upsert, compensate) =>
        call("mongo", collection, flag({ command: "update_one", filter, update, upsert: upsert ?? false }, compensate)),
      findOneAndUpdate: async (collection, filter, update, upsert, compensate) =>
        (await call("mongo", collection, flag({ command: "find_one_and_update", filter, update, upsert: upsert ?? false }, compensate)))?.doc,
      deleteOne: async (collection, filter, compensate) =>
        (await call("mongo", collection, flag({ command: "delete_one", filter }, compensate)))?.deleted ?? 0,
    },
    redis: {
      get: async (key) => {
        const res = await call("redis", key, { command: "get" });
        return res?.value;
      },
      hgetall: async (key) => {
        const res = await call("redis", key, { command: "hgetall" });
        return res?.value;
      },
      exists: async (key) => {
        const res = await call("redis", key, { command: "exists" });
        return res?.exists ?? false;
      },
      mget: (keys) => call("redis", keys?.[0] ?? "", { command: "mget", keys }),
      lrange: async (key, start = 0, stop = -1) => (await call("redis", key, { command: "lrange", start, stop }))?.values ?? [],
      replaceHashEx: async (key, fields, ttlSeconds, opts) =>
        (await call("redis", key, flag({ command: "replace_hash_ex", fields, ttl_seconds: ttlSeconds }, opts)))?.replaced ?? 0,
      // Writes (write extensions and durable jobs, `access redis "<key or prefix:*>"`; the last argument is `true` or `{compensate, key}`).
      // Every key lives at most ttlSeconds (1 .. 30 days).
      setEx: (key, value, ttlSeconds, compensate) => call("redis", key, flag({ command: "set_ex", value, ttl_seconds: ttlSeconds }, compensate)),
      setNxEx: async (key, value, ttlSeconds, compensate) =>
        (await call("redis", key, flag({ command: "set_nx_ex", value, ttl_seconds: ttlSeconds }, compensate)))?.set ?? false,
      del: async (key, compensate) => (await call("redis", key, flag({ command: "del" }, compensate)))?.deleted ?? 0,
      getdel: async (key, compensate) => (await call("redis", key, flag({ command: "getdel" }, compensate)))?.value,
      incrExpire: async (key, ttlSeconds, opts) => (await call("redis", key, flag({ command: "incr_expire", ttl_seconds: ttlSeconds }, opts)))?.value,
      expire: async (key, ttlSeconds, opts) => (await call("redis", key, flag({ command: "expire", ttl_seconds: ttlSeconds }, opts)))?.applied ?? false,
      pushTrimExpire: (key, value, maxLen, ttlSeconds, opts) =>
        call("redis", key, flag({ command: "push_trim_expire", value, max_len: maxLen, ttl_seconds: ttlSeconds }, opts)),
    },
    // 이 worker가 구현한 확장 ABI major. 확장은 `ctx.abi`로 기능을 가려 쓸 수 있다.
    abi: ABI,
    // durable job 전용: 실행 id와 몇 번째 시도인지(1부터). job이 아니면 null이다.
    job: job ?? null,
    // 호출자: 서버가 검증한 세션의 actor id(`{id}`), actor가 없으면 null. 읽기 전용 정보이며 권한을 늘리지 않는다(실험적).
    actor: actor ?? null,
    // durable job 전용: `throw ctx.retryLater("이유")`로 같은 job을 backoff 뒤 다시 시도하게 한다.
    // `{afterMs}`를 주면 기본 backoff 대신 그 시간(서버가 1초~1시간으로 맞춘다) 뒤에 다시 시도한다.
    retryLater: (reason, options) => Object.assign(new Error(String(reason ?? "WIRE.RETRY_LATER")), { code: "WIRE.RETRY_LATER", afterMs: options?.afterMs }),
    // 쓰기 확장: `throw ctx.reject("INSUFFICIENT_STOCK", "재고가 부족합니다")`는 업무상 거절이다. 서버가 쓴 것을 모두 되돌리고 호출자에게
    // WIRE.EXTENSION_REJECTED와 이 코드·메시지를 돌려준다. 코드는 대문자·숫자·밑줄 48자 이하, 메시지는 200자 이하(서버가 검사한다).
    // 코드 버그로 던진 예외는 이 경로가 아니고 WIRE.EXTENSION_ERROR로 남는다.
    reject: (appCode, message) => {
      const text = message ?? appCode;
      if (typeof appCode !== "string" || typeof text !== "string") return new Error("extension exception");
      const error = Object.assign(new Error(text), { code: "WIRE.EXTENSION_REJECTED", appCode });
      businessRefusals.add(error);
      return error;
    },
    // 시험용: 서버가 허용하지 않은 원시 요청을 보내 본다.
    _raw: (m) => request({ ...m, token }),
  };
}

const rl = createInterface({ input: process.stdin });
rl.on("line", async (line) => {
  const m = JSON.parse(line);
  if (m.type === "reply") {
    const p = pending.get(m.call);
    pending.delete(m.call);
    if (!p) return;
    // A matched host reply is either a present value (including JSON null)
    // or a code-only refusal. Never resolve missing/contradictory metadata
    // into application fallback output. Late unmatched replies stay ignored.
    const hasValue = Object.hasOwn(m, "value"), hasError = Object.hasOwn(m, "error");
    if (hasValue === hasError || (hasError && (
      m.error === null || typeof m.error !== "object" || Array.isArray(m.error) ||
      typeof m.error.code !== "string" || m.error.code.length === 0
    ))) {
      process.stderr.write("invalid matched host reply\n");
      process.exit(1);
    }
    if (hasError) p.reject(Object.assign(new Error(m.error.code), { code: m.error.code }));
    else p.resolve(m.value);
    return;
  }
  if (m.type === "invoke") {
    const [mod, fn] = m.impl.split(".");
    try {
      const ext = await import(pathToFileURL(path.join(extDir, `${mod}.mjs`)).href);
      // Fail closed before the function runs: a module that asks for a newer ABI (or declares a malformed one) must not execute.
      if (Object.hasOwn(ext, "aipAbi") && !(Number.isSafeInteger(ext.aipAbi) && ext.aipAbi >= 1 && ext.aipAbi <= ABI)) {
        const refusal = Object.assign(new Error("extension ABI unsupported"), { code: ABI_UNSUPPORTED });
        abiRefusals.add(refusal);
        throw refusal;
      }
      const out = await ext[fn](m.input, makeCtx(m.token, m.job, m.actor));
      send({ type: "done", invoke: m.invoke, output: out });
    } catch (e) {
      sendError(m.invoke, e);
    }
    return;
  }
  // The host sends only `invoke` and `reply`. Anything else is a host this worker does not understand: fail closed, never skip the frame.
  process.stderr.write("unknown host frame type\n");
  process.exit(1);
});
