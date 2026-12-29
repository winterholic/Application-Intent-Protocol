// Real HTTP loopback of the existing v2 compatibility SDK catalog contract, not a live AIP service.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { once } from "node:events";
import { createServer } from "node:http";
import { join, resolve } from "node:path";
import { promisify } from "node:util";
import { test } from "node:test";
import { connectCompatibility } from "../sdk/index.ts";

const exec = promisify(execFile);
const root = resolve(import.meta.dirname,"../..");
const fp = "a".repeat(64), peer = "b".repeat(64), digest = "c".repeat(64);
const token = "compatibility-fixture-token";
const declared = {
  lookup: {lifetime:"sync",effect:"none",input:{},output:{}},
  packJob: {lifetime:"durable",effect:"none",input:{},output:{}},
  shipJob: {lifetime:"durable",effect:"none",input:{},output:{}},
};
const selection = {serverFingerprint:peer,serverFactsDigest:digest,
  operations:["lookup"],resourceReads:["Parcel","Depot"],writes:["Parcel.confirm","Parcel.cancel"],jobs:["packJob","shipJob"]};
const keys = ["resourceReads","writes","jobs"];
const variants = ["duplicate","extra-duplicate","non-string","missing","not-array"];
const cases = [{name:"reordered",valid:true},{name:"empty-approved",valid:true}];
for(const key of keys) for(const variant of variants) cases.push({name:`${key}-${variant}`,key,variant,valid:false});

function catalog(scenario,wire,selected){
  const lists = Object.fromEntries(keys.map(key=>[key,[...(selected[key]??[])].reverse()]));
  if(scenario.key){
    const {key,variant}=scenario;
    const [one,two]=lists[key];
    if(variant==="duplicate") lists[key]=[one,one];
    if(variant==="extra-duplicate") lists[key]=[one,two,one];
    if(variant==="non-string") lists[key]=[one,{name:two}];
    if(variant==="missing") lists[key]=[one];
    if(variant==="not-array") lists[key]=null;
  }
  return {ok:true,contractFingerprint:fp,idWire:wire,
    compatibility:{version:"aip-operation-compatibility/2",serverFingerprint:peer,serverFactsDigest:digest},
    operations:Object.fromEntries([...selected.operations,...selected.jobs].map(name=>[name,declared[name]])),...lists};
}

function selectedFor(scenario){
  return scenario.name==="empty-approved"?{...selection,writes:[],jobs:[]}:selection;
}

test("v2 compatibility catalog is exactly the approved unique name set across both SDKs and wires",async()=>{
  const requests = new Map();
  const server = createServer(async(req,res)=>{
    try{
      const chunks=[];for await(const c of req)chunks.push(c);
      const body=JSON.parse(Buffer.concat(chunks).toString());
      const [_,language,wireCode,indexText,route]=req.url.split("/");
      const wire=wireCode==="decimal"?"decimal-string-v13":"safe-number-v13";
      const index=Number(indexText),scenario=cases[index],selected=selectedFor(scenario);
      const id=`catalog-${wireCode}-${index}`;
      const key=`${language}/${wireCode}/${index}`;
      const records=requests.get(key)??[];
      records.push({route,body,contract:req.headers["x-aip-contract"],authorization:req.headers.authorization});
      requests.set(key,records);
      res.setHeader("content-type","application/json");
      res.setHeader("x-request-id",id);
      const reply=catalog(scenario,wire,selected);
      if(route==="read") Object.assign(reply,{rows:[]});
      res.end(JSON.stringify(reply));
    }catch{res.statusCode=500;res.end("{}");}
  });
  server.listen(0,"127.0.0.1"); await once(server,"listening");
  const base=`http://127.0.0.1:${server.address().port}`;
  const output=[];
  const python = `
import json,sys
from aip_sdk import connect_compatibility,AipError
info=json.load(sys.stdin)
out=[]
for wire_code,wire in info["wires"]:
 for i,case in enumerate(info["cases"]):
  selected=info["selection"]
  if case["name"]=="empty-approved": selected={**selected,"writes":[],"jobs":[]}
  c=connect_compatibility(f'{info["base"]}/py/{wire_code}/{i}',info["token"],info["fp"],wire,info["declared"],
    server_fingerprint=info["peer"],server_facts_digest=info["digest"],operations=selected["operations"],
    resource_reads=selected["resourceReads"],writes=selected["writes"],jobs=selected["jobs"])
  try:
   r=c.read({"read":"Parcel","select":["id"]})
   out.append({"ok":r["ok"]})
  except AipError as e: out.append({"code":e.code,"requestId":e.request_id})
  except Exception as e: out.append({"unexpectedType":type(e).__name__})
print(json.dumps(out))
`;
  const wires=[["decimal","decimal-string-v13"],["safe","safe-number-v13"]];
  try{
    for(const [wireCode,wire] of wires)for(let i=0;i<cases.length;i++){
      const scenario=cases[i];
      const c=connectCompatibility(`${base}/ts/${wireCode}/${i}`,token,{fingerprint:fp,idWire:wire,operations:declared},selectedFor(scenario));
      try{const r=await c.read({read:"Parcel",select:["id"]});output.push({ok:r.ok});}
      catch(e){output.push({code:e.code,requestId:e.requestId, ...(e.code?{}:{unexpectedType:e.name})});}
    }
    // execFile cannot pass stdin, so keep the controlled fixture as one JSON argument through Python's explicit parser.
    const script=python.replace("info=json.load(sys.stdin)","info=json.loads(sys.argv[1])");
    const r=await exec("python3",["-c",script,JSON.stringify({base,token,fp,peer,digest,declared,selection,cases,wires})],{
      cwd:root,env:{...process.env,PYTHONPATH:join(root,"product/python"),PYTHONDONTWRITEBYTECODE:"1"},timeout:30_000,maxBuffer:1024*1024
    });
    const py=JSON.parse(r.stdout);
    const expected=wires.flatMap(([wireCode])=>cases.map((scenario,i)=>scenario.valid?{ok:true}:{code:"WIRE.CONTRACT_MISMATCH",requestId:`catalog-${wireCode}-${i}`}));
    // Keep failures observable independently; report concrete differences rather than mask one language with the other.
    const differences=[];
    for(const [language,actual] of [["ts",output],["py",py]]){
      for(let i=0;i<expected.length;i++){
        if(JSON.stringify(actual[i])!==JSON.stringify(expected[i]))differences.push({language,i,scenario:cases[i%cases.length].name,actual:actual[i],expected:expected[i]});
      }
    }
    for(const language of ["ts","py"])for(const [wireCode] of wires)for(let i=0;i<cases.length;i++){
      const actual=requests.get(`${language}/${wireCode}/${i}`);
      const want=cases[i].valid?["capabilities","read"]:["capabilities"];
      if(JSON.stringify(actual?.map(x=>x.route))!==JSON.stringify(want))differences.push({language,wireCode,i,routes:actual?.map(x=>x.route),expected:want});
      assert.ok(actual?.every(x=>x.contract===fp&&x.authorization===`Bearer ${token}`));
      assert.deepEqual(actual[0].body,{compatibility:"aip-operation-compatibility/2"});
      if(cases[i].valid)assert.deepEqual(actual[1].body,{query:{read:"Parcel",select:["id"]}});
    }
    assert.deepEqual(differences,[]);
  }finally{server.close();await once(server,"close");}
});
