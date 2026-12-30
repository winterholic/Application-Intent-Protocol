// D3: 묶음 결과의 `applied`는 compose 단계마다 한 행을 더한다. 행 번호와 연산 번호가 어긋나므로 id 종류(Uuid·정수) 검사는
// 서버가 주는 `ops` 구간으로 행을 연산에 맞춰야 한다. 어긋난 채 검사하면 커밋된 묶음을 형식 오류로 보고 영영 미확정으로 남긴다.
import { test } from "node:test";
import assert from "node:assert/strict";
import { connect as rawConnect, WriteUnsettled } from "./transport.ts";

const reply = (body: unknown) => new Response(JSON.stringify(body));
const UUID = "11111111-1111-4111-8111-111111111111";

function connect(response: unknown) {
  return rawConnect("http://spike.invalid", "session", async (url) => {
    if (String(url).endsWith("/session")) return reply({ ok: true, principal: { actorId: "1" }, remainingMs: 60_000 });
    return reply(response);
  }, { idWire: "decimal-string-v13", identityKinds: { Account: "uuid", Product: "bigint" } });
}

const request = {
  atomic: [
    { compose: "Account", targets: { ids: [UUID] }, steps: [{ transition: "touch" }, { transition: "touch" }] },
    { apply: "Product.take", target: { ids: ["1"] }, input: { qty: 1 } },
  ],
};

test("compose가 단계마다 applied 행을 더해도 uuid 자원의 id를 ops 구간으로 맞춰 검사", async () => {
  const committed = {
    ok: true, tags: ["Account", "Product"],
    applied: [{ changed: [UUID], unchanged: [] }, { changed: [UUID], unchanged: [] }, { changed: ["1"], unchanged: [] }],
    created: [],
    ops: [{ kind: "compose", applied: [0, 2], created: [0, 0] }, { kind: "apply", applied: [2, 3], created: [0, 0] }],
  };
  const result = await connect(committed).apply(request, { key: "one", retries: 0 });
  assert.equal(result.ok, true);
});

test("ops 구간이 applied를 덮지 못하면 형식 오류로 보고 미확정으로 남김", async () => {
  const broken = {
    ok: true, tags: ["Account"],
    applied: [{ changed: [UUID], unchanged: [] }, { changed: [UUID], unchanged: [] }, { changed: ["1"], unchanged: [] }],
    created: [],
    ops: [{ kind: "compose", applied: [0, 1], created: [0, 0] }],
  };
  await assert.rejects(connect(broken).apply(request, { key: "one", retries: 0 }), WriteUnsettled);
});

test("uuid 자원에 정수 id가 오면 여전히 형식 오류", async () => {
  const wrong = {
    ok: true, tags: ["Account", "Product"],
    applied: [{ changed: ["7"], unchanged: [] }, { changed: [UUID], unchanged: [] }, { changed: ["1"], unchanged: [] }],
    created: [],
    ops: [{ kind: "compose", applied: [0, 2], created: [0, 0] }, { kind: "apply", applied: [2, 3], created: [0, 0] }],
  };
  await assert.rejects(connect(wrong).apply(request, { key: "one", retries: 0 }), WriteUnsettled);
});

test("compose 없는 묶음은 ops 없이 apply 연산 순서대로 검사", async () => {
  const plain = {
    ok: true, tags: ["Account", "Product"],
    applied: [{ changed: [UUID], unchanged: [] }, { changed: ["1"], unchanged: [] }],
    created: [],
  };
  const two = { atomic: [{ apply: "Account.touch", target: { ids: [UUID] } }, { apply: "Product.take", target: { ids: ["1"] }, input: { qty: 1 } }] };
  assert.equal((await connect(plain).apply(two, { key: "one", retries: 0 })).ok, true);
});

test("malformed applied/created spans never expand work beyond the response or bypass identity validation", async () => {
  const base = {
    ok: true, tags: ["Account", "Product"],
    applied: [{ changed: [UUID], unchanged: [] }, { changed: [UUID], unchanged: [] }, { changed: ["1"], unchanged: [] }],
    created: [],
    ops: [{ kind: "compose", applied: [0, 2], created: [0, 0] }, { kind: "apply", applied: [2, 3], created: [0, 0] }],
  };
  for (const ops of [
    [{ kind: "compose", applied: [0, Number.MAX_SAFE_INTEGER], created: [0, 0] }, base.ops[1]],
    [{ kind: "compose", applied: [1, 2], created: [0, 0] }, base.ops[1]],
    [base.ops[0], { kind: "apply", applied: [1, 3], created: [0, 0] }],
    [base.ops[0], { kind: "apply", applied: [2, 3], created: [0, 1] }],
    [base.ops[0], { kind: "compose", applied: [2, 3], created: [0, 0] }],
    undefined,
  ]) {
    await assert.rejects(connect({ ...base, ops }).apply(request, { key: "bad-span", retries: 0 }), WriteUnsettled);
  }
});

test("standalone compose rejects fake array lengths before allocating result mappings", async () => {
  const compose = request.atomic[0];
  for (const applied of [{length: 0xffffffff}, {length: Number.MAX_SAFE_INTEGER}, {length: -1}, null, "not an array"]) {
    const malformed = {ok:true, tags:["Account"], applied, created:[]};
    await assert.rejects(connect(malformed).apply(compose, {key:"bad-array", retries:0}), WriteUnsettled);
  }
});

test("successful bundle and compose results must match the requested operation counts and created resources", async () => {
  const compose = { compose: "Account", targets: { ids: [UUID] }, steps: [
    { transition: "touch" }, { create: "Product", values: {} },
  ] };
  const request = { atomic: [{ create: "Account", values: {} }, compose] };
  const committed = {
    ok: true, tags: ["Account", "Product"],
    applied: [{ changed: [UUID], unchanged: [] }],
    created: [{ resource: "Account", id: UUID }, { resource: "Product", id: "7" }],
    ops: [{ kind: "create", applied: [0, 0], created: [0, 1] }, { kind: "compose", applied: [0, 1], created: [1, 2] }],
  };
  assert.equal((await connect(committed).apply(request, {key:"valid", retries:0})).ok, true);
  for (const response of [
    { ok: true, tags: [], changed: [], unchanged: [] },
    { ...committed, applied: [], ops: [{ ...committed.ops[0] }, { ...committed.ops[1], applied: [0, 0] }] },
    { ...committed, created: [{ resource: "Account", id: UUID }, { resource: "Account", id: UUID }] },
    { ...committed, created: [committed.created[0]], ops: [{ ...committed.ops[0] }, { ...committed.ops[1], created: [1, 1] }] },
    { ...committed, ops: [{ ...committed.ops[0], created: [0, 2] }, { ...committed.ops[1], created: [2, 2] }] },
  ]) {
    await assert.rejects(connect(response).apply(request, {key:"wrong-shape", retries:0}), WriteUnsettled);
  }
  const standalone = { ...committed, created: [committed.created[1]], ops: undefined };
  assert.equal((await connect(standalone).apply(compose, {key:"standalone", retries:0})).ok, true);
  await assert.rejects(connect({ ...standalone, created: [] }).apply(compose, {key:"missing-create", retries:0}), WriteUnsettled);
  const plain = { atomic: [{ create: "Product", values: {} }] };
  assert.equal((await connect({ ok:true, tags:["Product"], applied:[], created:[{resource:"Product",id:"7"}] }).apply(plain, {key:"plain",retries:0})).ok,true);
  await assert.rejects(connect({ ok:true,tags:["Product"],applied:[],created:[{resource:"Account",id:UUID}] }).apply(plain,{key:"wrong-create",retries:0}),WriteUnsettled);
});

test("a visible created target must bind the following apply receipt to that exact ID", async () => {
  const request = {atomic:[{create:"Product",values:{}},{apply:"Product.take",target:{created:0}}]};
  const result = {ok:true,tags:["Product"],applied:[{changed:["7"],unchanged:[]}],created:[{resource:"Product",id:"7"}]};
  assert.equal((await connect(result).apply(request,{key:"created",retries:0})).ok,true);
  for (const malformed of [
    {...result,applied:[{changed:["8"],unchanged:[]}]},
    {...result,applied:[{changed:[],unchanged:[]}]},
  ]) {
    const client = connect(malformed);
    await assert.rejects(client.apply(request,{key:"created",retries:0}),WriteUnsettled);
    assert.equal(client.pending().length,1);
  }
  const hidden = {...result,created:[{resource:"Product",id:null}]};
  assert.equal((await connect(hidden).apply(request,{key:"hidden",retries:0})).ok,true);
  for (const created of [1,-1,true,"0"]) {
    await assert.rejects(connect(result).apply({atomic:[request.atomic[0],{apply:"Product.take",target:{created}}]},{key:"bad-ref",retries:0}),WriteUnsettled);
  }
  await assert.rejects(connect(result).apply({atomic:[request.atomic[0],{apply:"Account.touch",target:{created:0}}]},{key:"wrong-resource",retries:0}),WriteUnsettled);
});

test("a standalone apply cannot settle with bundle-only receipt fields", async () => {
  const request = {apply:"Product.take",target:{ids:["7"]},input:{qty:1}};
  const good = {ok:true,tags:["Product"],changed:["7"],unchanged:[]};
  for (const extra of [{applied:[]},{created:[]},{ops:[]},{ops:null}]) {
    const client = connect({...good,...extra});
    await assert.rejects(client.apply(request,{key:"shape",retries:0}),WriteUnsettled);
    assert.equal(client.pending().length,1);
  }
  assert.equal((await connect(good).apply(request,{key:"valid",retries:0})).ok,true);
});

test("an empty atomic request cannot be attested by an empty success receipt", async () => {
  const client = connect({ok:true,tags:[],applied:[],created:[],ops:[]});
  await assert.rejects(client.apply({atomic:[]},{key:"empty",retries:0}),WriteUnsettled);
  assert.equal(client.pending().length,1);
});
