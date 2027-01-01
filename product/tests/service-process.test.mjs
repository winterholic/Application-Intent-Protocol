import assert from "node:assert/strict";
import {spawn} from "node:child_process";
import {test} from "node:test";
import {waitForServiceStart, stopServiceProcess} from "../tools/service-process.mjs";
const ready={ok:true,event:"listening",address:"127.0.0.1:12345"};
const childFor=source=>spawn(process.execPath,["-e",source],{stdio:["ignore","pipe","pipe"]});
const wait=child=>waitForServiceStart(child,{timeoutMs:3000});
const running=record=>`console.log(${JSON.stringify(JSON.stringify(record))});setInterval(()=>{},1000)`;
const alive=child=>child.exitCode===null&&child.signalCode===null;

test("split ready record, drain suffix and stop owned child",async()=>{
 const child=childFor(`const b=Buffer.from(${JSON.stringify(JSON.stringify({...ready,label:"한"})+"\n")});const n=b.indexOf(0xed)+1;process.stdout.write(b.subarray(0,n));setTimeout(()=>{process.stdout.write(b.subarray(n));process.stdout.write("x".repeat(100000));},20);setInterval(()=>{},1000)`);
 try {const result=await wait(child);assert.equal(result.started,true);assert.equal(result.line.label,"한");}
 finally {await stopServiceProcess(child,500);}
 assert.equal(alive(child),false);
});
test("refusal retains drained diagnostics and no late success",async()=>{
 const child=childFor(`console.log('{"ok":false,"code":"WIRE.SCHEMA_MISMATCH"}');setTimeout(()=>{console.error("migrate first");process.exitCode=1},20)`);
 const result=await wait(child);assert.equal(result.started,false);assert.equal(result.code,"WIRE.SCHEMA_MISMATCH");assert.match(result.errors,/migrate first/);assert.equal(alive(child),false);
});
test("bad records, partial exit and byte limits are failures",async()=>{
 const sources=[running({...ready,address:"127.0.0.1:0"}),running({...ready,address:"example.invalid:443"}),running({...ready,label:"한".repeat(23000)}),`process.stdout.write(Buffer.from([255,10]));setInterval(()=>{},1000)`,`process.stdout.write('{');process.exitCode=1`,`console.log('not json');setInterval(()=>{},1000)`];
 for(const source of sources){const child=childFor(source);try{const result=await wait(child);assert.equal(result.started,false);assert.equal(result.code,"BAD_OUTPUT");}finally{await stopServiceProcess(child,500);}assert.equal(alive(child),false);}
});
test("deadline, spawn failure and SIGTERM escalation are bounded",async()=>{
 const silent=childFor("setInterval(()=>{},1000)");try{assert.equal((await waitForServiceStart(silent,{timeoutMs:100})).code,"START_TIMEOUT");}finally{await stopServiceProcess(silent,500);}
 const missing=spawn("/nonexistent-aip-process-fixture",[],{stdio:["ignore","pipe","pipe"]});assert.equal((await wait(missing)).code,"SPAWN_FAILED");await stopServiceProcess(missing,500);
 const stubborn=childFor(`process.on('SIGTERM',()=>{});${running(ready)}`);try{assert.equal((await wait(stubborn)).started,true);}finally{await stopServiceProcess(stubborn,100);}assert.equal(stubborn.signalCode,"SIGKILL");
});
test("custom contract validation is retained",async()=>{
 const child=childFor(running(ready));try{const result=await waitForServiceStart(child,{timeoutMs:3000,accept:line=>line.fingerprint==="a".repeat(64)});assert.equal(result.code,"BAD_OUTPUT");}finally{await stopServiceProcess(child,500);}
});
