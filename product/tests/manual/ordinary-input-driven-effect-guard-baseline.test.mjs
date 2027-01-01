// BIZ-01 capability diagnostic: declared numeric transition inputs can
// participate in from/allow and effect arithmetic, but not effect when.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {join} from "node:path";
import {writeFileSync} from "node:fs";
import {cleanupTemp,startFixture,run,binary} from "../../test-support/service-fixture.mjs";
import {pythonRun,sdkEntry,tsClient} from "../final-support.mjs";
const definition=`
resource Reader { fields { id: Id } }
actor Reader
resource Batch {
 fields { id: Id; remaining: Int(0..20); ceiling: Int(1..5); flag: Bool }
 rows read when true
 transition issue {
  input { amount: Int(1..5) }
  from remaining >= input.amount
  allow ceiling >= input.amount
  to remaining = remaining - input.amount
  update Sample when this.flag = true where batch = this.id { score = score + input.amount }
 }
 expose apply issue { target id; bulk maxRows 1 }
 expose read { select id,remaining,ceiling,flag; sort id; budget {rows 10;depth 1;deadline 2s;cost 1000} }
}
resource Sample {
 fields { id: Id; batch: Batch; score: Int(0..20) }
 rows read when true
 expose read { select id,score; sort id; budget {rows 10;depth 1;deadline 2s;cost 1000} }
}
`;
const seed="INSERT INTO ${S}.reader(id) VALUES(1); INSERT INTO ${S}.batch(id,remaining,ceiling,flag) VALUES(1,8,3,true),(2,8,3,false),(3,1,3,true); INSERT INTO ${S}.sample(id,batch_id,score) VALUES(11,1,2),(21,2,2),(31,3,2);";
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("ordinary input driven conditional effect capability "+wire,{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{reader:1},sdkImport:sdkEntry});
 try{
  const diagnostics=[];
  for(const [label,condition] of [["input-only","input.amount >= 2"],["ordinary-visible-field","this.ceiling >= input.amount"],["constant-and-input","this.flag = true and input.amount >= 2"]]){
   const path=join(f.dir,label+".aip");
   writeFileSync(path,definition.replace("when this.flag = true where","when "+condition+" where"));
   const checked=run(binary,["service","check",path],{allowFail:true});
   assert.notEqual(checked.status,0,"existing compiler must not silently claim this unsupported capability");
   assert.match(checked.stdout+"\n"+checked.stderr,/input/u);
   diagnostics.push({label,status:checked.status,stdout:checked.stdout.trim(),stderr:checked.stderr.trim()});
  }
  const id=n=>wire==="safe"?n:String(n);
  const state=()=>JSON.parse(f.sql("SELECT json_build_object('batches',(SELECT json_agg(json_build_array(id,remaining,ceiling,flag) ORDER BY id) FROM ${S}.batch),'samples',(SELECT json_agg(json_build_array(id,batch_id,score) ORDER BY id) FROM ${S}.sample),'journal',(SELECT COALESCE(json_agg(key ORDER BY key),'[]'::json) FROM ${S}.aip_idem))"));
  const initial=state(),client=await tsClient(f,"reader");
  const op=(n,a)=>({apply:"Batch.issue",target:{ids:[id(n)]},input:{amount:a}});
  for(const [request,key,code] of [[op(1,0),"zero","WIRE.BAD_VALUE"],[op(1,4),"ceiling","WIRE.FORBIDDEN"],[op(3,2),"remaining","WIRE.INVALID_STATE"]]){
   const denied=await client.apply(request,{key});assert.equal(denied.ok,false,JSON.stringify(denied));assert.equal(denied.code,code,JSON.stringify(denied));assert.deepEqual(state(),initial);
  }
  const first=await client.apply(op(1,3),{key:"ts-issue"});assert.equal(first.ok,true,JSON.stringify(first));
  const second=pythonRun(f,`
r=json.loads(os.environ["REQUEST"])
out=binding.apply_batch_issue(client,r["target"],input=r["input"],key="py-issue")
print(json.dumps(out))
`,{token:"reader",env:{REQUEST:JSON.stringify(op(2,2))}});assert.equal(second.ok,true,JSON.stringify(second));
  const final=state();assert.deepEqual(final,{batches:[[1,5,3,true],[2,6,3,false],[3,1,3,true]],samples:[[11,1,5],[21,2,2],[31,3,2]],journal:["py-issue","ts-issue"]});
  const replay=await client.apply(op(1,3),{key:"ts-issue"});assert.equal(replay.replayed,true);assert.deepEqual(state(),final);
  console.log(JSON.stringify({wire,diagnostics,final}));
 }finally{await f.stop();}
});
