import assert from "node:assert/strict";
import { test } from "node:test";
import { LOCK_VERSION, compareTemplateLock, compilerExecutionDigest } from "../tools/template-lock.mjs";
const entry = {executionDigest:"a".repeat(64),definitionSha256:"b".repeat(64),inputsSha256:"c".repeat(64),stepCount:3};
const lock = {version:LOCK_VERSION,templates:{sample:entry}};

test("only a complete compiler success receipt supplies the execution digest",()=>{
  assert.equal(compilerExecutionDigest({ok:true,executionDigest:entry.executionDigest}),entry.executionDigest);
  for(const report of [null,[],{}, {ok:false,executionDigest:entry.executionDigest},{ok:true},
    {ok:true,executionDigest:"a".repeat(63)}, {ok:true,executionDigest:"a".repeat(64)+"\n"},
    {ok:true,executionDigest:"A".repeat(64)}, {ok:true,executionDigest:[entry.executionDigest]}]) assert.throws(()=>compilerExecutionDigest(report));
});

test("lock version and exact fields are verified without changing the denominator",()=>{
  assert.deepEqual(compareTemplateLock(lock,lock),[]);
  for(const bad of [null,[],{...lock,version:"other"},{...lock,templates:null},{...lock,extra:true}]) assert.match(compareTemplateLock(bad,lock).join("\n"),/invalid format or version/);
  for(const bad of [null,[],{}, {...entry,extra:true},{...entry,stepCount:0},{...entry,stepCount:"3"},
    {...entry,inputsSha256:entry.inputsSha256+"\n"}]) assert.match(compareTemplateLock({...lock,templates:{sample:bad}},lock).join("\n"),/invalid template lock entry/);
  assert.match(compareTemplateLock({...lock,templates:{}},lock).join("\n"),/missing from templates.lock.json/);
  assert.match(compareTemplateLock({...lock,templates:{...lock.templates,gone:entry}},lock).join("\n"),/template directory is gone/);
  for(const key of Object.keys(entry)){
    const changed={...entry,[key]:key==="stepCount"?4:"d".repeat(64)};
    assert.match(compareTemplateLock(lock,{...lock,templates:{sample:changed}}).join("\n"),new RegExp(key+" changed"));
  }
});
