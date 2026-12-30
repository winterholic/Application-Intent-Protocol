// Independent browser/native service scenario; no imported application UI.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { readFileSync, readdirSync } from "node:fs";
import { createServer } from "node:http";
import { stripTypeScriptTypes } from "node:module";
import { join } from "node:path";
import { after, test } from "node:test";
import { cleanupTemp, root, startFixture } from "../test-support/service-fixture.mjs";
const definition=readFileSync(join(root,"product/tests/fixtures/ordinary-report-utc-boundary/app.aip"),"utf8");
const sdk=join(root,"product/sdk");
const files=new Map(readdirSync(sdk,{recursive:true,encoding:"utf8"}).filter(n=>n.endsWith(".ts")).map(n=>["/sdk/"+n,join(sdk,n)]));
const html='<!doctype html><html lang="en"><head><meta charset="utf-8"><title>Observation calendar</title></head><body><h1>Observation calendar</h1><p role="status">Loading</p><table><caption>Observed counts (UTC)</caption><thead><tr><th scope="col">Date</th><th scope="col">Records</th></tr></thead><tbody></tbody></table><script type="module" src="/panel.js"></script></body></html>';
const panel=`
import {connect} from "/sdk/index.ts";
import {contract} from "/binding.ts";
const status=document.querySelector('[role=status]'), body=document.querySelector('tbody');
const windows={DayReading:["2026-12-31","2027-01-01","2027-01-02","2027-01-03"],WeekReading:["2026-12-21","2026-12-28","2027-01-04"],MonthReading:["2026-12-01","2027-01-01","2027-02-01"]};
window.showCalendar=async (base,token,resource)=>{
  body.replaceChildren();status.textContent="Loading";
  try{
    const result=await connect(base,token,contract).report(resource);
    const byDay=new Map();
    for(const row of result.rows)
      if(row.group0==="Observation"&&row.group1!==null)byDay.set(row.group1,(byDay.get(row.group1)||0)+row.count);
    for(const date of windows[resource]){
      const tr=document.createElement("tr"), th=document.createElement("th"), td=document.createElement("td");
      th.scope="row";th.textContent=date;td.textContent=String(byDay.get(date)??0);
      tr.append(th,td);body.append(tr);
    }
    status.textContent=result.rows.length===0?"No observations":"Loaded";
  }catch{status.textContent="Report unavailable";body.replaceChildren()}
};
`;
const browser=`
import json,os,sys
from playwright.sync_api import sync_playwright
from tools.browser_receipts import BrowserReceiptPolicy,request_record,check_browser_receipt
args=json.load(sys.stdin)
zones=["Pacific/Honolulu","Pacific/Kiritimati"]
resources=["DayReading","WeekReading","MonthReading"]
actors=["first","other","empty","anonymous","refused"]
policy=BrowserReceiptPolicy(frozenset((args["base"],)),frozenset((zone,resource+":"+actor) for zone in zones for resource in resources for actor in actors),frozenset(("/read",)))
with sync_playwright() as p:
    browser=p.chromium.launch(executable_path=os.environ.get("AIP_BROWSER_EXECUTABLE"),headless=True,args=["--no-sandbox"])
    outputs=[]; net=[]; errors=[]
    for zone in zones:
        context=browser.new_context(timezone_id=zone)
        page=context.new_page()
        page.on("pageerror",lambda e:errors.append(str(e)))
        page.on("response",lambda r:net.append(request_record(policy,r.request.method,r.url,r.status)) if r.url==args["base"]+"/read" else None)
        page.goto(args["origin"],wait_until="networkidle")
        page.wait_for_function("typeof window.showCalendar === 'function'")
        for resource in resources:
            for actor in actors:
                loading=page.evaluate("([base,token,resource]) => { window.showCalendar(base,token,resource); return [document.querySelector('[role=status]').textContent, document.querySelector('tbody').children.length] }",[args["base"],("invalid-synthetic-token" if actor=="refused" else args["tokens"].get(actor)),resource])
                assert loading==["Loading",0],loading
                page.wait_for_function("document.querySelector('[role=status]').textContent !== 'Loading'")
                values=page.locator("tbody tr").evaluate_all("(rows)=>rows.map(r=>[r.cells[0].textContent,r.cells[1].textContent])")
                outputs.append({"zone":zone,"resource":resource,"actor":actor,"status":page.get_by_role("status").inner_text(),"rows":values})
        context.close()
    browser.close()
receipt={"scope":"owned-local-browser-pilot","complete":False,"provider_executed":False,"runtime_certified":False,"cases":[{"actor":row["zone"],"label":row["resource"]+":"+row["actor"],"result":"pass"} for row in outputs],"network":net,"page_errors":errors}
assert check_browser_receipt(policy,receipt)==[]
print(json.dumps({"outputs":outputs,"net":net,"errors":errors}))
`;
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("browser observes independent UTC calendar ("+wire+")",{timeout:120000},async()=>{
  let f;
  const server=createServer((req,res)=>{
    try{
      let content,type="text/javascript; charset=utf-8";
      if(req.method!=="GET"){res.writeHead(405);return res.end()}
      if(req.url==="/"){content=html;type="text/html; charset=utf-8"}
      else if(req.url==="/panel.js")content=panel;
      else if(req.url==="/binding.ts"&&f)content=stripTypeScriptTypes(readFileSync(join(f.dir,"binding.ts"),"utf8"),{mode:"transform"});
      else if(files.has(req.url))content=stripTypeScriptTypes(readFileSync(files.get(req.url),"utf8"),{mode:"transform"});
      else{res.writeHead(404);return res.end()}
      res.writeHead(200,{"content-type":type});res.end(content);
    }catch{res.writeHead(500);res.end("Module unavailable")}
  });
  await new Promise(resolve=>server.listen(0,"127.0.0.1",resolve));
  const origin="http://127.0.0.1:"+server.address().port;
  try{
    f=await startFixture({definition,wire,seed:"INSERT INTO ${S}.recorder(id) VALUES (1),(2),(3)",actors:{first:1,other:2,empty:3},sdkImport:"/sdk/index.ts",config:{allowed_origins:[origin]}});
    const id=n=>wire==="decimal"?String(n):n;
    for(const resource of ["DayReading","WeekReading","MonthReading"])for(const [actor,owner,occurred,index]of [
      ["first",1,"2026-12-31T20:00:00+00:00",1],["first",1,"2026-12-31T23:30:00-02:00",2],
      ["first",1,"2027-01-01T04:30:00+01:00",3],["first",1,"2027-01-03T00:30:00+00:00",4],
      ["other",2,"2027-01-02T03:00:00+00:00",5],["other",2,"2027-01-02T09:30:00+00:00",6],
    ]){
      const reply=await f.post("/apply",{request:{atomic:[{create:resource,values:{owner:id(owner),category:"Observation",occurred,amount:"1.00"}}]},key:"observation-"+resource+"-"+index},{token:actor});
      assert.equal(reply.body.ok,true,JSON.stringify(reply.body));
    }
    const oracle=JSON.parse(f.sql("SELECT json_agg(json_build_array(owner_id::text,utc_day::text,records) ORDER BY owner_id,utc_day) FROM (SELECT owner_id,(occurred AT TIME ZONE 'UTC')::date utc_day,count(*) records FROM ${S}.day_reading GROUP BY owner_id,utc_day) dates"));
    assert.deepEqual(oracle,[["1","2026-12-31",1],["1","2027-01-01",2],["1","2027-01-03",1],["2","2027-01-02",2]]);
    for(const [table,interval,want]of [["week_reading","week",[["1","2026-12-28",4],["2","2026-12-28",2]]],["month_reading","month",[["1","2026-12-01",1],["1","2027-01-01",3],["2","2027-01-01",2]]]]){
      const actual=JSON.parse(f.sql("SELECT json_agg(json_build_array(owner_id::text,utc_bucket::text,records) ORDER BY owner_id,utc_bucket) FROM (SELECT owner_id,date_trunc('"+interval+"',occurred AT TIME ZONE 'UTC')::date utc_bucket,count(*) records FROM ${S}."+table+" GROUP BY owner_id,utc_bucket) buckets"));
      assert.deepEqual(actual,want);
    }
    // Fixture-local credentials are delivered only over child stdin.
    const rawRefused=await f.post("/read",{query:{read:"DayReading",report:true}},{token:"invalid-synthetic-token"});
    assert.equal(rawRefused.body.ok,false);
    const child=spawn(process.env.AIP_BROWSER_PYTHON??"python3",["-c",browser],{stdio:["pipe","pipe","pipe"]});
    child.stdin.end(JSON.stringify({origin,base:f.base,tokens:f.tokens}));
    let stdout="",stderr="";
    child.stdout.on("data",b=>stdout+=b);child.stderr.on("data",b=>stderr+=b);
    const timer=setTimeout(()=>child.kill(),90000);
    try{await new Promise((resolve,reject)=>{child.on("error",reject); child.on("close",code=>code===0?resolve():reject(Error("Browser process failed: "+stderr)))})}
    finally{clearTimeout(timer)}
    const observed=JSON.parse(stdout);
    const expected=[],windows=[["DayReading",["2026-12-31","2027-01-01","2027-01-02","2027-01-03"],[1,2,0,1],[0,0,2,0]],["WeekReading",["2026-12-21","2026-12-28","2027-01-04"],[0,4,0],[0,2,0]],["MonthReading",["2026-12-01","2027-01-01","2027-02-01"],[1,3,0],[0,2,0]]];
    for(const zone of ["Pacific/Honolulu","Pacific/Kiritimati"])for(const [resource,dates,first,other]of windows)
      for(const actor of ["first","other","empty","anonymous","refused"]){
        const counts=actor==="first"?first:actor==="other"?other:dates.map(()=>0);
        expected.push({zone,resource,actor,status:actor==="refused"?"Report unavailable":["empty","anonymous"].includes(actor)?"No observations":"Loaded",rows:actor==="refused"?[]:dates.map((d,i)=>[d,String(counts[i])])});
      }
    assert.deepEqual(observed.outputs,expected);assert.deepEqual(observed.errors,[]);
    assert.equal(observed.net.filter(item=>item.method==="POST"&&item.status===200).length,24);
  }finally{
    if(f)await f.stop();
    await new Promise(resolve=>server.close(resolve));
  }
});

