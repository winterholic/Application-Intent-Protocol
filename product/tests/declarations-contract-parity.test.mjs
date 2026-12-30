// Same JSON corpus through the shipped TS and Python SDK validators, no server or DB.
import assert from "node:assert/strict";
import { test } from "node:test";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { readFileSync } from "node:fs";
import { validateDeclarations, DECLARATIONS_VERSION } from "../sdk/transport/declarations.ts";

const fingerprint = "a".repeat(64);
const sync = { lifetime:"sync", effect:"none", deadlineMs:1000, dependencies:{worker:[],authorization:[]}, input:{}, output:{} };
const stream = {...sync,lifetime:"stream",chunk:{},maxChunks:4,maxBytes:1000};
const durable = {...sync,lifetime:"durable",effect:"managed",priority:"high"};
const good = {ok:true,contractFingerprint:fingerprint,idWire:"decimal-string-v13",declarations:{
  version:DECLARATIONS_VERSION,scope:"declared-public",authorization:"checked-on-call",idWire:"decimal-string-v13",
  resources:{},operations:{inspect:sync},featuresInUse:{},featureCatalog:"aip-feature-catalog/1"
}};
const cases = [
  ["sync",good,null],["stream",{...good,declarations:{...good.declarations,operations:{inspect:stream}}},null],
  ["durable",{...good,declarations:{...good.declarations,operations:{inspect:durable}}},null],
  ["legacy",{...good,idWire:undefined,declarations:{...good.declarations,idWire:"legacy"}},null],
  ["server refusal",{ok:false,code:"WIRE.BAD_REQUEST",retry:"never"},"WIRE.BAD_REQUEST"],
];
const op=(name,descriptor)=>cases.push([name,{...good,declarations:{...good.declarations,operations:{inspect:descriptor}}},"CLIENT.PROTOCOL_ERROR"]);
const root=(name,fields)=>cases.push([name,{...good,...fields},"CLIENT.PROTOCOL_ERROR"]);
root("explicit null wire",{idWire:null}); root("fingerprint trailing newline",{contractFingerprint:fingerprint+"\n"});
for (const [name,fields] of [
  ["array lifetime",{lifetime:[]}],["bad effect",{effect:"external"}],["missing effect",{effect:undefined}],
  ["zero deadline",{deadlineMs:0}],["fractional deadline",{deadlineMs:1.25}],["unsafe deadline",{deadlineMs:Number.MAX_SAFE_INTEGER+1}],
  ["bool deadline",{deadlineMs:true}],["missing dependencies",{dependencies:undefined}],["array dependencies",{dependencies:[]}],
  ["missing dependency key",{dependencies:{worker:[]}}],["private plan member",{dependencies:{worker:[],authorization:[],nativePlan:{}}}],
  ["unknown operation member",{implementation:"not-public"}],["sync chunk",{chunk:{}}],["sync frame cap",{maxChunks:4}],
  ["invalid byte cap",{maxBytes:0}],["sync priority",{priority:"normal"}],["durable invalid priority",{...durable,priority:"urgent"}],
  ["sync workflow",{workflow:{}}],["durable invalid workflow",{...durable,workflow:[]}],
  ["access duplicate",{accessKinds:["http","http"]}],["access non-string",{accessKinds:[{}]}],["access invalid",{accessKinds:["HTTP"]}],
]) op(name,{...sync,...fields});
for(const [name,fields] of [
  ["stream missing chunk",{chunk:undefined}],["stream missing maxChunks",{maxChunks:undefined}],["stream missing maxBytes",{maxBytes:undefined}],
  ["stream zero chunks",{maxChunks:0}],["stream excessive chunks",{maxChunks:100001}],["stream fractional chunks",{maxChunks:1.5}],
  ["stream zero bytes",{maxBytes:0}],["stream priority",{priority:"high"}]
]) op(name,{...stream,...fields});

const schemaCorpus=JSON.parse(readFileSync(new URL("./fixtures/public-declarations-schema-corpus.json",import.meta.url),"utf8"));
for (const entry of schemaCorpus.cases) {
  const declarations=structuredClone(schemaCorpus.base);
  for(const edit of entry.edits){
    const parent=edit.path.slice(0,-1).reduce((value,key)=>value[key],declarations);
    const key=edit.path.at(-1);
    if(edit.remove)delete parent[key];
    else parent[key]=structuredClone(edit.value);
  }
  cases.push(["schema: "+entry.name,{...good,declarations},entry.expected?null:"CLIENT.PROTOCOL_ERROR"]);
}

test("embedded SDK schema is synchronized with the single specification",()=>{
  const r=spawnSync(process.execPath,[fileURLToPath(new URL("../../tools/sync-public-declaration-schema.mjs",import.meta.url))],{encoding:"utf8",timeout:10000});
  assert.equal(r.status,0,r.stderr || r.stdout);
});

test("both public declaration SDKs agree on nested schema and envelope admission",()=>{
  const corpus=cases.map(([name,input,expected])=>({name,input,expected}));
  const python=spawnSync("python3",["-c",`
import json, sys
from aip_sdk import validate_declarations, AipError
out = []
for case in json.load(sys.stdin):
    try:
        validate_declarations(case["input"])
        code = None
    except AipError as exc:
        code = exc.code
    except Exception as exc:
        code = "unexpected:" + type(exc).__name__
    out.append({"name":case["name"],"code":code})
print(json.dumps(out))
`],{input:JSON.stringify(corpus),encoding:"utf8",env:{...process.env,PYTHONPATH:fileURLToPath(new URL("../python/",import.meta.url)),PYTHONDONTWRITEBYTECODE:"1"},timeout:30000});
  assert.equal(python.status,0,python.stderr);
  const ts = corpus.map(({name,input})=>{
    let code=null;
    try { validateDeclarations(JSON.parse(JSON.stringify(input))); } catch(error) { code=error.code ?? "unexpected:"+error.name; }
    return {name,code};
  });
  const expected=corpus.map(({name,expected:code})=>({name,code}));
  assert.deepEqual(ts,expected);
  assert.deepEqual(JSON.parse(python.stdout),expected);
});
