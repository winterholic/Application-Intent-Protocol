// Independent browser list envelope; real generated SDK and direct native
// service HTTP. No app-specific UI, gateway, worker, or mock query response.
import assert from "node:assert/strict";
import {spawn} from "node:child_process";
import {readFileSync,readdirSync} from "node:fs";
import {createServer} from "node:http";
import {stripTypeScriptTypes} from "node:module";
import {join} from "node:path";
import {after,test} from "node:test";
import {cleanupTemp,root,startFixture} from "../test-support/service-fixture.mjs";
const definition=readFileSync(new URL("./fixtures/ordinary-intake-review-console/app.aip",import.meta.url),"utf8");
const sdk=join(root,"product/sdk");
const files=new Map(readdirSync(sdk,{recursive:true,encoding:"utf8"}).filter(n=>n.endsWith(".ts")).map(n=>["/sdk/"+n,join(sdk,n)]));
const html=`<!doctype html><html lang="en"><head><meta charset="utf-8"><title>Calibration intake review</title><style>body{font:16px system-ui;max-width:62rem;margin:3rem auto;padding:0 1rem;color:#21343c;background:#f4f3eb}h1{font-weight:500}form{display:flex;gap:1rem;flex-wrap:wrap;background:#e1e7d9;padding:1rem;border:1px solid #819281}label{display:grid}button{align-self:end}table{border-collapse:collapse;width:100%;margin-top:1rem}th,td{text-align:left;padding:.45rem;border-bottom:1px solid #bcc6b9}caption{text-align:left;font-weight:600}p[role=status]{min-height:1.4rem}</style></head><body><h1>Calibration intake review</h1><form><label>Phase<select id="phase"><option value="">Any phase</option><option value="WAITING">Waiting</option><option value="RESOLVED">Resolved</option></select></label><label>Find summary<input id="term"></label><label>Station ID<input id="station"></label><label>Page<input id="page" value="1"></label><label>Page size<input id="size" value="2"></label><button>Load records</button></form><p role="status">Idle</p><output id="pageInfo"></output><table><caption>Intake</caption><thead><tr><th>ID</th><th>Summary</th><th>Phase</th><th>Received UTC</th><th>Station ID</th><th>Station label</th></tr></thead><tbody></tbody></table><script type="module" src="/review.js"></script></body></html>`;
const panel=`
import {connect} from "/sdk/index.ts";
import {contract} from "/binding.ts";
const el=id=>document.getElementById(id),form=document.querySelector("form"),status=document.querySelector('[role=status]'),body=document.querySelector("tbody"),button=form.querySelector("button");
let base,token;
window.setReviewSession=(b,t)=>{base=b;token=t};
const fail=(code)=>Object.assign(Error("Review unavailable"),{code});
const numeric=(text)=>/^[1-9][0-9]*$/.test(text)&&Number.isSafeInteger(Number(text))?Number(text):NaN;
form.addEventListener("submit",async event=>{
 event.preventDefault();body.replaceChildren();el("pageInfo").textContent="";status.textContent="Loading";delete status.dataset.code;button.disabled=true;
 try{
  const page=numeric(el("page").value),size=numeric(el("size").value),offset=(page-1)*size;
  if(!Number.isSafeInteger(offset)||page<1||size<1||size>4||offset>12)throw fail("UI.BAD_PAGE");
  const phase=el("phase").value,term=el("term").value,station=el("station").value;
  const filter=[];
  if(phase)filter.push({field:"phase",op:"eq",value:phase});
  if(term)filter.push({field:"summary",op:"contains",value:term});
  if(station){
   const n=numeric(station);if(!Number.isSafeInteger(n))throw fail("UI.BAD_FILTER");
   filter.push({field:"station",op:"eq",value:contract.idWire==="safe-number-v13"?n:station});
  }
  const client=connect(base,token,contract);
  // Do not derive totals by retrieving all rows: the native aggregate and
  // native page intentionally share the exact caller filter.
  const total=await client.aggregate({aggregate:"Intake.total",filter});
  const reply=await client.read({read:"Intake",select:["id","station","summary","phase","received"],filter,sort:[{field:"received",dir:"desc"},{field:"id",dir:"asc"}],offset,limit:size});
  const ids=[...new Set(reply.rows.map(row=>row.station))];
  const stations=ids.length?(await client.read({read:"Station",select:["id","label"],filter:[{field:"id",op:"in",value:ids}]})).rows:[];
  const labels=new Map(stations.map(row=>[row.id,row.label]));
  if(typeof total!=="number"||!Number.isSafeInteger(total)||total<0)throw fail("UI.BAD_TOTAL");
  for(const row of reply.rows){
   const tr=document.createElement("tr");
   for(const value of [row.id,row.summary,row.phase,new Date(row.received).toISOString(),row.station,labels.get(row.station)??"Unavailable"]){const cell=document.createElement("td");cell.textContent=String(value);tr.append(cell)}
   body.append(tr);
  }
  el("pageInfo").textContent=JSON.stringify({total,page,size,has_next:offset+size<total});
  status.textContent="Ready";status.dataset.code="OK";
 }catch(error){body.replaceChildren();el("pageInfo").textContent="";status.textContent="Unavailable";status.dataset.code=error.code??"UI.UNAVAILABLE"}
 finally{button.disabled=false}
});
`;
const browser=`
import json,os,sys
from playwright.sync_api import sync_playwright
a=json.load(sys.stdin)
with sync_playwright() as p:
    b=p.chromium.launch(executable_path=os.environ.get("AIP_BROWSER_EXECUTABLE"),headless=True,args=["--no-sandbox"])
    context=b.new_context(timezone_id="Pacific/Kiritimati")
    page=context.new_page();errors=[]; reads=[];net=[];results=[]
    page.on("pageerror",lambda err: errors.append(str(err)))
    def on_request(r):
        if not r.url.startswith(a["base"]+"/"):return
        net.append([r.method,r.url[len(a["base"]):].split("?")[0]])
        if r.url==a["base"]+"/read" and r.method=="POST":reads.append(r.post_data_json["query"])
    page.on("request",on_request)
    page.goto(a["origin"],wait_until="networkidle")
    page.wait_for_function("typeof window.setReviewSession === 'function'")
    for c in a["cases"]:
        page.evaluate("([base,token])=>window.setReviewSession(base,token)",[a["base"],a["tokens"].get(c["who"],"invalid-synthetic-token")])
        page.locator("#phase").select_option(c["phase"])
        for name in ("term","station","page","size"):page.locator("#"+name).fill(str(c[name]))
        before_net=len(net);before_read=len(reads)
        # Observe immediate DOM after the real action; failed validation may
        # finish synchronously before the first asynchronous request.
        immediate=page.evaluate("()=>{document.querySelector('button').click();return [document.querySelector('[role=status]').textContent,document.querySelectorAll('tbody tr').length,document.querySelector('button').disabled]}")
        if c["valid"]:assert immediate==["Loading",0,True],immediate
        else:assert immediate==["Unavailable",0,False],immediate
        page.wait_for_function("document.querySelector('[role=status]').textContent !== 'Loading'")
        status=page.locator('p[role=status]');info=page.locator("#pageInfo").inner_text()
        rows=page.locator("tbody tr").evaluate_all("(rows)=>rows.map(row=>[...row.cells].map(cell=>cell.textContent))")
        captured=reads[before_read:]
        if not c["valid"]:assert len(net)==before_net and captured==[],net[before_net:]
        results.append({"name":c["name"],"status":status.inner_text(),"code":status.get_attribute("data-code"),"page":json.loads(info) if info else None,"rows":rows,"queries":captured,"network":net[before_net:]})
    assert all(method!="POST" or path in ("/read","/session") for method,path in net),net
    assert page.locator("button").is_enabled()
    context.close();b.close()
print(json.dumps({"results":results,"errors":errors}))
`;
const cases=[
 {name:"first page",who:"one",phase:"WAITING",term:"Ceramic",station:"",page:1,size:2,valid:true},
 {name:"last page",who:"one",phase:"WAITING",term:"Ceramic",station:"",page:2,size:2,valid:true},
 {name:"station filter",who:"one",phase:"WAITING",term:"Ceramic",station:"11",page:1,size:2,valid:true},
 {name:"resolved",who:"one",phase:"RESOLVED",term:"Ceramic",station:"",page:1,size:2,valid:true},
 {name:"empty legitimate",who:"one",phase:"WAITING",term:"Absent",station:"",page:1,size:2,valid:true},
 {name:"other reviewer",who:"two",phase:"WAITING",term:"Ceramic",station:"",page:1,size:2,valid:true},
 {name:"unavailable own station",who:"one",phase:"WAITING",term:"Glass",station:"",page:1,size:2,valid:true},
 ...[["zero page",0,2],["negative page",-1,2],["fractional page",1.5,2],["zero size",1,0],["large size",1,5],["offset bound",8,2]].map(([name,page,size])=>({name,who:"one",phase:"WAITING",term:"Ceramic",station:"",page,size,valid:false})),
 {name:"bad station",who:"one",phase:"WAITING",term:"Ceramic",station:"x",page:1,size:2,valid:false},
 {name:"inactive reviewer",who:"disabled",phase:"WAITING",term:"Ceramic",station:"",page:1,size:2,valid:true,error:"WIRE.ACCESS_DENIED"},
 {name:"invalid token",who:"invalid",phase:"WAITING",term:"Ceramic",station:"",page:1,size:2,valid:true,error:"WIRE.UNAUTHENTICATED"}
];
const seed=[
 "INSERT INTO ${S}.inspector(id,enabled) VALUES(1,true),(2,true),(3,false)",
 "INSERT INTO ${S}.station(id,keeper_id,label,available) VALUES(11,1,'Optical bench',true),(12,2,'Private diffraction bench',true),(13,1,'Closed balance',false)",
 "INSERT INTO ${S}.intake(id,reviewer_id,station_id,summary,phase,received) VALUES(101,1,11,'Ceramic plate A','WAITING','2026-04-03T08:00:00Z'),(102,1,12,'Ceramic plate B','WAITING','2026-04-03T08:00:00Z'),(103,1,11,'Ceramic settled','RESOLVED','2026-04-05T08:00:00Z'),(104,1,11,'Ceramic plate C','WAITING','2026-04-01T08:00:00Z'),(105,1,13,'Glass sample','WAITING','2026-04-06T08:00:00Z'),(201,2,12,'Ceramic private','WAITING','2026-04-07T08:00:00Z'),(301,3,11,'Ceramic inactive','WAITING','2026-04-07T08:00:00Z')"
].join(";")+";";
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("ordinary intake browser filtered-total page "+wire,{timeout:120000},async()=>{
 let f;
 const server=createServer((req,res)=>{
  try{
   let content,type="text/javascript; charset=utf-8";
   if(req.method!=="GET"){res.writeHead(405);return res.end()}
   if(req.url==="/"){content=html;type="text/html; charset=utf-8"}
   else if(req.url==="/review.js")content=panel;
   else if(req.url==="/binding.ts"&&f)content=stripTypeScriptTypes(readFileSync(join(f.dir,"binding.ts"),"utf8"),{mode:"transform"});
   else if(files.has(req.url))content=stripTypeScriptTypes(readFileSync(files.get(req.url),"utf8"),{mode:"transform"});
   else{res.writeHead(404);return res.end()}
   res.writeHead(200,{"content-type":type});res.end(content);
  }catch{res.writeHead(500);res.end("Module unavailable")}
 });
 await new Promise(resolve=>server.listen(0,"127.0.0.1",resolve));
 const origin="http://127.0.0.1:"+server.address().port;
 try{
  f=await startFixture({definition,seed,wire,actors:{one:1,two:2,disabled:3},sdkImport:"/sdk/index.ts",config:{allowed_origins:[origin]}});
  const state=()=>f.sql("SELECT jsonb_build_array((SELECT jsonb_agg(to_jsonb(i) ORDER BY id) FROM ${S}.intake i),(SELECT jsonb_agg(to_jsonb(s) ORDER BY id) FROM ${S}.station s),(SELECT jsonb_agg(to_jsonb(i) ORDER BY id) FROM ${S}.inspector i))");
  const before=state();
  const child=spawn(process.env.AIP_BROWSER_PYTHON??"python3",["-c",browser],{stdio:["pipe","pipe","pipe"]});
  child.stdin.end(JSON.stringify({origin,base:f.base,tokens:f.tokens,cases}));
  let stdout="",stderr="";
  child.stdout.on("data",b=>stdout+=b);child.stderr.on("data",b=>stderr+=b);
  const timer=setTimeout(()=>child.kill(),90000);
  try{await new Promise((resolve,reject)=>{child.on("error",reject);child.on("close",code=>code===0?resolve():reject(Error("Browser process failed: "+stderr)))})}finally{clearTimeout(timer)}
  const result=JSON.parse(stdout);assert.deepEqual(result.errors,[]);assert.equal(result.results.length,cases.length);
  const id=n=>wire==="safe"?Number(n):String(n);
  const sqlOracle=c=>{
   const actor=c.who==="one"?1:2;
   // Inputs originate only from the bounded literal case table above, not browser supplied data.
   const term={"Ceramic":"'Ceramic'","Absent":"'Absent'","Glass":"'Glass'"}[c.term];assert.ok(term);
   const phase={WAITING:"'WAITING'",RESOLVED:"'RESOLVED'"}[c.phase];assert.ok(phase);
   const station=c.station===""?"":(c.station==="11"?" AND i.station_id=11":assert.fail("unexpected oracle station"));
   const where="i.reviewer_id="+actor+" AND i.phase="+phase+" AND strpos(i.summary,"+term+")>0"+station;
   const total=Number(f.sql("SELECT count(*) FROM ${S}.intake i WHERE "+where));
   const offset=(c.page-1)*c.size;
   const rows=JSON.parse(f.sql("SELECT coalesce(json_agg(json_build_array(id::text,summary,phase,received,station,label) ORDER BY received DESC,id),'[]') FROM (SELECT i.id,i.summary,i.phase,i.received,i.station_id::text station,CASE WHEN s.keeper_id="+actor+" AND s.available THEN s.label ELSE 'Unavailable' END label FROM ${S}.intake i JOIN ${S}.station s ON s.id=i.station_id WHERE "+where+" ORDER BY i.received DESC,i.id ASC LIMIT "+c.size+" OFFSET "+offset+") t"));
   return {page:{total,page:c.page,size:c.size,has_next:offset+c.size<total},rows:rows.map(r=>[r[0],r[1],r[2],new Date(r[3]).toISOString(),r[4],r[5]])};
  };
  for(const [index,c] of cases.entries()){
   const got=result.results[index];assert.equal(got.name,c.name);
   if(!c.valid||c.error){assert.deepEqual([got.status,got.code,got.page,got.rows],["Unavailable",c.error??(c.name==="bad station"?"UI.BAD_FILTER":"UI.BAD_PAGE"),null,[]],c.name);if(!c.valid)assert.deepEqual(got.queries,[]);else if(c.who==="disabled"){assert.equal(got.queries.length,1);assert.equal(got.queries[0].aggregate,"Intake.total")}else{assert.ok(got.network.some(([method,path])=>method==="POST"&&path==="/session"));assert.ok(got.queries.length<=1&&got.queries.every(q=>q.aggregate==="Intake.total"),JSON.stringify(got.queries))}continue}
   const expected=sqlOracle(c);assert.deepEqual([got.status,got.code],["Ready","OK"]);assert.deepEqual(got.page,expected.page,c.name);assert.deepEqual(got.rows,expected.rows,c.name);
   const filter=[{field:"phase",op:"eq",value:c.phase},{field:"summary",op:"contains",value:c.term},...(c.station?[{field:"station",op:"eq",value:id(c.station)}]:[])];
   assert.equal(got.queries.length,expected.rows.length?3:2,c.name);
   assert.deepEqual(got.queries[0],{aggregate:"Intake.total",input:{},filter});
   assert.deepEqual(got.queries[1],{read:"Intake",select:["id","station","summary","phase","received"],filter,sort:[{field:"received",dir:"desc"},{field:"id",dir:"asc"}],offset:(c.page-1)*c.size,limit:c.size});
   if(expected.rows.length)assert.deepEqual(got.queries[2],{read:"Station",select:["id","label"],filter:[{field:"id",op:"in",value:[...new Set(expected.rows.map(r=>id(r[4])))]}]});
  }
  assert.deepEqual(result.results[0].rows.map(r=>[r[0],r[4],r[5]]),[["101","11","Optical bench"],["102","12","Unavailable"]]);
  assert.deepEqual(result.results[1].rows.map(r=>r[0]),["104"]);
  assert.deepEqual(result.results[5].rows.map(r=>[r[0],r[5]]),[["201","Private diffraction bench"]]);
  assert.deepEqual(result.results[6].rows.map(r=>[r[0],r[4],r[5]]),[["105","13","Unavailable"]]);
  assert.equal(state(),before,"browser read-only operation must preserve every row");
  console.log(JSON.stringify({wire,cases:result.results.map(r=>[r.name,r.code,r.queries.length]),source:"direct native browser/SQL"}));
 }finally{if(f)await f.stop();await new Promise(resolve=>server.close(resolve))}
});
