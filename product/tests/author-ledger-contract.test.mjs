import assert from "node:assert/strict";
import {createHash} from "node:crypto";
import {test} from "node:test";
import {decodeAuthorJson, validateAuthorLedger} from "../../tools/author-loop/ledger-contract.mjs";
const version="aip-author-loop-ledger/1", at="2026-12-31T00:00:00Z";
const hash=text=>createHash("sha256").update(text).digest("hex");
const text="actor principal\n";
const base=()=>({version,task:"instrument",agent:null,startedAt:at,startSha256:hash(text),rounds:[]});
const round=()=>({n:1,at,ok:true,stage:"scenarios",sha256:hash(text),text,edit:{added:0,removed:0},durationMs:10,
  scenarios:{passed:1,total:1,results:[{name:"lookup",ok:true}]},diagnostics:[]});
const ledger=()=>({...base(),rounds:[round()]});
const verify=value=>validateAuthorLedger(value,version);

test("valid initial, successful, failed, historical and measured ledgers retain shape",()=>{
 for(const value of [base(),ledger(),{...base(),rounds:[{...round(),ok:false,stage:"check",scenarios:undefined}]},
  {...base(),rounds:[{...round(),ok:false,scenarios:{passed:0,total:null,results:[{name:"setup",ok:false}]}}]},
  {...base(),rounds:[{...round(),ok:false,scenarios:{passed:1,total:1,results:[{name:"lookup",ok:true},{name:"cleanup",ok:false}]}}]},
  {...base(),rounds:[{...round(),text:undefined,durationMs:undefined,scenarios:{passed:1,total:1}}]},
  {...ledger(),usage:{measured:true,totalTokens:50,inputTokens:null,outputTokens:null,source:"measured runtime"}}]){
  assert.deepEqual(verify(value),value);
 }
});
test("ambiguous evidence fails before interpretation; ordinary nested keys still work",()=>{
 for(const raw of ['{"ok":false,"ok":true}','{"r":{"ok":false,"\\u006fk":true}}','{"rows":[{"x":1,"x":2}]}']) assert.throws(()=>decodeAuthorJson(raw),/ambiguous/);
 assert.deepEqual(decodeAuthorJson('{"a":{"x":1},"b":{"x":2},"quoted":"{\\"x\\":1}"}'),{a:{x:1},b:{x:2},quoted:'{"x":1}'});
});
test("unproven success and incoherent result counts cannot enter a report",()=>{
 const mutate=[r=>r.ok="false",r=>r.n=2,r=>r.edit.added=-1,r=>r.durationMs=1.5,r=>r.text="changed",
  r=>r.executionDigest="bad",r=>r.taskRevisionVerified=false,r=>r.stage="check",r=>r.scenarios.total=0,
  r=>r.scenarios.total=2,r=>r.scenarios.passed=0,r=>r.scenarios.results.push({name:"cleanup",ok:false}),
  r=>r.scenarios.results[0].ok="true",r=>r.scenarios.results=[],r=>r.scenarios={passed:0,total:null,results:[]}];
 for(const change of mutate){const value=ledger();change(value.rounds[0]);assert.throws(()=>verify(value),/invalid author-loop ledger/);}
});
test("bad envelope, metadata and nonmeasured usage are rejected",()=>{
 for(const value of [null,[],{...base(),rounds:{}},{...base(),startSha256:"wrong"},{...base(),startedAt:"bad"},
  {...base(),usage:{measured:false,totalTokens:2,inputTokens:1,outputTokens:1,source:"estimated"}},
  {...base(),usage:{measured:true,totalTokens:-1,inputTokens:null,outputTokens:null,source:"runtime"}}]) assert.throws(()=>verify(value));
 assert.throws(()=>verify({...base(),version:"other"}),/unknown ledger version/);
});
