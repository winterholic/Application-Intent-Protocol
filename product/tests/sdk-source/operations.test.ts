import { test } from "node:test";
import assert from "node:assert/strict";
import { connectTypedExtensions } from "../../sdk/transport/typed.ts";
import type { OperationBinding } from "../../sdk/engine/generic.ts";

type JsonValue = null | boolean | number | string | JsonValue[] | { readonly [key: string]: JsonValue };
type WriteExtensions = { probeJson: { input: {payload:JsonValue}; output: {accepted:boolean} } };
type Operations = { length: { input: {text:string}; output: {length:number} }; echo: { input: {payload:JsonValue}; output: {payload:JsonValue} } };
const fingerprint = "a".repeat(64);
const binding: OperationBinding<{}, {}, {}, WriteExtensions, Operations> = {
  fingerprint,idWire:"safe-number-v13",readDescriptors:{},extensions:{},
  writeExtensions:{probeJson:{input:{payload:{type:"Json",nullable:false}},output:{accepted:{type:"Bool",nullable:false}},access:[]}},
  operations:{
    length:{input:{text:{type:"Text",nullable:false}},output:{length:{type:"Int",nullable:false}},lifetime:"sync",effect:"none",deadlineMs:2000,dependencies:{worker:[],authorization:["database","principal","deployment"]}},
    echo:{input:{payload:{type:"Json",nullable:false}},output:{payload:{type:"Json",nullable:false}},lifetime:"sync",effect:"none",deadlineMs:2000,dependencies:{worker:[],authorization:["database","principal","deployment"]}},
  },
};
const response = (body:unknown) => new Response(JSON.stringify(body));

test("operation validates typed input and output with the generated contract", async () => {
  const calls:string[]=[];
  let badOutput=false;
  const fetcher:typeof fetch=async(url,init)=>{
    const path=new URL(String(url)).pathname;
    if(path==="/session") return response({ok:true,principal:{actorId:"1"},remainingMs:60000});
    assert.equal(path,"/operation");
    assert.equal(new Headers(init?.headers).get("x-aip-contract"),fingerprint);
    assert.deepEqual(JSON.parse(String(init?.body)),{operation:"length",input:{text:"가😀A"}});
    calls.push(path);
    return response({ok:true,output:{length:badOutput?"three":3},contractFingerprint:fingerprint});
  };
  const client=connectTypedExtensions("http://operation.invalid","token",binding,fetcher);
  const output=await client.operation("length",{text:"가😀A"});
  assert.deepEqual(output,{length:3});
  assert.ok(Object.isFrozen(output));
  await assert.rejects(client.operation("length",{text:42} as never),(error:any)=>error.code==="WIRE.BAD_VALUE");
  await assert.rejects(client.operation("missing" as never,{} as never),(error:any)=>error.code==="WIRE.NOT_EXPOSED");
  assert.equal(calls.length,1,"invalid calls must not reach the server");
  badOutput=true;
  await assert.rejects(client.operation("length",{text:"가😀A"}),(error:any)=>error.code==="CLIENT.PROTOCOL_ERROR");
});

test("operation accepts JSON objects, arrays and scalar values as typed input", async () => {
  const values: JsonValue[] = [null, [], {a:[1, 2.5, null]}, "text", 7, true];
  for (const payload of values) {
    let sent = false;
    const client = connectTypedExtensions("http://operation.invalid", "token", binding, async (url, init) => {
      if (new URL(String(url)).pathname === "/session") return response({ok:true,principal:{actorId:"1"},remainingMs:60000});
      sent = true;
      assert.deepEqual(JSON.parse(String(init?.body)), {operation:"echo",input:{payload}});
      return response({ok:true,output:{payload},contractFingerprint:fingerprint});
    });
    assert.deepEqual(await client.operation("echo", {payload}), {payload});
    assert.equal(sent, true);
  }
});

test("operation rejects values that cannot be represented as JSON before sending", async () => {
  const client = connectTypedExtensions("http://operation.invalid", "token", binding, async (url) => {
    if (new URL(String(url)).pathname === "/session") return response({ok:true,principal:{actorId:"1"},remainingMs:60000});
    assert.fail("invalid JSON input must not reach the server");
  });
  const cyclic: {self?: unknown} = {};
  cyclic.self = cyclic;
  for (const payload of [Number.NaN, Number.POSITIVE_INFINITY, undefined, new Date(0), [undefined], cyclic]) {
    await assert.rejects(client.operation("echo", {payload} as never), (error:any) => error.code === "WIRE.BAD_VALUE");
  }
});

test("write extension accepts JSON input and rejects non-JSON values before sending", async () => {
  const sent: unknown[] = [];
  const client = connectTypedExtensions("http://operation.invalid", "token", binding, async (url, init) => {
    if (new URL(String(url)).pathname === "/session") return response({ok:true,principal:{actorId:"1"},remainingMs:60000});
    sent.push(JSON.parse(String(init?.body)));
    return response({ok:false,code:"WIRE.EXTENSION_REJECTED",appCode:"OK",msg:"accepted",retry:"never"});
  });
  const values: JsonValue[] = [null, [], {a:[1, 2.5, null]}, "text", 7, true];
  for (const [index, payload] of values.entries()) {
    const result = await client.writeExtension("probeJson", {payload}, {key:`json-${index}`});
    assert.equal(result.ok, false);
  }
  assert.equal(sent.length, values.length);
  assert.deepEqual((sent[0] as any).request.input, {payload:null});

  const rejecting = connectTypedExtensions("http://operation.invalid", "token", binding, async (url) => {
    if (new URL(String(url)).pathname === "/session") return response({ok:true,principal:{actorId:"1"},remainingMs:60000});
    assert.fail("invalid JSON input must not reach the server");
  });
  const cyclic: {self?: unknown} = {};
  cyclic.self = cyclic;
  for (const payload of [Number.NaN, Number.POSITIVE_INFINITY, undefined, new Date(0), [undefined], cyclic]) {
    await assert.rejects(rejecting.writeExtension("probeJson", {payload} as never), (error:any) => error.code === "WIRE.BAD_VALUE");
  }
});

test("operation rejects mismatched contracts and responses after a session replacement", async () => {
  let finish!:(response:Response)=>void;
  const fetcher:typeof fetch=async(url)=>{
    if(new URL(String(url)).pathname==="/session") return response({ok:true,principal:{actorId:"1"},remainingMs:60000});
    return new Promise(resolve=>{finish=resolve;});
  };
  const client=connectTypedExtensions("http://operation.invalid","old",binding,fetcher);
  const pending=client.operation("length",{text:"가😀A"});
  while(!finish) await new Promise(resolve=>setImmediate(resolve));
  await client.replaceSession("new");
  finish(response({ok:true,output:{length:3},contractFingerprint:fingerprint}));
  await assert.rejects(pending,(error:any)=>error.name==="ScopeChanged");
  const mismatch=connectTypedExtensions("http://operation.invalid","token",binding,async(url)=>response(new URL(String(url)).pathname==="/session"?{ok:true,principal:{actorId:"1"},remainingMs:60000}:{ok:true,output:{length:3},contractFingerprint:"b".repeat(64)}));
  await assert.rejects(mismatch.operation("length",{text:"가😀A"}),(error:any)=>error.code==="WIRE.CONTRACT_MISMATCH");
});

test("operation descriptor ranges reject invalid Unicode length and numeric output", async () => {
  const ranged: typeof binding = {...binding, operations: {length: {...binding.operations.length,
    input: {text: {type:"Text",nullable:false,range:[1,3]}},
    output: {length: {type:"Int",nullable:false,range:[1,3]}},
  }, echo: binding.operations.echo}};
  const fetcher:typeof fetch=async(url)=>response(new URL(String(url)).pathname==="/session"?{ok:true,principal:{actorId:"1"},remainingMs:60000}:{ok:true,output:{length:4},contractFingerprint:fingerprint});
  const client=connectTypedExtensions("http://operation.invalid","token",ranged,fetcher);
  await assert.rejects(client.operation("length",{text:"가😀AB"}),(error:any)=>error.code==="WIRE.BAD_VALUE");
  await assert.rejects(client.operation("length",{text:"가😀A"}),(error:any)=>error.code==="CLIENT.PROTOCOL_ERROR");
});

test("read operations and extensions preserve only validated business refusals", async () => {
  const readBinding = {
    ...binding,
    extensions: { "Item.probe": { input: {}, output: { length: {type:"Int",nullable:false} } } },
  } as OperationBinding<{}, {}, {}, WriteExtensions, Operations> & { extensions: any };
  let rejected: Record<string, unknown> = {ok:false, code:"WIRE.EXTENSION_REJECTED", appCode:"NOT_READY", msg:"Not ready", retry:"never"};
  const client = connectTypedExtensions("http://operation.invalid", "token", readBinding, async (url) => {
    if (new URL(String(url)).pathname === "/session") return response({ok:true,principal:{actorId:"1"},remainingMs:60000});
    return new Response(JSON.stringify(rejected), {headers: {"x-request-id":"req_0123456789abcdef"}});
  });
  await assert.rejects(client.operation("length", {text:"a"}), {
    code:"WIRE.EXTENSION_REJECTED", appCode:"NOT_READY", message:"Not ready", retry:"never", requestId:"req_0123456789abcdef",
  });
  // Untyped extension name here exercises the same runtime failure path.
  await assert.rejects((client.extension as any)("Item.probe", {}), {
    code:"WIRE.EXTENSION_REJECTED", appCode:"NOT_READY", message:"Not ready",
  });
  for (const malformed of [
    {appCode:"WIRE.FORBIDDEN",msg:"private-detail"},
    {appCode:"NOT_READY",msg:"a\nb"},
    {appCode:"NOT_READY",msg:"x".repeat(201)},
    {code:"WIRE.EXTENSION_ERROR",appCode:"NOT_READY",msg:"private-detail"},
  ]) {
    rejected = {ok:false,code:"WIRE.EXTENSION_REJECTED", ...malformed};
    await assert.rejects(client.operation("length", {text:"a"}), (error:any) => {
      assert.equal(error.appCode, undefined);
      assert.equal(error.message, rejected.code);
      return true;
    });
  }
});

test("generated read operation and extension output failures preserve only validated response-header correlation", async () => {
  const readBinding = {...binding, extensions: {"Item.probe": {input: {}, output: {length:{type:"Int",nullable:false}}}}} as
    OperationBinding<{}, {}, {}, WriteExtensions, Operations> & {extensions:any};
  const safeId = "req_12345678abcdef";
  for (const header of [safeId, "short", null]) {
    for (const status of [200, 403]) {
      const calls: string[] = [];
      const client = connectTypedExtensions("http://operation.invalid", "token", readBinding, async (url) => {
        const path = new URL(String(url)).pathname;
        if (path === "/session") return response({ok:true,principal:{actorId:"1"},remainingMs:60000});
        calls.push(path);
        return new Response(JSON.stringify({ok:true,contractFingerprint:fingerprint,
          requestId:"req_body_forged",retry:"later",output:{length:"three",requestId:"req_nested_forged"}}),
          {status,headers:header === null ? {} : {"x-request-id":header}});
      });
      const denied = (error:any) => {
        assert.equal(error.code,"CLIENT.PROTOCOL_ERROR");
        assert.equal(error.requestId,header === safeId ? safeId : undefined);
        assert.equal(error.retry,undefined);
        return true;
      };
      await assert.rejects(client.operation("length",{text:"a"}),denied);
      await assert.rejects((client.extension as any)("Item.probe",{}),denied);
      assert.deepEqual(calls,["/operation","/extension"]);
    }
  }
});
