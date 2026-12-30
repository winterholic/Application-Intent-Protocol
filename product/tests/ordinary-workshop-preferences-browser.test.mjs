// Neutral ordinary browser consumer: atomic preference reconciliation.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { readFileSync,readdirSync } from "node:fs";
import { createServer } from "node:http";
import { stripTypeScriptTypes } from "node:module";
import { join } from "node:path";
import { after,test } from "node:test";
import { cleanupTemp,root,startFixture } from "../test-support/service-fixture.mjs";
const definition=readFileSync(join(root,"product/tests/fixtures/ordinary-workshop-preferences/app.aip"),"utf8");
const sdk=join(root,"product/sdk");
const files=new Map(readdirSync(sdk,{recursive:true,encoding:"utf8"}).filter(n=>n.endsWith(".ts")).map(n=>["/sdk/"+n,join(sdk,n)]));
const html='<!doctype html><html lang="en"><head><meta charset="utf-8"><title>Workshop console</title></head><body><h1>Workshop console</h1><label>Name <input id="name"></label><fieldset><legend>Selected instruments</legend><div id="instruments"></div></fieldset><button id="save">Save preferences</button><p role="status">Loading</p><script type="module" src="/panel.js"></script></body></html>';
const panel=`
import {connect} from "/sdk/index.ts";
import {contract} from "/binding.ts";
const status=document.querySelector('[role=status]'), name=document.querySelector('#name'), list=document.querySelector('#instruments'), button=document.querySelector('#save');
let base,credential,shownOwner,epoch=0,key=0;
const fresh=()=>connect(base,credential,contract);
const query=(read,select)=>({read,select,sort:[{field:"id"}]});
async function snapshot(client){
  const [owner,selected]=await Promise.all([client.read(query("Operator",["id","consoleName"])),client.read(query("SelectedInstrument",["id","operator","instrument"]))]);
  if(owner.rows.length!==1)throw Error("No owner");
  return {owner:owner.rows[0],selected:selected.rows};
}
window.openConsole=async (b,t)=>{
  base=b;credential=t;epoch++;
  const client=fresh(), state=await snapshot(client), catalogue=await client.read(query("Instrument",["id","label"]));
  shownOwner=state.owner.id;name.value=state.owner.consoleName;list.replaceChildren();
  const old=new Set(state.selected.map(row=>String(row.instrument)));
  for(const instrument of catalogue.rows){
    const label=document.createElement("label"), checkbox=document.createElement("input");
    checkbox.type="checkbox";checkbox.value=String(instrument.id);checkbox.checked=old.has(checkbox.value);
    label.append(checkbox,document.createTextNode(instrument.label));list.append(label);
  }
  status.textContent="Ready";
};
// Only the fixture drives credential changes; this does not implement login.
window.setCredential=t=>{credential=t;epoch++};
button.addEventListener("click",async()=>{
  status.textContent="Saving";delete status.dataset.code;button.disabled=true;
  const initialEpoch=epoch, desired=new Set([...list.querySelectorAll("input:checked")].map(r=>r.value)), title=name.value;
  try{
    if(!credential)throw Object.assign(Error("No credential"),{code:"UI.NO_CREDENTIAL"});
    const client=fresh(), state=await snapshot(client);
    if(initialEpoch!==epoch||state.owner.id!==shownOwner)throw Object.assign(Error("Scope changed"),{code:"UI.SCOPE_CHANGED"});
    const current=new Set(state.selected.map(row=>String(row.instrument)));
    const id=s=>contract.idWire==="safe-number-v13"?Number(s):s;
    const atomic=[{apply:"Operator.configure",target:{ids:[state.owner.id]},values:{consoleName:title}},
      ...state.selected.filter(row=>!desired.has(String(row.instrument))).map(row=>({apply:"SelectedInstrument.drop",target:{ids:[row.id]}})),
      ...[...desired].filter(value=>!current.has(value)).map(value=>({create:"SelectedInstrument",values:{operator:state.owner.id,instrument:id(value)}}))];
    const result=await client.bundle({atomic},{key:"workshop-ui-"+(++key)});
    if(!result.ok)throw Object.assign(Error("Refused"),{code:result.code});
    if(initialEpoch!==epoch)throw Object.assign(Error("Scope changed"),{code:"UI.SCOPE_CHANGED"});
    status.textContent="Saved";status.dataset.code="OK";
  }catch(error){status.textContent="Not saved";status.dataset.code=error.code??"UI.UNAVAILABLE"}
  finally{button.disabled=false}
});
`;
const browser=`
import json,os,sys
from playwright.sync_api import sync_playwright
a=json.load(sys.stdin)
with sync_playwright() as p:
    b=p.chromium.launch(executable_path=os.environ.get("AIP_BROWSER_EXECUTABLE"),headless=True,args=["--no-sandbox"])
    context=b.new_context()
    page=context.new_page();errors=[]; writes=[];states=[]
    page.on("pageerror",lambda err: errors.append(str(err)))
    page.on("request",lambda r:writes.append(r.method) if r.url==a["base"]+"/apply" and r.method=="POST" else None)
    page.goto(a["origin"],wait_until="networkidle")
    page.wait_for_function("typeof window.openConsole === 'function'")
    page.evaluate("([base,token])=>window.openConsole(base,token)",[a["base"],a["tokens"]["first"]])
    assert page.locator("#name").input_value()=="North bench"
    assert page.locator("input:checked").evaluate_all("(items)=>items.map(e=>e.value)")==["10"]
    # Second legitimate client changes owned selection while browser contains a stale view.
    headers={"Authorization":"Bearer "+a["tokens"]["first"],"x-aip-contract":a["fingerprint"]}
    external=context.request.post(a["base"]+"/apply",headers=headers,data={"request":{"atomic":[{"create":"SelectedInstrument","values":{"operator":a["ids"]["one"],"instrument":a["ids"]["thirteen"]}}]},"key":"second-client"})
    assert external.json()["ok"] is True
    def save(want):
        pending=page.evaluate("()=>{document.querySelector('#save').click();return [document.querySelector('[role=status]').textContent,document.querySelector('#save').disabled]}")
        assert pending==["Saving",True],pending
        page.wait_for_function("document.querySelector('[role=status]').textContent !== 'Saving'")
        status=page.get_by_role("status").inner_text()
        assert status==want,status
        assert page.locator("#save").is_enabled()
        states.append([status,page.get_by_role("status").get_attribute("data-code")])
    page.locator("#name").fill("Precision bench")
    page.locator('input[value="10"]').uncheck();page.locator('input[value="11"]').check();page.locator('input[value="12"]').check()
    save("Saved")
    page.locator("#name").fill("Should roll back");page.locator('input[value="11"]').uncheck();page.locator('input[value="14"]').check()
    save("Not saved")
    assert len(writes)==2,writes
    page.evaluate("t=>window.setCredential(t)","invalid-synthetic-token")
    save("Not saved")
    assert len(writes)==2,writes
    page.evaluate("t=>window.setCredential(t)",a["tokens"]["other"])
    save("Not saved")
    assert len(writes)==2,writes
    page.evaluate("t=>window.setCredential(t)",None)
    # Missing credentials fail synchronously, separately from actual read refusal.
    page.locator("#save").click()
    assert page.get_by_role("status").inner_text()=="Not saved"
    assert len(writes)==2,writes
    states.append(["Not saved",page.get_by_role("status").get_attribute("data-code")])
    page.evaluate("([base,token])=>window.openConsole(base,token)",[a["base"],a["tokens"]["first"]])
    assert page.locator("#name").input_value()=="Precision bench"
    assert page.locator("input:checked").evaluate_all("(items)=>items.map(e=>e.value)")==["11","12"]
    page.evaluate("([base,token])=>window.openConsole(base,token)",[a["base"],a["tokens"]["other"]])
    assert page.locator("#name").input_value()=="South bench"
    assert page.locator("input:checked").evaluate_all("(items)=>items.map(e=>e.value)")==["13"]
    context.close();b.close()
print(json.dumps({"states":states,"writes":len(writes),"errors":errors}))
`;
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("workshop browser atomic preference reconciliation ("+wire+")",{timeout:120000},async()=>{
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
    const seed="INSERT INTO ${S}.operator(id,console_name) VALUES(1,'North bench'),(2,'South bench'); INSERT INTO ${S}.instrument(id,label,available) VALUES(10,'Gauge',true),(11,'Clamp',true),(12,'Probe',true),(13,'Micrometer',true),(14,'Balance',false); INSERT INTO ${S}.selected_instrument(id,operator_id,instrument_id) VALUES(100,1,10),(101,2,13)";
    f=await startFixture({definition,seed,wire,actors:{first:1,other:2},sdkImport:"/sdk/index.ts",config:{allowed_origins:[origin]}});
    const id=n=>wire==="decimal"?String(n):n;
    const child=spawn(process.env.AIP_BROWSER_PYTHON??"python3",["-c",browser],{stdio:["pipe","pipe","pipe"]});
    child.stdin.end(JSON.stringify({origin,base:f.base,tokens:f.tokens,fingerprint:f.fingerprint,ids:{one:id(1),thirteen:id(13)}}));
    let stdout="",stderr="";
    child.stdout.on("data",b=>stdout+=b);child.stderr.on("data",b=>stderr+=b);
    const timer=setTimeout(()=>child.kill(),90000);
    try{await new Promise((resolve,reject)=>{child.on("error",reject);child.on("close",code=>code===0?resolve():reject(Error("Browser process failed: "+stderr)))})}
    finally{clearTimeout(timer)}
    assert.deepEqual(JSON.parse(stdout),{states:[["Saved","OK"],["Not saved","WIRE.FORBIDDEN"],["Not saved","WIRE.UNAUTHENTICATED"],["Not saved","UI.SCOPE_CHANGED"],["Not saved","UI.NO_CREDENTIAL"]],writes:2,errors:[]});
    assert.equal(f.sql("SELECT json_agg(json_build_array(id::text,console_name) ORDER BY id)::text FROM ${S}.operator"),'[["1", "Precision bench"], ["2", "South bench"]]');
    assert.deepEqual(JSON.parse(f.sql("SELECT json_agg(json_build_array(operator_id::text,instrument_id::text) ORDER BY operator_id,instrument_id) FROM ${S}.selected_instrument")),[["1","11"],["1","12"],["2","13"]]);
  }finally{
    if(f)await f.stop();
    await new Promise(resolve=>server.close(resolve));
  }
});

