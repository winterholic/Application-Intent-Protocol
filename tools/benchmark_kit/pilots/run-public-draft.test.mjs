import {test} from "node:test";
import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
import {execute,options} from "./run-public-draft.mjs";
const expected={s03:100,s05:90,s09:56,s10:66};
for(const [id,count] of Object.entries(expected)){
 test(id+" public fixture and mode selection",()=>{
  const path=new URL("./"+id+"/example-input.json",import.meta.url);
  const read=()=>readFileSync(path,"utf8");
  const both=execute(["--domain",id,"--input","fixture"],read);
  assert.equal(both.cases.length,6);
  assert.equal(both.cases.reduce((sum,row)=>sum+row.observations.length,0),count);
  for(const mode of ["native","integration"])
   assert.deepEqual(execute(["--mode",mode,"--domain",id,"--input","fixture"],read).cases,both.cases.filter(row=>row.mode===mode));
 });
}
test("invalid and duplicate options fail before reading any fixture",()=>{
 for(const args of [[],["--domain","s01","--input","fixture"],["--domain","s03"],["--domain","s03","--input","fixture","--mode","unknown"],["--domain","s03","--domain","s05","--input","fixture"],["--domain","s03","--input","fixture","--publish","yes"]])
  assert.throws(()=>execute(args,()=>assert.fail("unexpected file read")),/option|domain and input required|invalid mode/);
});
