import { test } from "node:test";
import assert from "node:assert/strict";
import { connect } from "../../sdk/index.ts";
import { connectTyped } from "../../sdk/transport/typed.ts";

const fingerprint = "b".repeat(64);

function clientFor(rows: unknown[], seen: unknown[] = [], decimals = {}) {
  const binding = {
    fingerprint,
    idWire: "legacy",
    decimalAggregateDescriptors: decimals,
    readDescriptors: {
      User: { root: true, maxRows: 10, fields: { id: { type: "Id", nullable: false } }, traverse: {} },
    },
  } as any;
  return connect("https://api.example.test", null, binding, async (input, init) => {
    const url = String(input);
    let body: unknown;
    if (url.endsWith("/session")) body = { ok: true, principal: { actorId: null }, remainingMs: null };
    else {
      seen.push(JSON.parse(String((init as RequestInit).body)));
      body = { ok: true, contractFingerprint: fingerprint, deps: [], rows, maxAgeMs: 0 };
    }
    return new Response(JSON.stringify(body), { status: 200, headers: { "content-type": "application/json" } });
  });
}

test("aggregate sends the standalone query and returns the one scalar row", async () => {
  const seen: any[] = [];
  const client = clientFor([42], seen);
  const total = await client.aggregate({ aggregate: "User.totalCount", filter: [{ field: "is_deleted", op: "eq", value: false }] });
  assert.equal(total, 42);
  assert.deepEqual(seen[0].query, { aggregate: "User.totalCount", input: {}, filter: [{ field: "is_deleted", op: "eq", value: false }] });
});

test("aggregate sends no filter key unless the caller gives one: a no-caller-filter aggregate refuses even an empty list", async () => {
  const seen: any[] = [];
  const client = clientFor([3], seen);
  await client.aggregate({ aggregate: "User.signupCount", input: { from: "2026-01-01T00:00:00Z", to: "2026-02-01T00:00:00Z" } });
  assert.deepEqual(seen[0].query, { aggregate: "User.signupCount", input: { from: "2026-01-01T00:00:00Z", to: "2026-02-01T00:00:00Z" } });
  assert.equal(Object.hasOwn(seen[0].query, "filter"), false);
});

test("aggregate keeps a null result (an empty sum) and refuses anything but one number or null", async () => {
  assert.equal(await clientFor([null]).aggregate({ aggregate: "Video.categoryViews", input: { category: "vlog" } }), null);
  for (const rows of [[], [1, 2], ["7"], [{ value: 1 }], [9007199254740992], [1.5]]) {
    await assert.rejects(clientFor(rows).aggregate({ aggregate: "User.totalCount" }), { code: "CLIENT.PROTOCOL_ERROR" });
  }
});

test("aggregate names must be Resource.name before anything is sent", async () => {
  const seen: unknown[] = [];
  const client = clientFor([1], seen);
  for (const name of ["totalCount", "User.", "user.totalCount", "User.total-count", ""]) {
    await assert.rejects(client.aggregate({ aggregate: name }), { code: "WIRE.BAD_VALUE" });
  }
  assert.equal(seen.length, 0);
});

test("Decimal aggregate retains exact precision without widening the integer API", async () => {
  const decimal = { "User.totalAmount": { type: "Decimal<20,2>", nullable: false } };
  const query = { aggregate: "User.totalAmount" };
  const seen: unknown[] = [];
  const client = clientFor(["9007199254740993.10"], seen, decimal);
  await assert.rejects(client.aggregate(query), { code: "WIRE.BAD_VALUE" });
  assert.equal(seen.length, 0);
  assert.equal(await client.aggregateDecimal(query), "9007199254740993.10");
  for (const rows of [[null], [1], ["1.001"], ["1000000000000000000.00"], ["1e2"], ["NaN"], []]) {
    await assert.rejects(clientFor(rows, [], decimal).aggregateDecimal(query), { code: "CLIENT.PROTOCOL_ERROR" });
  }
  await assert.rejects(clientFor(["1.00"]).aggregateDecimal(query), { code: "WIRE.NOT_EXPOSED" });
});


for (const [label, invalid] of [["empty", []], ["null", [null]], ["number", [1]], ["precision", ["10000.00"]], ["scale", ["1.234"]], ["multiple", ["1.00", "2.00"]]] as const) {
 test(`declared Decimal aggregate ${label} in compatibility binding is rejected before cache`, async () => {
  const query = { aggregate: "User.totalAmount" };
  const binding = { fingerprint, decimalAggregateDescriptors: { "User.totalAmount": { type: "Decimal<6,2>", nullable: false } } };
    let calls = 0;
    const client = connectTyped("https://api.example.test", null, binding, async (input, init) => {
      if (String(input).endsWith("/session")) return new Response(JSON.stringify({ok:true,principal:{actorId:null},remainingMs:null}));
      assert.deepEqual(JSON.parse(String(init?.body)), {query:{...query,input:{}}});
      const rows = ++calls === 1 ? invalid : ["1.25"];
      return new Response(JSON.stringify({ok:true,contractFingerprint:fingerprint,deps:["User"],rows,maxAgeMs:60_000}));
    });
    await assert.rejects(client.aggregateDecimal(query), {code:"CLIENT.PROTOCOL_ERROR"});
    const cacheAfterRefusal = client.cache.size();
    const recover = async () => { try { return await client.aggregateDecimal(query); } catch (error) { return (error as {code?:string}).code; } };
    const second = await recover();
    const third = await recover();
    assert.deepEqual({cacheAfterRefusal,second,third,calls,cacheSize:client.cache.size()},
      {cacheAfterRefusal:0,second:"1.25",third:"1.25",calls:2,cacheSize:1},"refused response never poisons cache; recovery is fresh and only valid result is cached");
 });
}

test("compatibility without read descriptors keeps undeclared raw read behavior", async () => {
  const binding={fingerprint,decimalAggregateDescriptors:{"User.totalAmount":{type:"Decimal<6,2>",nullable:false}}};
  let calls=0;
  const client=connectTyped("https://api.example.test",null,binding,async(input)=>{
    if(String(input).endsWith("/session"))return new Response(JSON.stringify({ok:true,principal:{actorId:null},remainingMs:null}));
    calls++;
    return new Response(JSON.stringify({ok:true,contractFingerprint:fingerprint,deps:["User"],rows:["legacy dynamic result"],maxAgeMs:0}));
  });
  assert.deepEqual((await client.read({aggregate:"User.legacy"} as any)).rows,["legacy dynamic result"]);
  assert.equal(calls,1);
  assert.equal(client.cache.size(),0);
});

test("normal generated binding still requires read descriptors and refuses malformed Decimal before caching", async () => {
  const query={aggregate:"User.totalAmount"};
  const binding={fingerprint,idWire:"legacy",decimalAggregateDescriptors:{"User.totalAmount":{type:"Decimal<6,2>",nullable:false}}};
  assert.throws(()=>connect("https://api.example.test",null,binding as any),{code:"CLIENT.PROTOCOL_ERROR"});
  let calls=0;
  const client=connect("https://api.example.test",null,{...binding,readDescriptors:{}} as any,async(input)=>{
    if(String(input).endsWith("/session"))return new Response(JSON.stringify({ok:true,principal:{actorId:null},remainingMs:null}));
    return new Response(JSON.stringify({ok:true,contractFingerprint:fingerprint,deps:["User"],rows:[++calls===1?"10000.00":"1.25"],maxAgeMs:60_000}));
  });
  await assert.rejects(client.aggregateDecimal(query),{code:"CLIENT.PROTOCOL_ERROR"});
  assert.equal(client.cache.size(),0);
  assert.equal(await client.aggregateDecimal(query),"1.25");
  assert.equal(await client.aggregateDecimal(query),"1.25");
  assert.equal(calls,2);
});


test("legacy typed integer helper rejects malformed results before cache with response diagnostics", async () => {
  for (const invalid of [[], [true], [1,2], ["private-output-value"], [2**53], [1.5]]) {
    let reads = 0;
    const client = connectTyped("https://api.example.test", null, {fingerprint}, async input => {
      if (String(input).endsWith("/session")) return new Response(JSON.stringify({ok:true,principal:{actorId:null},remainingMs:null}));
      return new Response(JSON.stringify({ok:true,contractFingerprint:fingerprint,deps:["User"],
        rows:++reads===1?invalid:[null],maxAgeMs:60_000,requestId:"trace-aggregate-123",retry:"later"}));
    });
    const query = {aggregate:"User.totalCount"};
    await assert.rejects(client.aggregate(query), (error:any) => error.code==="CLIENT.PROTOCOL_ERROR" &&
      error.requestId==="trace-aggregate-123" && error.retry==="later" && !error.message.includes("private-output-value"));
    assert.equal(client.cache.size(),0);
    assert.equal(await client.aggregate(query),null);
    assert.equal(await client.aggregate(query),null);
    assert.equal(reads,2);
  }
});

test("legacy raw cache cannot poison a later typed aggregate call; valid raw cache remains reusable", async () => {
  for (const first of [["legacy dynamic result"], [7]]) {
    let reads = 0;
    const client = connectTyped("https://api.example.test", null, {fingerprint}, async input => {
      if (String(input).endsWith("/session")) return new Response(JSON.stringify({ok:true,principal:{actorId:null},remainingMs:null}));
      return new Response(JSON.stringify({ok:true,contractFingerprint:fingerprint,deps:["User"],
        rows:++reads===1?first:[7],maxAgeMs:60_000}));
    });
    const query = {aggregate:"User.totalCount",input:{}};
    assert.deepEqual((await client.read(query as any)).rows,first);
    assert.equal(client.cache.size(),1);
    assert.equal(await client.aggregate(query),7);
    assert.equal(await client.aggregate(query),7);
    assert.equal(reads,typeof first[0]==="number"?1:2);
  }
});

test("formal generated row, integer and Decimal validation retains diagnostics without returning malformed rows", async () => {
  const binding = {fingerprint,idWire:"legacy",readDescriptors:{
    User:{root:true,maxRows:10,fields:{id:{type:"Id",nullable:false}},traverse:{}}
  },decimalAggregateDescriptors:{"User.totalAmount":{type:"Decimal<6,2>",nullable:false}}} as any;
  for (const kind of ["row","integer","decimal"]) {
    for (const [bodyId,headerId,expected,retry] of [
      ["trace-body-123","trace-header-123","trace-body-123","later"],
      ["bad","trace-header-123","trace-header-123","check-first"],
      ["bad",null,undefined,"invalid"],
    ] as const) {
      let reads=0;
      const good=kind==="row"?[{id:7}]:kind==="integer"?[7]:["1.25"];
      const invalid=kind==="row"?[{id:"private-output-value"}]:kind==="integer"?["private-output-value"]:["10000.00"];
      const client=connect("https://api.example.test",null,binding,async input=>{
        if(String(input).endsWith("/session"))return new Response(JSON.stringify({ok:true,principal:{actorId:null},remainingMs:null}));
        return new Response(JSON.stringify({ok:true,contractFingerprint:fingerprint,deps:["User"],
          rows:++reads===1?invalid:good,maxAgeMs:60_000,requestId:bodyId,retry}),
          {headers:headerId?{"x-request-id":headerId}:{}});
      });
      const run=()=>kind==="row"?client.read({read:"User",select:["id"]} as any):
        kind==="integer"?client.aggregate({aggregate:"User.totalCount"}):client.aggregateDecimal({aggregate:"User.totalAmount"});
      await assert.rejects(run(),(e:any)=>e.code==="CLIENT.PROTOCOL_ERROR"&&e.requestId===expected&&
        e.retry===(retry==="invalid"?undefined:retry)&&!e.message.includes("private-output-value"));
      assert.equal(client.cache.size(),0);
      const result=await run();
      assert.deepEqual(kind==="row"?(result as any).rows:result,kind==="row"?good:good[0]);
      await run();
      assert.equal(reads,2);
    }
  }
});
