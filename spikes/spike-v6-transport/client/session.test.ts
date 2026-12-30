import { test } from "node:test";
import assert from "node:assert/strict";
import { connect, WriteUnsettled } from "./transport.ts";
import { ScopeChanged } from "../../spike-v5-sdk/sdk/cache.ts";

const request = { apply: "MemberAlarm.read", target: { ids: ["1"] } };
const query = { read: "MemberAlarm", select: ["id"] };
const reply = (body: unknown) => new Response(JSON.stringify(body));
const tick = () => new Promise<void>((resolve) => setImmediate(resolve));

function backend(effect: (path: string, token: string, body: any) => Promise<Response>): typeof fetch {
  return async (url, opts) => {
    const path = new URL(String(url)).pathname;
    const token = new Headers(opts?.headers).get("authorization")?.slice(7) ?? "";
    if (path === "/session") {
      if (token === "invalid") return reply({ ok: false, code: "WIRE.UNAUTHENTICATED" });
      return reply({ ok: true, principal: { actorId: token === "other" ? "2" : token ? "1" : null }, remainingMs: token ? 60_000 : null });
    }
    return effect(path, token, JSON.parse(String(opts?.body)));
  };
}

test("같은 사용자 토큰 갱신은 원래 키·본문의 미확정 쓰기를 자동 복구", async () => {
  let seen: any;
  const client = connect("http://spike.invalid", "old", backend(async (path, token, body) => {
    if (path === "/read") return reply({ ok: true, rows: [1], deps: ["MemberAlarm"], maxAgeMs: 1000 });
    if (token === "old") throw new TypeError("lost after commit");
    seen = body;
    return reply({ ok: true, changed: [1], unchanged: [], tags: ["MemberAlarm"], replayed: true });
  }));
  await client.read(query);
  await assert.rejects(client.apply(request, { key: "one", retries: 0 }), WriteUnsettled);
  const recovered = await client.replaceSession("new");
  assert.equal(recovered[0].replayed, true);
  assert.deepEqual(seen, { request, key: "one" });
  assert.deepEqual(client.pending(), []);
  assert.equal((await client.read(query)).stored, true);
});

test("공식 TypeScript client의 session은 서버가 검증한 actorId만 반환", async () => {
  const calls: string[] = [];
  const client = connect("http://spike.invalid", "session", async (url) => {
    calls.push(new URL(String(url)).pathname);
    return reply({ ok: true, principal: { actorId: "9223372036854775807" }, remainingMs: 60_000 });
  });

  assert.deepEqual(await client.session(), { actorId: "9223372036854775807" });
  assert.deepEqual(await client.session(), { actorId: "9223372036854775807" });
  assert.deepEqual(calls, ["/session"]);
});

test("다른 사용자·잘못된 토큰은 원래 연결과 복구 정보를 유지", async () => {
  const seen: string[] = [];
  const client = connect("http://spike.invalid", "old", backend(async (_path, token) => {
    seen.push(token);
    throw new TypeError("lost");
  }));
  await assert.rejects(client.apply(request, { key: "one", retries: 0 }), WriteUnsettled);
  await assert.rejects(client.replaceSession("other"), (e: any) => e.name === "ScopeConflict");
  await assert.rejects(client.replaceSession("invalid"), (e: any) => e.code === "WIRE.UNAUTHENTICATED");
  await client.retryPending();
  assert.deepEqual(client.pending(), ["one"]);
  assert.ok(seen.every((token) => token === "old"));
});

// spec/client-errors.md: SDK가 스스로 올리는 오류는 모두 `code`를 가진다. Python의 WriteUnsettled·ScopeConflict는 가지는데 TypeScript만 빠져 있었다.
test("WriteUnsettled와 ScopeConflict는 client-errors 레지스트리의 code를 가진다", async () => {
  const client = connect("http://spike.invalid", "old", backend(async () => {
    throw new TypeError("lost");
  }));
  await assert.rejects(client.apply(request, { key: "one", retries: 0 }), (e: any) => e instanceof WriteUnsettled && e.code === "CLIENT.WRITE_UNSETTLED");
  await assert.rejects(client.replaceSession("other"), (e: any) => e.name === "ScopeConflict" && e.code === "CLIENT.SCOPE_CONFLICT");
});

test("교체 뒤 도착한 이전 세대 읽기는 캐시와 호출자에게 반환하지 않음", async () => {
  let release!: () => void;
  const gate = new Promise<void>((resolve) => (release = resolve));
  const client = connect("http://spike.invalid", "old", backend(async (_path, token) => {
    if (token === "old") await gate;
    return reply({ ok: true, rows: [token], deps: ["MemberAlarm"], maxAgeMs: 1000 });
  }));
  const old = client.read(query);
  const rejected = assert.rejects(old, ScopeChanged);
  await tick();
  await client.replaceSession("new");
  release();
  await rejected;
  assert.equal(client.cache.size(), 0);
  assert.deepEqual((await client.read(query)).rows, ["new"]);
});

test("이전 세대 쓰기가 늦게 끝나도 새 토큰 복구 결과를 지우지 않음", async () => {
  let release!: () => void;
  const gate = new Promise<void>((resolve) => (release = resolve));
  let newCalls = 0;
  const client = connect("http://spike.invalid", "old", backend(async (_path, token) => {
    if (token === "old") {
      await gate;
      return reply({ ok: false, code: "WIRE.TOKEN_EXPIRED" });
    }
    newCalls++;
    return reply({ ok: true, changed: [1], unchanged: [], tags: ["MemberAlarm"], replayed: true });
  }));
  const old = client.apply(request, { key: "one", retries: 0 });
  await tick();
  const recovered = await client.replaceSession("new");
  assert.equal(recovered[0].replayed, true);
  release();
  assert.equal((await old).replayed, true);
  assert.equal(newCalls, 1);
  assert.deepEqual(client.pending(), []);
});

test("동시 교체는 검증·교체 순서를 유지하고 같은 토큰도 읽기 세대를 바꿈", async () => {
  const seen: string[] = [];
  const client = connect("http://spike.invalid", "old", backend(async (_path, token) => {
    seen.push(token);
    return reply({ ok: true, rows: [token], deps: ["MemberAlarm"], maxAgeMs: 1000 });
  }));
  await client.read(query);
  await Promise.all([client.replaceSession("new"), client.replaceSession("latest")]);
  assert.equal((await client.read(query)).cached, false);
  assert.equal(seen.at(-1), "latest");
  await client.replaceSession("latest");
  assert.equal((await client.read(query)).cached, false);
});

test("익명 pending은 로그인 사용자에게 자동 이관하지 않음", async () => {
  const client = connect("http://spike.invalid", null, backend(async () => { throw new TypeError("lost"); }));
  await assert.rejects(client.apply(request, { key: "one", retries: 0 }), WriteUnsettled);
  await assert.rejects(client.replaceSession("new"), (e: any) => e.name === "ScopeConflict");
  assert.deepEqual(client.pending(), ["one"]);
});

test("첫 세션 확인 실패는 apply를 보내거나 pending을 만들지 않음", async () => {
  let applyCalls = 0;
  const client = connect("http://spike.invalid", "old", async (url) => {
    if (String(url).endsWith("/session")) throw new TypeError("session offline");
    applyCalls++;
    return reply({ ok: true, tags: [] });
  });
  await assert.rejects(client.apply(request, { key: "one", retries: 0 }), TypeError);
  assert.equal(applyCalls, 0);
  assert.deepEqual(client.pending(), []);
});

test("세션 actor는 정밀도 손실 없는 i64 문자열로 검증", async () => {
  for (const actorId of [1, "01", "-0", "9223372036854775808", "-9223372036854775809", null]) {
    const client = connect("http://spike.invalid", "old", async () => reply({ ok: true, principal: { actorId }, remainingMs: 1000 }));
    await assert.rejects(client.apply(request, { retries: 0 }), (e: any) => e.code === "CLIENT.PROTOCOL_ERROR");
    assert.deepEqual(client.pending(), []);
  }
  for (const actorId of ["9223372036854775807", "-9223372036854775808"]) {
    const client = connect("http://spike.invalid", "old", async (url) => reply(String(url).endsWith("/session")
      ? { ok: true, principal: { actorId }, remainingMs: 1000 }
      : { ok: true, changed: [1], unchanged: [], tags: [] }));
    assert.equal((await client.apply(request, { retries: 0 })).ok, true);
    await client.replaceSession("new");
  }
});

test("a session refresh cannot make an older active write discardable", async () => {
  let release!: () => void;
  let entered!: () => void;
  const gate = new Promise<void>(resolve => { release = resolve; });
  const started = new Promise<void>(resolve => { entered = resolve; });
  let newCalls = 0;
  const client = connect("http://spike.invalid", "old", backend(async (path, token) => {
    if (path === "/read") return reply({ ok: true, rows: [1], deps: ["MemberAlarm"], maxAgeMs: 1000 });
    if (token === "old") {
      entered();
      await gate;
    } else {
      newCalls++;
    }
    throw new TypeError("lost response");
  }));
  const old = client.apply(request, { key: "one", retries: 0 });
  const rejected = assert.rejects(old, WriteUnsettled);
  await started;
  try {
    assert.deepEqual(await client.replaceSession("new"), []);
    assert.equal(newCalls, 1);
    assert.equal(client.discardPending("one"), false);
    assert.deepEqual(client.pending(), ["one"]);
    assert.equal((await client.read(query)).stored, false);
  } finally {
    release();
    await rejected;
  }
  assert.equal(client.discardPending("one"), true);
  assert.equal((await client.read(query)).stored, true);
});

test("pure operation rejects missing output but accepts explicit null", async () => {
  const fp = "a".repeat(64);
  const bodies = [{ ok: true, contractFingerprint: fp }, { ok: true, contractFingerprint: fp, output: null }];
  const client = connect("http://spike.invalid", "old", backend(async () => reply(bodies.shift())), { contractFingerprint: fp });
  await assert.rejects(client.callOperation("inspect", {}), (e: any) => e.code === "CLIENT.PROTOCOL_ERROR");
  assert.equal(await client.callOperation("inspect", {}), null);
});

test("nonfinite request is not dispatched and overflowing response is rejected", async () => {
  const fp = "a".repeat(64);
  let calls = 0;
  let response: Response | undefined;
  const client = connect("http://spike.invalid", "old", backend(async () => {
    calls++;
    response = new Response('{"ok":true,"contractFingerprint":"' + fp + '","output":1e999}');
    return response;
  }), { contractFingerprint: fp });
  await assert.rejects(client.callOperation("inspect", { value: Infinity }), (e: any) => e.code === "WIRE.BAD_VALUE");
  assert.equal(calls, 0);
  await assert.rejects(client.callOperation("inspect", {}), (e: any) => e.code === "CLIENT.PROTOCOL_ERROR");
  assert.equal(calls, 1);
  assert.equal(response?.body?.locked, false);
});

test("old pure operation result is not delivered after session replacement", async () => {
  const fp = "a".repeat(64);
  let release!: () => void;
  let entered!: () => void;
  const gate = new Promise<void>(resolve => { release = resolve; });
  const started = new Promise<void>(resolve => { entered = resolve; });
  const client = connect("http://spike.invalid", "old", backend(async (_path, token) => {
    if (token === "old") { entered(); await gate; }
    return reply({ ok: true, contractFingerprint: fp, output: token });
  }), { contractFingerprint: fp });
  const old = client.callOperation("inspect", {});
  const rejected = assert.rejects(old, ScopeChanged);
  await started;
  try { await client.replaceSession("new"); }
  finally { release(); }
  await rejected;
  assert.equal(await client.callOperation("inspect", {}), "new");
});

test("fresh session observations and renewal preserve identity, clear cached reads on refusal", async () => {
  let refused=false, actor="1", checks=0, reads=0;
  const client=connect("http://spike.invalid","old",async (url,init)=>{
    const path=new URL(String(url)).pathname;
    if(path==="/session"){
      checks++;
      const credential=new Headers(init?.headers).get("authorization");
      if(credential==="Bearer new")return reply({ok:true,principal:{actorId:"1"},remainingMs:60000});
      return reply(refused?{ok:false,code:"WIRE.TOKEN_EXPIRED"}:{ok:true,principal:{actorId:actor},remainingMs:60000});
    }
    reads++;
    return reply({ok:true,rows:[reads],deps:[],maxAgeMs:60000});
  });
  assert.deepEqual(await client.checkSession(),{actorId:"1",remainingMs:60000});
  assert.equal(checks,1);
  await client.read(query);
  assert.equal((await client.read(query)).cached,true);
  refused=true;
  await assert.rejects(client.checkSession(),{code:"WIRE.TOKEN_EXPIRED"});
  assert.equal(client.cache.size(),0);
  assert.equal((await client.read(query)).stored,false);
  assert.deepEqual(await client.session(),{actorId:"1"});
  refused=false; actor="2";
  await assert.rejects(client.checkSession(),{code:"WIRE.UNAUTHENTICATED"});
  const before=reads;
  await assert.rejects(client.read(query),{code:"WIRE.UNAUTHENTICATED"});
  await assert.rejects(client.apply(request,{key:"not-dispatched",retries:0}),{code:"WIRE.UNAUTHENTICATED"});
  assert.deepEqual(client.pending(),[]);
  assert.equal(reads,before);
  assert.deepEqual(await client.session(),{actorId:"1"});
  await client.replaceSession("new");
  assert.equal((await client.read(query)).stored,true);
});

test("session metadata validates integer lifetime and authenticates both identity shapes",async()=>{
  for(const remainingMs of [0,1.5,true,Number.MAX_SAFE_INTEGER+1,null]){
    const c=connect("http://spike.invalid","old",async()=>reply({ok:true,principal:{actorId:"1"},remainingMs}));
    await assert.rejects(c.checkSession(),{code:"CLIENT.PROTOCOL_ERROR"});
  }
  const c=connect("http://spike.invalid",null,async()=>reply({ok:true,principal:{actorId:null},remainingMs:null}));
  assert.deepEqual(await c.checkSession(),{actorId:null,remainingMs:null});
});

test("late fresh session check cannot overwrite a renewed generation",async()=>{
  let release!:()=>void,entered!:()=>void;
  let checks=0;
  const gate=new Promise<void>(resolve=>{release=resolve});
  const started=new Promise<void>(resolve=>{entered=resolve});
  const c=connect("http://spike.invalid","old",async(url,init)=>{
    const credential=new Headers(init?.headers).get("authorization");
    if(credential==="Bearer old"&&++checks===2){entered();await gate;}
    return reply({ok:true,principal:{actorId:"1"},remainingMs:60000});
  });
  await c.session();
  const fresh=c.checkSession();
  const rejected=assert.rejects(fresh,{code:"CLIENT.SCOPE_CHANGED"});
  await started;
  await c.replaceSession("new");
  release();
  await rejected;
  assert.deepEqual(await c.checkSession(),{actorId:"1",remainingMs:60000});
});

test("observed principal change fences earlier reads and preserves unsettled write keys",async()=>{
  let actor="1",release!:()=>void,entered=0,ready!:()=>void;
  const gate=new Promise<void>(resolve=>{release=resolve});
  const started=new Promise<void>(resolve=>{ready=resolve});
  const client=connect("http://spike.invalid","old",async(url,init)=>{
    const path=new URL(String(url)).pathname;
    const credential=new Headers(init?.headers).get("authorization");
    if(path==="/session")return reply({ok:true,principal:{actorId:credential==="Bearer new"?"1":actor},remainingMs:60000});
    if(credential==="Bearer old"){if(++entered===2)ready();await gate;}
    if(path==="/read")return reply({ok:true,rows:[actor],deps:[],maxAgeMs:60000});
    return reply({ok:true,changed:[1],unchanged:[],tags:[],replayed:true});
  });
  await client.session();
  const read=client.read(query),write=client.apply(request,{key:"old-write",retries:2});
  const readRejected=assert.rejects(read,{code:"CLIENT.SCOPE_CHANGED"});
  const writeRejected=assert.rejects(write,WriteUnsettled);
  await started;
  actor="2";
  await assert.rejects(client.checkSession(),{code:"WIRE.UNAUTHENTICATED"});
  release();
  await Promise.all([readRejected,writeRejected]);
  assert.deepEqual(client.pending(),["old-write"]);
  assert.equal(entered,2);
  assert.equal((await client.replaceSession("new"))[0].replayed,true);
  assert.deepEqual(client.pending(),[]);
});
