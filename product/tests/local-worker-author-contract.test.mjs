// Actual local CLI generates declaration-only Worker author contracts.
// No DB/worker process or provider invocation in this lane. The shared checker
// may use the existing explicitly pinned uv fallback when direct mypy is absent.
import assert from "node:assert/strict";
import {spawn,spawnSync} from "node:child_process";
import {chmodSync,mkdirSync,mkdtempSync,readFileSync,readdirSync,readlinkSync,lstatSync,rmSync,statSync,symlinkSync,writeFileSync} from "node:fs";
import {tmpdir} from "node:os";
import {join,resolve} from "node:path";
import {after,test} from "node:test";
import {resolvePythonCheckers} from "../test-support/python-checkers.mjs";
const root=resolve(import.meta.dirname,"../..");
const binary=process.env.AIP_BIN??join(root,"target/debug/aip");
const tsc=process.env.AIP_TSC??join(root,"product/sdk-toolchain/node_modules/.bin/tsc");
const {mypy,pyright}=resolvePythonCheckers(root);
const temp=mkdtempSync(join(tmpdir(),"aip-worker-author-"));
after(()=>rmSync(temp,{recursive:true,force:true}));
const orders=join(root,"product/tests/fixtures/expr-apps/orders/orders.target-b.aip");
const flowTest=readFileSync(join(root,"product/tests/final-flow-job-events.test.mjs"),"utf8");
const quote=String.fromCharCode(96);
const mark="const definition = "+quote;
const start=flowTest.indexOf(mark)+mark.length;
assert.ok(start>=mark.length);
const end=flowTest.indexOf(quote+";",start);
assert.ok(end>start);
const flowDefinition=flowTest.slice(start,end);
assert.ok(!flowDefinition.includes("$"+"{"));
const sourceDir=join(temp,"source");
mkdirSync(sourceDir,{mode:0o700});
const flow=join(sourceDir,"flow.aip");writeFileSync(flow,flowDefinition);
function run(program,args,cwd=root){
 const [executable,...prefix]=Array.isArray(program)?program:[program];
 const r=spawnSync(executable,[...prefix,...args],{cwd,encoding:"utf8",maxBuffer:8<<20,timeout:120000});
 assert.equal(r.error,undefined,program+": "+r.error);return r;
}
function success(r){assert.equal(r.status,0,r.stdout+"\n"+r.stderr);return r.stdout;}
function generate(file,member,wire,lang,out){
 const report=JSON.parse(success(run(binary,["service","worker-author",file,"--member",member,"--wire",wire,"--lang",lang,"--out",out])));
 assert.deepEqual(report,{ok:true,workerAuthorVersion:"aip-worker-author/1",scope:"private-local-worker-authoring",idWire:wire==="safe"?"safe-number-v13":"decimal-string-v13"});
 if(process.platform!=="win32")assert.equal(statSync(out).mode&0o777,0o600);
 return readFileSync(out,"utf8");
}
const lines=s=>s.split("\n").filter(l=>l.trim()).length;
function tscType(dir,file){return run(tsc,["--strict","--noEmit","--target","esnext","--module","nodenext","--moduleResolution","nodenext","--pretty","false",file],dir);}
function mypyType(dir,file){return run(mypy,["--strict","--no-incremental","--python-version","3.11","--cache-dir",join(dir,".mypy_cache"),file],dir);}
function pyrightType(dir,file){
 if(!pyright){assert.ok(!process.env.AIP_REQUIRE_PYRIGHT,"AIP_REQUIRE_PYRIGHT but AIP_PYRIGHT is absent");return;}
 const config=join(dir,"pyrightconfig.json");
 writeFileSync(config,JSON.stringify({typeCheckingMode:"strict",pythonVersion:"3.11",include:[file]}));
 return run(pyright,["--project",config],dir);
}
// Same application implementation on both sides. The manual prelude
// duplicates the precise DTOs and permission-shaped ctx methods; generated
// prelude imports them. This measures authoring glue, not backend code savings.
const tsBody=[
 "export async function placeAtomic(input: Input, ctx: Ctx): Promise<Output> {",
 '  const page = await ctx.data.read({read:"Product",select:["id","price","stock"],filter:[{field:"id",op:"eq",value:input.product}]});',
 "  const row = page.rows[0];",
 '  if (!row || row.price === undefined || row.stock === undefined) throw ctx.reject("NO_SUCH_PRODUCT");',
 '  if (row.stock < input.qty) throw ctx.reject("INSUFFICIENT_STOCK");',
 "  const total = input.qty * row.price;",
 '  await ctx.data.apply("Product","take",[input.product],undefined,undefined,undefined,{qty:input.qty});',
 '  const order = await ctx.data.create("Order",{owner:input.owner,total:0,placed:false});',
 '  await ctx.data.create("OrderLine",{order,product:input.product,qty:input.qty,unitPrice:row.price});',
 '  await ctx.data.apply("Order","settle",[order],undefined,{total});',
 "  return {id:order,total};",
 "}",
].join("\n")+"\n";
function tsManual(wire){
 const id=wire==="safe"?"number":"string";
 return [
  "type EntityId = "+id+";",
  "type Input = {owner:EntityId;product:EntityId;qty:number};",
  "type Output = {id:EntityId;total:number};",
  "type ProductRow = {id?:EntityId;price?:number;stock?:number};",
  'type ProductQuery = {read:"Product";select:readonly ("id"|"price"|"stock")[];filter?:readonly {field:"id";op:"eq";value:EntityId}[]};',
  "interface Data {",
  "  read(query: ProductQuery): Promise<{rows:readonly ProductRow[]}>;",
  '  apply(res:"Product",name:"take",ids:readonly EntityId[],key:undefined,values:undefined,expect:undefined,input:{qty:number}): Promise<{changed:readonly EntityId[];unchanged:readonly EntityId[]}>;',
  '  apply(res:"Order",name:"settle",ids:readonly EntityId[],key:undefined,values:{total:number}): Promise<{changed:readonly EntityId[];unchanged:readonly EntityId[]}>;',
  '  create(res:"Order",values:{owner:EntityId;total:number;placed:boolean}): Promise<EntityId>;',
  '  create(res:"OrderLine",values:{order:EntityId;product:EntityId;qty:number;unitPrice:number}): Promise<EntityId>;',
  "}",
  "interface Ctx { data:Data; reject(code:string,message?:string):Error }",
 ].join("\n")+"\n";
}
const pyBody=[
 "async def process(inp: Input, ctx: Ctx) -> Output:",
 '    page = await ctx.data.read({"read":"Task","select":["id","phase"]})',
 '    row = next((r for r in page["rows"] if "id" in r and r["id"] == inp["task"]), None)',
 '    if row is None or "id" not in row: raise ctx.reject("MISSING_TASK")',
 '    task = row["id"]',
 '    await ctx.data.apply("Task","start",[task],"start-"+str(task))',
 '    await ctx.events.publish("progress","started",{"task":str(task),"step":"started"})',
 '    await ctx.data.apply("Task","finish",[task],"finish-"+str(task))',
 '    await ctx.events.publish("progress","finished",{"task":str(task),"step":"finished"})',
 '    return {"phase":"DONE","steps":2}',
].join("\n")+"\n";
function pyManual(wire){
 return [
  "from typing import Literal, Protocol, TypedDict",
  "EntityId = "+(wire==="safe"?"int":"str"),
  "class Input(TypedDict):",
  "    task: EntityId",
  "class Output(TypedDict):",
  "    phase: str",
  "    steps: int",
  "class TaskRow(TypedDict, total=False):",
  "    id: EntityId",
  "    phase: str",
  "class ReadReply(TypedDict):",
  "    rows: list[TaskRow]",
  "class TaskQuery(TypedDict):",
  '    read: Literal["Task"]',
  '    select: list[Literal["id","phase"]]',
  "class ApplyReply(TypedDict):",
  "    changed: list[EntityId]",
  "    unchanged: list[EntityId]",
  "class Data(Protocol):",
  "    async def read(self, query: TaskQuery, /) -> ReadReply: ...",
  '    async def apply(self, res: Literal["Task"], name: Literal["start","finish"], ids: list[EntityId], key: str, /) -> ApplyReply: ...',
  "class Events(Protocol):",
  '    async def publish(self, stream: Literal["progress"], key: str, payload: dict[str,str], /) -> object: ...',
  "class Ctx(Protocol):",
  "    data: Data",
  "    events: Events",
  "    def reject(self, code: str) -> Exception: ...",
 ].join("\n")+"\n";
}
for(const wire of ["decimal","safe"])test("private Worker author type contracts and actual typed-glue reduction "+wire,{timeout:120000},()=>{
 const dir=join(temp,wire);mkdirSync(dir,{mode:0o700});
 const ts=generate(orders,"Order.placeAtomic",wire,"ts",join(dir,"order.d.ts"));
 const py=generate(flow,"process",wire,"python",join(dir,"job.pyi"));
 assert.ok(ts.includes("Order.placeAtomic")&&ts.includes("Product")&&ts.includes("OrderLine"));
 assert.ok(!ts.includes("shopb.placeAtomic")&&!ts.includes("allow owner")&&!ts.includes("accessKinds"));
 assert.ok(py.includes("process")&&py.includes("progress")&&!py.includes("flow.process"));
 assert.match(ts,/execution facts: [a-f0-9]{64}/);assert.match(py,/execution facts: [a-f0-9]{64}/);
 const tsBefore=tsManual(wire),tsAfter='import type {Input,Output,Ctx} from "./order";\n';
 const pyBefore="from __future__ import annotations\n"+pyManual(wire),pyAfter="from __future__ import annotations\nfrom typing import TYPE_CHECKING\nif TYPE_CHECKING:\n    from job import Input, Output, Ctx\n";
 for(const [file,code] of [["order-manual.ts",tsBefore+tsBody],["order-authored.ts",tsAfter+tsBody],["job_manual.py",pyBefore+pyBody],["job_authored.py",pyAfter+pyBody]])writeFileSync(join(dir,file),code);
 success(tscType(dir,"order-manual.ts"));success(tscType(dir,"order-authored.ts"));
 success(mypyType(dir,"job_manual.py"));success(mypyType(dir,"job_authored.py"));
 for(const f of ["job_manual.py","job_authored.py"]){const r=pyrightType(dir,f);if(r)success(r);}
 const metrics=[["order",lines(tsBefore),lines(tsAfter),lines(tsBody)],["job",lines(pyBefore),lines(pyAfter),lines(pyBody)]];
 for(const [,before,after] of metrics)assert.ok(before>after);
 // Each negative line must actually be rejected, not merely fail the file
 // due to a missing import or malformed generated declaration.
 const id=wire==="safe"?"1":'"1"',wrongId=wire==="safe"?'"1"':"1";
 const tsBad=[
 'import type {Ctx,Input,Output} from "./order";',
 "declare const ctx:Ctx;",
 "declare const inp:Input;",
 "async function bad(){",
 '  // @ts-expect-error read outside exact grant',
 '  await ctx.data.read({read:"Order",select:["id"]});',
 '  // @ts-expect-error hidden/unknown field',
 '  await ctx.data.read({read:"Product",select:["notExposed"]});',
 '  // @ts-expect-error wrong filter target identity wire',
 '  await ctx.data.read({read:"Product",select:["id"],filter:[{field:"id",op:"eq",value:'+wrongId+'}]});',
 '  // @ts-expect-error ungranted transition',
 '  await ctx.data.apply("Product","settle",['+id+']);',
 '  // @ts-expect-error missing declared arithmetic input',
 '  await ctx.data.apply("Product","take",['+id+']);',
 '  // @ts-expect-error empty patch',
 '  await ctx.data.apply("Order","settle",['+id+'],undefined,{});',
 '  // @ts-expect-error missing required create fields',
 '  await ctx.data.create("Order",{owner:inp.owner});',
 '  // @ts-expect-error write extension cannot call outbound HTTP',
 '  await ctx.http.call("billing",{},"key");',
 '  // @ts-expect-error no job metadata outside a job',
 '  const attempt:number=ctx.job.attempt;',
 '  // @ts-expect-error wrong return shape',
 '  const result:Output={id:inp.product,total:"bad"};',
 '  void [attempt,result];',
 '}',
 ].join("\n")+"\n";
 writeFileSync(join(dir,"bad.ts"),tsBad);success(tscType(dir,"bad.ts"));
 const pyNegative=[
  'await ctx.data.read({"read":"Other","select":["id"]})',
  'await ctx.data.read({"read":"Task","select":["unknown"]})',
  'await ctx.data.apply("Task","start",[inp["task"]])',
  'await ctx.data.apply("Task","start",['+wrongId+'],"key")',
  'await ctx.events.publish("private","key",{})',
  'await ctx.http.call("billing",{},"key")',
  'result: Output = {"phase":"DONE","steps":"no"}',
 ];
 const pyPrelude=["from job import Input, Output, Ctx","async def bad(inp: Input, ctx: Ctx) -> Output:"];
 writeFileSync(join(dir,"bad.py"),[...pyPrelude,...pyNegative.map(s=>"    "+s),"    return result"].join("\n")+"\n");
 const bad=mypyType(dir,"bad.py");assert.notEqual(bad.status,0,bad.stdout+bad.stderr);
 const expected=pyNegative.map((_,i)=>pyPrelude.length+i+1);
 const errors=[...new Set([...bad.stdout.matchAll(/bad\.py:(\d+)(?::\d+)?: error:/g)].map(m=>Number(m[1])))].sort((a,b)=>a-b);
 assert.deepEqual(errors,expected,bad.stdout);
 const badPyright=pyrightType(dir,"bad.py");
 if(badPyright){
  assert.notEqual(badPyright.status,0,badPyright.stdout+badPyright.stderr);
  const errs=[...new Set([...badPyright.stdout.matchAll(/bad\.py:(\d+):\d+ - error:/g)].map(m=>Number(m[1])))].sort((a,b)=>a-b);
  assert.deepEqual(errs,expected,badPyright.stdout);
 }
 console.log(JSON.stringify({wire,metrics:metrics.map(([task,before,after,body])=>({task,manualTypeGlueLines:before,generatedTypeImportLines:after,unchangedBusinessLines:body,removedHandAuthoredLines:before-after})),actualWorker:"NOT_RUN"}));
});
test("scope is explicit and output is private, fresh, separate from definition and normal client bytes",{timeout:120000},async()=>{
 const dir=join(temp,"guards");mkdirSync(dir,{mode:0o700});
 const binding=join(dir,"binding.ts"),second=join(dir,"binding2.ts");
 success(run(binary,["service","gen",orders,"--out",binding]));
 const publicBefore=success(run(binary,["service","catalog",orders,"--public"]));
 const original=readFileSync(binding);
 const typeOut=join(dir,"contract.d.ts");
 generate(orders,"Order.placeAtomic","decimal","ts",typeOut);
 const unchanged=readFileSync(typeOut);
 for(const [member,out] of [["Order.placeAtomic",typeOut],["Order.placeAtomic",binding],["missing",join(dir,"missing.d.ts")],["Order.placeAtomic",join(dir,"wrong.ts")],["process",join(sourceDir,"inside.pyi")]]){
  const file=member==="process"?flow:orders;
  const lang=member==="process"?"python":"ts";
  const rejected=run(binary,["service","worker-author",file,"--member",member,"--lang",lang,"--out",out]);
  assert.notEqual(rejected.status,0,rejected.stdout+rejected.stderr);
 }
 // The source directory guard alone does not prevent a sibling package
 // directory inside the same checkout from receiving private grants.
 const checkout=join(temp,"checkout"), definitions=join(checkout,"definitions"), sibling=join(checkout,"staging");
 mkdirSync(definitions,{recursive:true,mode:0o700});mkdirSync(sibling,{mode:0o700});
 mkdirSync(join(checkout,".git"),{mode:0o700});
 const copy=join(definitions,"flow.aip");writeFileSync(copy,flowDefinition);
 const blocked=run(binary,["service","worker-author",copy,"--member","process","--lang","python","--out",join(sibling,"blocked.pyi")]);
 assert.notEqual(blocked.status,0);assert.deepEqual(readdirSync(sibling),[]);
 if(process.platform!=="win32"){
  const permissive=join(temp,"permissive");mkdirSync(permissive,{mode:0o755});chmodSync(permissive,0o755);
  const rejected=run(binary,["service","worker-author",flow,"--member","process","--lang","python","--out",join(permissive,"blocked.pyi")]);
  assert.notEqual(rejected.status,0);assert.deepEqual(readdirSync(permissive),[]);
  const dangling=join(dir,"dangling.d.ts"),missing=join(dir,"never-created");
  symlinkSync(missing,dangling);
  const symlink=run(binary,["service","worker-author",orders,"--member","Order.placeAtomic","--out",dangling]);
  assert.notEqual(symlink.status,0);
  assert.ok(lstatSync(dangling).isSymbolicLink());assert.equal(readlinkSync(dangling),missing);assert.ok(!readdirSync(dir).includes("never-created"));
 }
 const raceTarget=join(dir,"race.d.ts");
 const attempt=()=>new Promise((resolve,reject)=>{
  const child=spawn(binary,["service","worker-author",orders,"--member","Order.placeAtomic","--wire","decimal","--lang","ts","--out",raceTarget],{cwd:root,stdio:["ignore","pipe","pipe"]});
  let log="";child.stdout.on("data",chunk=>{log+=chunk;});child.stderr.on("data",chunk=>{log+=chunk;});
  child.on("error",reject);child.on("close",status=>resolve({status,log}));
 });
 const race=await Promise.all([attempt(),attempt()]);
 assert.equal(race.filter(r=>r.status===0).length,1,JSON.stringify(race));
 assert.deepEqual(readFileSync(raceTarget),unchanged);
 if(process.platform!=="win32")assert.equal(statSync(raceTarget).mode&0o777,0o600);
 assert.ok(readdirSync(dir).every(name=>!name.startsWith(".aip-worker-author-")));
 assert.deepEqual(readFileSync(typeOut),unchanged);assert.deepEqual(readFileSync(binding),original);
 success(run(binary,["service","gen",orders,"--out",second]));
 assert.deepEqual(readFileSync(second),original);
 assert.equal(success(run(binary,["service","catalog",orders,"--public"])),publicBefore);
});

test("empty read grants, explicit read restriction, sync context and managed capability names", {timeout:120000},()=>{
 const file=join(sourceDir,"scopes.aip");
 writeFileSync(file,`
resource Keeper { fields { id: Id; active: Bool } }
actor Keeper
access inspect(k: Keeper) = k.active = true
resource Sensor {
 fields { id: Id; label: Text(1..60) }
 rows read when true
 expose read { select id, label; filter label.eq, label.like; sort id; budget { rows 10; depth 1; cost 500; deadline 2s; offset 10 } }
 aggregate total: Int { source Sensor; sourceAccess inspect(actor); where true; callerFilter none; rowOutput none; release count }
 expose aggregate total
 extension read broad { input {} output { count: Int } access Sensor.total effect none deadline 2s implementation "probe.broad" }
 extension read limited { input {} output { count: Int } access read.Sensor effect none deadline 2s implementation "probe.limited" }
}
resource Station {
 fields { id: Id; label: Text(1..60) }
 rows read when true
 expose read { select id, label; sort id; budget { rows 10; depth 1; cost 500; deadline 2s } }
}
operation read status {
 input { name: Text(1..60) }
 output { value: Int }
 allow actor != null
 effect none
 deadline 2s
 implementation "probe.status"
}
operation job deliver {
 input { name: Text(1..60) }
 output { value: Int }
 allow actor != null
 access read.Sensor, http.billing, files.reports, events.progress, messages.updates, jobs.status
 effect managed
 deadline 10s
 implementation "probe.deliver"
}
`);
 const dir=join(temp,"scopes");mkdirSync(dir,{mode:0o700});
 for(const [member,name] of [["Sensor.broad","broad"],["Sensor.limited","limited"],["status","sync"],["deliver","managed"]]){
  generate(file,member,"decimal","ts",join(dir,name+".d.ts"));
  generate(file,member,"decimal","python",join(dir,name+".pyi"));
 }
 const code=[
 'import type {Ctx as Broad} from "./broad";',
 'import type {Ctx as Limited} from "./limited";',
 'import type {Ctx as Sync} from "./sync";',
 'import type {Ctx as Managed} from "./managed";',
 'declare const broad:Broad, limited:Limited, sync:Sync, managed:Managed;',
 'async function verify(){',
 ' const page=await broad.data.read({read:"Station",select:["id"]});',
 ' const count:number=(await broad.data.aggregate("Sensor","total",{})).value;',
 ' await limited.data.read({read:"Sensor",select:["label"],offset:2,filter:[{field:"label",op:"like",value:"sample%"}]});',
 ' // @ts-expect-error resource is not granted',
 ' await limited.data.read({read:"Station",select:["id"]});',
 ' // @ts-expect-error sync cannot read',
 ' await sync.data.read({read:"Sensor",select:["id"]});',
 ' // @ts-expect-error sync cannot retry',
 ' sync.retryLater("later");',
 ' await managed.http.call("billing",{},"key");',
 ' await managed.files.put("reports",{name:"a",mediaType:"text/plain",base64:"YQ=="},"key");',
 ' await managed.events.publish("progress","key",{});',
 ' await managed.messages.publish("updates",{},"key");',
 ' const total:number=(await managed.data.aggregate("Sensor","total",{})).value;',
 ' const result:number=(await managed.jobs.run("status",{name:"a"},"key")).value;',
 ' // @ts-expect-error wrong capability name',
 ' await managed.http.call("private",{},"key");',
 ' // @ts-expect-error required replay key',
 ' await managed.messages.publish("updates",{});',
 ' // @ts-expect-error wrong nested input',
 ' await managed.jobs.run("status",{name:1},"key");',
 ' void [page,count,total,result];',
 '}',
 ].join("\n")+"\n";
 writeFileSync(join(dir,"scopes.ts"),code);success(tscType(dir,"scopes.ts"));
 const py=[
 'from broad import Ctx as Broad',
 'from limited import Ctx as Limited',
 'from sync import Ctx as Sync',
 'from managed import Ctx as Managed',
 'async def verify(broad: Broad, limited: Limited, sync: Sync, managed: Managed) -> int:',
 '    await broad.data.read({"read":"Station","select":["id"]})',
 '    await limited.data.read({"read":"Sensor","select":["label"],"offset":2,"filter":[{"field":"label","op":"like","value":"sample%"}]})',
 '    assert sync.job is None',
 '    await managed.http.call("billing",{},"key")',
 '    await managed.files.put("reports",{"name":"a","mediaType":"text/plain","base64":"YQ=="},"key")',
 '    await managed.events.publish("progress","key",{})',
 '    await managed.messages.publish("updates",{},"key")',
 '    return (await broad.data.aggregate("Sensor","total",{}))["value"] + (await managed.jobs.run("status",{"name":"a"},"key"))["value"]',
 ].join("\n")+"\n";
 writeFileSync(join(dir,"scopes.py"),py);success(mypyType(dir,"scopes.py"));
 const checked=pyrightType(dir,"scopes.py");if(checked)success(checked);
 const invalid=[
  'await limited.data.read({"read":"Station","select":["id"]})',
  'await sync.data.read({"read":"Sensor","select":["id"]})',
  'sync.retry_later("later")',
  'await managed.http.call("private",{},"key")',
  'await managed.messages.publish("updates",{})',
  'await managed.jobs.run("status",{"name":1},"key")',
 ];
 const prefix=py.split("\n").slice(0,5);
 writeFileSync(join(dir,"scope_bad.py"),[...prefix,...invalid.map(line=>"    "+line),"    return 0"].join("\n")+"\n");
 const failure=mypyType(dir,"scope_bad.py");assert.notEqual(failure.status,0,failure.stdout+failure.stderr);
 const want=invalid.map((_,i)=>prefix.length+i+1);
 const errors=[...new Set([...failure.stdout.matchAll(/scope_bad\.py:(\d+)(?::\d+)?: error:/g)].map(m=>Number(m[1])))].sort((a,b)=>a-b);
 assert.deepEqual(errors,want,failure.stdout);
 const pyrightFailure=pyrightType(dir,"scope_bad.py");if(pyrightFailure){
  assert.notEqual(pyrightFailure.status,0,pyrightFailure.stdout+pyrightFailure.stderr);
  const errs=[...new Set([...pyrightFailure.stdout.matchAll(/scope_bad\.py:(\d+):\d+ - error:/g)].map(m=>Number(m[1])))].sort((a,b)=>a-b);
  assert.deepEqual(errs,want,pyrightFailure.stdout);
 }
});
