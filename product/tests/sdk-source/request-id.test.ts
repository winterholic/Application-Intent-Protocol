import { test } from "node:test";
import assert from "node:assert/strict";
import { connect as rawConnect, WriteUnsettled } from "../../sdk/transport/transport.ts";
import { failure, rememberRequestId, requestIdOf, retryOf } from "../../sdk/transport/request-id.ts";

// 실패 본문의 requestId·retry를 보존하고, ID가 없으면 x-request-id 헤더를 사용한다.
const ID = "req_0123456789abcdef01234567";
const reply = (body: unknown, requestId: string | null = ID) =>
  new Response(JSON.stringify(body), { headers: requestId === null ? {} : { "x-request-id": requestId } });

function connect(impl: (path: string, body: any) => Response) {
  return rawConnect("http://spike.invalid", "session", async (url, options) => {
    const path = new URL(String(url)).pathname;
    if (path === "/session") return reply({ ok: true, principal: { actorId: "1" }, remainingMs: 60_000 });
    return impl(path, JSON.parse(String(options?.body)));
  }, { contractFingerprint: "a".repeat(64) });
}

test("거부된 읽기 오류가 요청 ID를 싣는다", async () => {
  const client = connect(() => reply({ ok: false, code: "WIRE.FILTER_NOT_ALLOWED", msg: "x" }));
  await assert.rejects(client.read({ read: "A", select: ["id"] }), (e: any) => e.code === "WIRE.FILTER_NOT_ALLOWED" && e.requestId === ID);
});

test("계약 위반 응답의 프로토콜 오류도 요청 ID를 싣는다", async () => {
  const client = connect(() => reply({ ok: true, contractFingerprint: "b".repeat(64), rows: [], deps: [] }, "proxy-7f3a9c.01_ab"));
  await assert.rejects(client.read({ read: "A", select: ["id"] }), (e: any) => e.code === "WIRE.CONTRACT_MISMATCH" && e.requestId === "proxy-7f3a9c.01_ab");
});

test("확장·operation·관리 호출의 거부도 요청 ID를 싣는다", async () => {
  const client = connect(() => reply({ ok: false, code: "WIRE.NOT_EXPOSED" }));
  await assert.rejects(client.callExtension("e", {}), (e: any) => e.code === "WIRE.NOT_EXPOSED" && e.requestId === ID);
  await assert.rejects(client.callOperation("o", {}), (e: any) => e.code === "WIRE.NOT_EXPOSED" && e.requestId === ID);
  await assert.rejects(client.callManaged("/jobs/status", {}), (e: any) => e.code === "WIRE.NOT_EXPOSED" && e.requestId === ID);
});

test("쓰기 거부 결과와 미확정 오류가 마지막 응답의 요청 ID를 싣는다", async () => {
  const rejected = connect(() => reply({ ok: false, code: "WIRE.BAD_VALUE" }));
  const outcome = await rejected.apply({ apply: "A.b" }, { key: "k1" });
  assert.deepEqual({ ok: outcome.ok, code: outcome.code, requestId: (outcome as any).requestId }, { ok: false, code: "WIRE.BAD_VALUE", requestId: ID });

  const unsettled = connect(() => reply({ ok: false, code: "WIRE.COMMIT_UNKNOWN" }, "req_aaaaaaaaaaaaaaaaaaaaaaaa"));
  await assert.rejects(unsettled.apply({ apply: "A.b" }, { key: "k2", retries: 0 }), (e: any) => e instanceof WriteUnsettled && e.requestId === "req_aaaaaaaaaaaaaaaaaaaaaaaa");
});

test("헤더가 없거나 형식이 틀리면 requestId를 만들지 않고 본문 계약은 그대로다", async () => {
  for (const header of [null, "short", "has space in it", "x".repeat(65), "semi;colon-1234"]) {
    const client = connect(() => reply({ ok: false, code: "WIRE.NOT_FOUND" }, header));
    await assert.rejects(client.read({ read: "A", select: ["id"] }), (e: any) => e.code === "WIRE.NOT_FOUND" && !Object.hasOwn(e, "requestId"), String(header));
  }
  const ok = connect(() => reply({ ok: true, tags: [], changed: [], unchanged: [] }));
  const result: any = await ok.apply({ apply: "A.b" }, { key: "k3" });
  assert.equal(result.ok, true);
  assert.equal(Object.hasOwn(result, "requestId"), false, "a success carries no requestId");
});

// CD-2: 실패 본문이 requestId(헤더와 같은 값)와 retry(레지스트리 값)를 직접 싣는다. 본문 값이 헤더보다 우선한다.
test("실패 본문의 requestId와 retry가 던져지는 오류와 쓰기 결과에 그대로 실린다", async () => {
  const bodyId = "req_bbbbbbbbbbbbbbbbbbbbbbbb";
  const client = connect(() => reply({ ok: false, code: "WIRE.DB_UNAVAILABLE", requestId: bodyId, retry: "later" }, null));
  await assert.rejects(client.read({ read: "A", select: ["id"] }), (e: any) => e.code === "WIRE.DB_UNAVAILABLE" && e.requestId === bodyId && e.retry === "later");
  const preferred = connect(() => reply({ ok: false, code: "WIRE.NOT_FOUND", requestId: bodyId, retry: "never" }));
  await assert.rejects(preferred.read({ read: "A", select: ["id"] }), (e: any) => e.requestId === bodyId && e.retry === "never");
  const outcome: any = await connect(() => reply({ ok: false, code: "WIRE.BAD_VALUE", requestId: bodyId, retry: "never" })).apply({ apply: "A.b" }, { key: "k9" });
  assert.deepEqual({ requestId: outcome.requestId, retry: outcome.retry }, { requestId: bodyId, retry: "never" });
});

test("알 수 없거나 형식이 틀린 retry는 오류에 싣지 않는다", async () => {
  for (const bad of ["sometimes", ["later"], null, 3]) {
    const client = connect(() => reply({ ok: false, code: "WIRE.NOT_FOUND", retry: bad }));
    await assert.rejects(client.read({ read: "A", select: ["id"] }), (e: any) => e.code === "WIRE.NOT_FOUND" && !Object.hasOwn(e, "retry"), String(bad));
  }
});

test("미확정 쓰기 오류는 마지막 서버 응답의 재시도 지침을 보존한다", async () => {
  const client = connect(() => reply({ ok: false, code: "WIRE.COMMIT_UNKNOWN", retry: "check-first" }));
  await assert.rejects(client.apply({ apply: "A.b" }, { key: "k-retry", retries: 0 }),
    (e: any) => e instanceof WriteUnsettled && e.requestId === ID && e.retry === "check-first");
});

test("쓰기 실패 결과도 알 수 없는 retry를 노출하지 않는다", async () => {
  const client = connect(() => reply({ ok: false, code: "WIRE.BAD_VALUE", retry: "sometimes" }));
  const outcome = await client.apply({ apply: "A.b" }, { key: "k-invalid-retry" });
  assert.equal(Object.hasOwn(outcome, "retry"), false);
});

test("invalid request ids in failure bodies never reach errors or settled writes", async () => {
  for (const invalid of [ID + "\n", ID + "\r", {}, 123, "short"]) {
    for (const header of [null, ID]) {
      const client = connect(() => reply({ ok: false, code: "WIRE.BAD_VALUE", requestId: invalid }, header));
      await assert.rejects(client.read({ read: "A", select: ["id"] }), (e: any) => e.code === "WIRE.BAD_VALUE" && e.requestId === (header ?? undefined));
      const result: any = await client.apply({ apply: "A.b" }, { key: "invalid-id" });
      assert.equal(result.requestId, header ?? undefined);
    }
  }
});

test("invalid UTF-8 response fails with the safe header id and retains an unsettled write", async () => {
  const body = Uint8Array.from([123, 34, 120, 34, 58, 34, 255, 34, 125]);
  const client = connect(() => new Response(body, { headers: { "content-type": "application/json", "x-request-id": ID } }));
  await assert.rejects(client.read({ read: "A", select: ["id"] }), (e: any) => e.code === "CLIENT.PROTOCOL_ERROR" && e.requestId === ID);
  await assert.rejects(client.apply({ apply: "A.b" }, { key: "bad-utf8", retries: 0 }), (e: any) => e instanceof WriteUnsettled && e.requestId === ID);
  assert.deepEqual(client.pending(), ["bad-utf8"]);
});

test("session identity and generated fingerprint require canonical complete strings", async () => {
  const uuid = "01234567-89ab-cdef-0123-456789abcdef";
  for (const actorId of ["42\n", uuid + "\n", "9223372036854775808", "-9223372036854775809", "01", "-0"]) {
    const client = rawConnect("http://spike.invalid", "session", async () => reply({ ok: true, principal: { actorId }, remainingMs: 1000 }));
    await assert.rejects(client.session(), { code: "CLIENT.PROTOCOL_ERROR" });
  }
  for (const actorId of ["0", "-9223372036854775808", "9223372036854775807", uuid]) {
    const client = rawConnect("http://spike.invalid", "session", async () => reply({ ok: true, principal: { actorId }, remainingMs: 1000 }));
    assert.equal((await client.session()).actorId, actorId);
  }
  assert.throws(() => rawConnect("http://spike.invalid", null, fetch, { contractFingerprint: "a".repeat(64) + "\n" }), { code: "CLIENT.PROTOCOL_ERROR" });
});

test("invalid or overlapping write result identities never settle the key", async () => {
  const request = { apply: "A.b", target: { ids: ["1"] } };
  const good = { ok: true, tags: ["A"], changed: [1], unchanged: [] };
  for (const invalid of [
    { ...good, changed: undefined }, { ...good, changed: [true] }, { ...good, changed: [{}] },
    { ...good, changed: [1, "1"] }, { ...good, unchanged: ["1"] },
    { ...good, changed: ["9223372036854775808"] }, { ...good, changed: [1.5] },
  ]) {
    let body: unknown = invalid;
    const client = connect(() => reply(body));
    await assert.rejects(client.apply(request, { key: "bad-result", retries: 0 }), { code: "CLIENT.WRITE_UNSETTLED" });
    assert.deepEqual(client.pending(), ["bad-result"]);
    body = good;
    assert.equal((await client.apply(request, { key: "bad-result", retries: 0 })).ok, true);
    assert.deepEqual(client.pending(), []);
  }
  // Legacy rounded numbers are not sufficient evidence of duplicate i64 identity.
  const legacy = connect(() => reply({ ...good, changed: [2 ** 53, 2 ** 53] }));
  assert.equal((await legacy.apply(request, { key: "legacy-rounded" })).ok, true);
});

test("modern write receipts bind explicit target partitions and deployment", async () => {
  const fingerprint = "a".repeat(64);
  const request = { apply: "A.b", target: { ids: ["10", "11"] } };
  const good = { ok: true, tags: ["A"], changed: ["10"], unchanged: ["11"], contractFingerprint: fingerprint };
  for (const bad of [{ ...good, changed: ["12"] }, { ...good, changed: [] }, { ...good, contractFingerprint: "b".repeat(64) }]) {
    let writes = 0;
    const client = rawConnect("http://spike.invalid", "session", async url =>
      String(url).endsWith("/session") ? reply({ ok: true, principal: { actorId: "1" }, remainingMs: 1000 })
        : reply(++writes === 1 ? bad : good), { contractFingerprint: fingerprint, idWire: "decimal-string-v13" });
    await assert.rejects(client.apply(request, { key: "receipt", retries: 0 }), WriteUnsettled);
    assert.deepEqual(client.pending(), ["receipt"]);
    assert.equal((await client.apply(request, { key: "receipt", retries: 0 })).ok, true);
    assert.deepEqual(client.pending(), []);
  }
});

test("modern compose receipts distinguish target partitions and self steps", async () => {
  const request = { atomic: [{ compose: "A", targets: { ids: [10, 11] }, steps: [{ transition: "b" }, { transition: "c", on: "self" }] }] };
  const good = { ok: true, tags: ["A"], applied: [{ changed: [10], unchanged: [11] }, { changed: [42], unchanged: [] }],
    created: [], ops: [{ kind: "compose", applied: [0, 2], created: [0, 0] }] };
  for (const applied of [[{ changed: [10], unchanged: [12] }, good.applied[1]], [good.applied[0], { changed: [42, 43], unchanged: [] }]]) {
    let writes = 0;
    const client = rawConnect("http://spike.invalid", "session", async url =>
      String(url).endsWith("/session") ? reply({ ok: true, principal: { actorId: "1" }, remainingMs: 1000 })
        : reply(++writes === 1 ? { ...good, applied } : good), { idWire: "safe-number-v13" });
    await assert.rejects(client.apply(request, { key: "compose", retries: 0 }), WriteUnsettled);
    assert.equal((await client.apply(request, { key: "compose", retries: 0 })).ok, true);
  }
});

test("simultaneous first implicit writes share a pending key after session discovery", async () => {
  let unblock!: () => void;
  const gate = new Promise<void>(resolve => { unblock = resolve; });
  let sessions = 0;
  const keys: string[] = [];
  const client = rawConnect("http://spike.invalid", "session", async (url, options) => {
    if (String(url).endsWith("/session")) {
      sessions++;
      await gate;
      return reply({ ok: true, principal: { actorId: "1" }, remainingMs: 1000 });
    }
    keys.push(JSON.parse(String(options?.body)).key);
    return reply({ ok: true, tags: ["A"], changed: [1], unchanged: [] });
  });
  const request = { apply: "A.b", target: { ids: ["1"] } };
  const first = client.apply(request);
  const second = client.apply(request);
  unblock();
  const outcomes = await Promise.all([first, second]);
  assert.equal(sessions, 1);
  assert.equal(keys.length, 1);
  assert.ok(outcomes.every(outcome => outcome.ok));
  assert.deepEqual(client.pending(), []);
});

test("invalid retry counts fail before acquiring a pending key", async () => {
  let calls = 0;
  const client = rawConnect("http://spike.invalid", "session", async () => { calls++; throw new Error("unexpected transport"); });
  for (const retries of [-1, 1.5, NaN, Infinity, true]) {
    await assert.rejects(client.apply({ apply: "A.b" }, { retries } as any), { code: "WIRE.BAD_VALUE" });
  }
  assert.equal(calls, 0);
  assert.deepEqual(client.pending(), []);
});

test("diagnostics never invoke response accessors and retain the safe header fallback", () => {
  let reads = 0;
  const id = "trace-header-123";
  const response = Object.fromEntries(["requestId", "retry", "appCode", "msg", "ok", "code"].map(key => [key, null]));
  for (const key of Object.keys(response)) Object.defineProperty(response, key, { enumerable: true, get() { reads++; throw new Error("accessor"); } });
  rememberRequestId(response, new Response(null, { headers: { "x-request-id": id } }));
  const error = failure("WIRE.EXTENSION_REJECTED", "safe", response);
  assert.equal(error.message, "safe");
  assert.equal(error.requestId, id);
  assert.equal(error.retry, undefined);
  assert.equal(error.appCode, undefined);
  assert.equal(reads, 0);
});

test("inherited diagnostics are ignored but own error metadata and valid business refusals survive", () => {
  const id = "trace-header-123";
  const inherited = Object.create({ requestId: "trace-inherited", retry: "later", ok: false, code: "WIRE.EXTENSION_REJECTED", appCode: "REFUSED", msg: "private" });
  assert.equal(requestIdOf(inherited), undefined);
  assert.equal(retryOf(inherited), undefined);
  assert.equal(failure("WIRE.EXTENSION_REJECTED", "safe", inherited).message, "safe");
  const own = { ok: false, code: "WIRE.EXTENSION_REJECTED", appCode: "REFUSED", msg: "Denied", retry: "never", requestId: id };
  const error = failure(own.code, "safe", own);
  assert.equal(error.message, "Denied");
  assert.equal(error.appCode, "REFUSED");
  assert.equal(error.requestId, id);
  assert.equal(error.retry, "never");
  assert.equal(retryOf(Object.assign(new Error("x"), { retry: "later" })), "later");
});
