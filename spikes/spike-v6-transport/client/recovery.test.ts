import { test } from "node:test";
import assert from "node:assert/strict";
import { connect as rawConnect, WriteUnsettled } from "./transport.ts";

const request = { apply: "MemberAlarm.read", target: { ids: ["1"] } };
const query = { read: "MemberAlarm", select: ["id"] };
const reply = (body: unknown) => new Response(JSON.stringify(body));

// 전송 실패 실험과 서버 principal 확인을 분리한다. 세션 계약 반례는 session.test.ts에서 검사한다.
function connect(base: string, token: string | null, impl: typeof fetch) {
  return rawConnect(base, token, async (url, options) => {
    if (String(url).endsWith("/session")) return reply({ ok: true, principal: { actorId: "1" }, remainingMs: 60_000 });
    return impl(url, options);
  });
}

test("같은 미확정 키를 여러 번 재시도해도 확정 뒤 캐시 저장을 재개", async () => {
  let offline = true;
  const fetcher: typeof fetch = async (_url, options) => {
    if (offline) throw new TypeError("offline");
    const body = JSON.parse(String(options?.body));
    return reply(body.query ? { ok: true, rows: [1], deps: ["MemberAlarm"], maxAgeMs: 1000 } : { ok: true, changed: [1], unchanged: [], tags: ["MemberAlarm"] });
  };
  const client = connect("http://spike.invalid", "session", fetcher);
  await assert.rejects(client.apply(request, { key: "one", retries: 0 }), WriteUnsettled);
  await assert.rejects(client.apply(request, { key: "one", retries: 0 }), WriteUnsettled);
  assert.deepEqual(client.pending(), ["one"]);
  offline = false;
  await client.retryPending();
  assert.deepEqual(client.pending(), []);
  assert.equal((await client.read(query)).stored, true);
});

test("응답 유실 뒤 인증 만료는 이전 쓰기의 롤백 증거가 아님", async () => {
  let mode = "lost";
  const fetcher: typeof fetch = async () => {
    if (mode === "lost") throw new TypeError("response lost after commit");
    if (mode === "expired") return reply({ ok: false, code: "WIRE.TOKEN_EXPIRED" });
    return reply({ ok: true, changed: [1], unchanged: [], tags: ["MemberAlarm"], replayed: true });
  };
  const client = connect("http://spike.invalid", "session", fetcher);
  await assert.rejects(client.apply(request, { key: "one", retries: 0 }), WriteUnsettled);
  mode = "expired";
  assert.deepEqual(await client.retryPending(), []);
  assert.deepEqual(client.pending(), ["one"]);
  mode = "restored";
  assert.equal((await client.retryPending())[0].replayed, true);
  assert.deepEqual(client.pending(), []);
});

test("미확정 키를 다른 본문으로 재사용해도 원래 복구 요청을 잃지 않음", async () => {
  let offline = true;
  const seen: unknown[] = [];
  const fetcher: typeof fetch = async (_url, options) => {
    const body = JSON.parse(String(options?.body));
    seen.push(body.request);
    if (offline) throw new TypeError("offline");
    return reply({ ok: true, changed: [1], unchanged: [], tags: ["MemberAlarm"], replayed: true });
  };
  const client = connect("http://spike.invalid", "session", fetcher);
  await assert.rejects(client.apply(request, { key: "one", retries: 0 }), WriteUnsettled);
  const other = { apply: "MemberAlarm.read", target: { ids: ["2"] } };
  const mismatch = await client.apply(other, { key: "one", retries: 0 }).catch((e) => ({ code: e.code }));
  assert.equal(mismatch.code, "WIRE.IDEMPOTENCY_MISMATCH");
  offline = false;
  await client.retryPending();
  assert.deepEqual(seen.at(-1), request);
});

test("같은 키의 동시 호출은 하나의 전송과 복구 결과를 공유", async () => {
  let release!: () => void;
  const gate = new Promise<void>((resolve) => (release = resolve));
  let calls = 0;
  const fetcher: typeof fetch = async () => {
    calls++;
    if (calls === 1) {
      await gate;
      throw new TypeError("response lost");
    }
    return reply({ ok: true, changed: [1], unchanged: [], tags: ["MemberAlarm"], replayed: true });
  };
  const client = connect("http://spike.invalid", "session", fetcher);
  const a = client.apply(request, { key: "same" });
  const b = client.apply(request, { key: "same" });
  await new Promise<void>((resolve) => setImmediate(resolve));
  assert.equal(calls, 1);
  const mismatch = await client.apply({ ...request, target: { ids: ["2"] } }, { key: "same" });
  assert.equal(mismatch.code, "WIRE.IDEMPOTENCY_MISMATCH");
  release();
  assert.deepEqual(await a, await b);
  assert.equal(calls, 2);
  assert.deepEqual(client.pending(), []);
});

test("원본과 오류의 request를 바꿔도 복구는 최초 JSON을 사용", async () => {
  const original = structuredClone(request);
  let offline = true;
  let sent: unknown;
  const fetcher: typeof fetch = async (_url, options) => {
    sent = JSON.parse(String(options?.body)).request;
    if (offline) throw new TypeError("offline");
    return reply({ ok: true, changed: [1], unchanged: [], tags: ["MemberAlarm"] });
  };
  const client = connect("http://spike.invalid", "session", fetcher);
  const error = await client.apply(original, { key: "one", retries: 0 }).catch((e) => e);
  original.target.ids[0] = "2";
  error.request.target.ids[0] = "3";
  offline = false;
  await client.retryPending();
  assert.deepEqual(sent, request);
});

test("JSON으로 보낼 수 없는 입력은 전송 전 오류로 처리", async () => {
  let calls = 0;
  const client = connect("http://spike.invalid", "session", async () => {
    calls++;
    throw new TypeError("unexpected network");
  });
  const cyclic: { self?: unknown } = {};
  cyclic.self = cyclic;
  for (const [key, invalid] of [["bigint", { id: 1n }], ["cyclic", cyclic]] as const) {
    await assert.rejects(client.apply(invalid, { key, retries: 0 }), {
      code: "WIRE.BAD_VALUE",
      message: "Invalid write request JSON",
    });
  }
  assert.equal(calls, 0);
  assert.deepEqual(client.pending(), []);
});

test("잘못된 성공 응답은 커밋 확인으로 받아들이지 않음", async () => {
  for (const response of [{}, { ok: true }, { ok: false }, { ok: true, tags: [1] }]) {
    const client = connect("http://spike.invalid", "session", async () => reply(response));
    await assert.rejects(client.apply(request, { key: "one", retries: 0 }), WriteUnsettled);
    assert.deepEqual(client.pending(), ["one"]);
  }
});

test("최초 전송의 실행 전 거부는 미확정 쓰기를 남기지 않음", async () => {
  for (const code of ["WIRE.TOKEN_EXPIRED", "WIRE.UNAUTHENTICATED", "WIRE.BAD_REQUEST", "WIRE.PAYLOAD_TOO_LARGE", "WIRE.NOT_FOUND"]) {
    const client = connect("http://spike.invalid", "session", async (url) => reply(String(url).endsWith("/read")
      ? { ok: true, rows: [1], deps: ["MemberAlarm"], maxAgeMs: 1000 }
      : { ok: false, code }));
    assert.deepEqual(await client.apply(request, { key: code, retries: 0 }), { ok: false, code });
    assert.deepEqual(client.pending(), []);
    assert.equal((await client.read(query)).stored, true);
  }
});

test("앞선 응답이 유실됐다면 실행 전 거부만으로 pending을 제거하지 않음", async () => {
  for (const code of ["WIRE.TOKEN_EXPIRED", "WIRE.UNAUTHENTICATED", "WIRE.BAD_REQUEST", "WIRE.PAYLOAD_TOO_LARGE", "WIRE.NOT_FOUND"]) {
    let calls = 0;
    const client = connect("http://spike.invalid", "session", async () => {
      if (++calls === 1) throw new TypeError("response lost");
      return reply({ ok: false, code });
    });
    await assert.rejects(client.apply(request, { key: code, retries: 1 }), WriteUnsettled);
    assert.deepEqual(client.pending(), [code]);
  }
});

test("discardPending cannot release an active write or its cache fence", async () => {
  let release!: () => void;
  let entered!: () => void;
  const gate = new Promise<void>(resolve => { release = resolve; });
  const started = new Promise<void>(resolve => { entered = resolve; });
  let writes = 0;
  const client = connect("http://spike.invalid", "session", async (url) => {
    if (String(url).endsWith("/read")) return reply({ ok: true, rows: [1], deps: ["MemberAlarm"], maxAgeMs: 1000 });
    writes++;
    entered();
    await gate;
    throw new TypeError("lost response");
  });
  const first = client.apply(request, { key: "active:write", retries: 0 });
  const firstFailure = assert.rejects(first, WriteUnsettled);
  await started;
  try {
    assert.equal(client.discardPending("active:write"), false);
    assert.deepEqual(client.pending(), ["active:write"]);
    assert.equal((await client.read(query)).stored, false);
    const second = client.apply(request, { key: "active:write", retries: 0 });
    const secondFailure = assert.rejects(second, WriteUnsettled);
    await new Promise<void>(resolve => setImmediate(resolve));
    assert.equal(writes, 1);
    release();
    await Promise.all([firstFailure, secondFailure]);
  } finally {
    release();
    await firstFailure;
  }
  assert.equal(client.discardPending("active:write"), true);
  assert.equal(client.discardPending("active:write"), false);
  assert.deepEqual(client.pending(), []);
  assert.equal((await client.read(query)).stored, true);
});

test("retryPending skips records discarded or recovered while an earlier retry waits", async () => {
  let release!: () => void;
  let entered!: () => void;
  const gate = new Promise<void>(resolve => { release = resolve; });
  const started = new Promise<void>(resolve => { entered = resolve; });
  let offline = true;
  const calls: string[] = [];
  const client = connect("http://spike.invalid", "session", async (_url, options) => {
    const { key } = JSON.parse(String(options?.body));
    calls.push(key);
    if (offline) throw new TypeError("lost response");
    if (key === "first") {
      entered();
      await gate;
    }
    return reply({ ok: true, changed: [1], unchanged: [], tags: ["MemberAlarm"], replayed: true });
  });
  for (const key of ["first", "discarded", "recovered"]) {
    await assert.rejects(client.apply(request, { key, retries: 0 }), WriteUnsettled);
  }
  offline = false;
  const batch = client.retryPending();
  await started;
  try {
    assert.equal(client.discardPending("discarded"), true);
    assert.equal((await client.apply(request, { key: "recovered", retries: 0 })).replayed, true);
  } finally {
    release();
    await batch;
  }
  assert.deepEqual((await batch).map(result => result.key), ["first"]);
  assert.deepEqual(calls, ["first", "discarded", "recovered", "first", "recovered"]);
  assert.deepEqual(client.pending(), []);
});

test("malformed write error code keeps the implicit pending key after a lost response", async () => {
  for (const code of ["", " ", "BAD_VALUE", "CLIENT.PROTOCOL_ERROR", "WIRE.", "WIRE.1BAD", "WIRE.bad",
    "WIRE.BAD_VALUE\n", "WIRE.BAD VALUE", "WIRE.BAD.VALUE", null, 123]) {
    const bodies: { request: unknown; key: string }[] = [];
    const client = connect("http://spike.invalid", "session", async (_url, options) => {
      bodies.push(JSON.parse(String(options?.body)));
      if (bodies.length === 1) throw new TypeError("response lost after commit");
      if (bodies.length === 2) return reply({ ok: false, code });
      return reply({ ok: true, changed: [1], unchanged: [], tags: ["MemberAlarm"], replayed: true });
    });
    await assert.rejects(client.apply(request, { retries: 0 }), WriteUnsettled);
    const key = bodies[0].key;
    await assert.rejects(client.apply(request, { retries: 0 }), WriteUnsettled, JSON.stringify(code));
    assert.deepEqual(client.pending(), [key]);
    const result = await client.apply(request, { retries: 0 });
    assert.equal(result.recovered, true);
    assert.equal(result.replayed, true);
    assert.deepEqual(client.pending(), []);
    assert.deepEqual(bodies, Array.from({ length: 3 }, () => ({ request, key })));
  }
});

test("valid known and future wire error codes still settle an implicit pending key", async () => {
  for (const code of ["WIRE.INVALID_STATE", "WIRE.FUTURE_REFUSAL_2"]) {
    const bodies: { request: unknown; key: string }[] = [];
    const client = connect("http://spike.invalid", "session", async (_url, options) => {
      bodies.push(JSON.parse(String(options?.body)));
      if (bodies.length === 1) throw new TypeError("response lost after commit");
      return reply({ ok: false, code });
    });
    await assert.rejects(client.apply(request, { retries: 0 }), WriteUnsettled);
    assert.equal((await client.apply(request, { retries: 0 })).code, code);
    assert.deepEqual(client.pending(), []);
    assert.deepEqual(bodies, Array.from({ length: 2 }, () => ({ request, key: bodies[0].key })));
  }
});
