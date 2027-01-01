import {run,require} from "../draft-core.mjs";
import {domain} from "./reference.mjs";
const op=(request_id,kind,fields)=>({request_id,kind,...fields});
const submit=(id,update_id,payload)=>op(id,"submit",{update_id,payload});
const old=(resource_id,quantity)=>({resource_id,quantity});
const mapped=(seed_code,available_units)=>({seed_code,available_units});
const deliver=(id,update_id,outcome="success")=>op(id,"deliver",{update_id,outcome});
const read=(id,update_id)=>op(id,"read",{update_id});
const stock=(id,resource_id)=>op(id,"stock",{resource_id});
const config=(id,provider)=>op(id,"configure",{provider});
export const example={schema_version:1,cases:[
 {case_id:"receipt",phase:"initial",operations:[submit("submit","u",old("seed",12)),stock("before","seed"),deliver("deliver","u"),read("read","u"),submit("replay","u",old("seed",12)),deliver("again","u"),submit("conflict","u",old("seed",13)),stock("after","seed"),config("unsupported","south")]},
 {case_id:"mapping",phase:"change1",operations:[submit("wrong","u",old("seed",12)),submit("submit","u",mapped("seed",12)),deliver("deliver","u"),submit("next","v",mapped("seed",7)),deliver("nextdelivery","v"),read("first","u"),read("second","v"),stock("stock","seed"),submit("other","w",mapped("other",3)),stock("after","seed")]},
 {case_id:"retry",phase:"change2",operations:[config("switch","south"),submit("submit","u",mapped("seed",10)),deliver("delay","u","temporary_unavailable"),read("pending","u"),stock("before","seed"),config("switchback","north"),submit("other","v",mapped("seed",8)),deliver("otherdone","v"),deliver("retry","u"),read("read","u"),deliver("again","u"),submit("replay","u",mapped("seed",10)),stock("after","seed"),read("missing","z")]}
]};
export function controls(){
 const result=run(example,domain);let checks=0;
 const eq=(a,b)=>{require(JSON.stringify(a)===JSON.stringify(b),"S10 control mismatch: "+JSON.stringify([a,b]));checks++;};
 const rows=phase=>Object.fromEntries(result.cases.find(c=>c.phase===phase&&c.mode==="integration").observations.map(r=>[r.request_id,r]));
 const a=rows("initial"),b=rows("change1"),c=rows("change2");
 eq(a.submit.data.state,"PENDING");eq(a.deliver.data.state,"DELIVERED");eq(a.read.data.receipt_id,"north-u");eq(a.before.data,a.after.data);eq(a.after.data.applied_count,1);eq(a.replay.code,"REPLAYED");eq(a.again.data.attempts.length,1);eq(a.conflict.code,"CONFLICT");eq(a.unsupported.code,"UNSUPPORTED");
 eq(b.wrong.code,"CONFLICT");eq(b.first.data.resource_id,b.second.data.resource_id);eq(b.first.data.quantity,12);eq(b.second.data.quantity,7);eq(b.stock.data,{resource_id:"seed",quantity:7,applied_count:2});eq(b.stock.data,b.after.data);
 eq(c.delay.data.state,"DELAYED");eq(c.pending.data.receipt_id,null);eq(c.before.data.applied_count,1);eq(c.otherdone.data.provider,"north");eq(c.retry.data.provider,"south");eq(c.retry.data.receipt_id,"south-u");eq(c.read.data.attempts,[{attempt:1,provider:"south",outcome:"temporary_unavailable"},{attempt:2,provider:"south",outcome:"success"}]);eq(c.again.data,c.read.data);eq(c.replay.code,"REPLAYED");eq(c.after.data,{resource_id:"seed",quantity:8,applied_count:2});eq(c.missing.http_status,404);eq(c.delay.http_status,null);
 for(const phase of ["initial","change1","change2"]){const n=result.cases.find(c=>c.phase===phase&&c.mode==="native"),i=result.cases.find(c=>c.phase===phase&&c.mode==="integration");eq(n.observations,i.observations.map(r=>({...r,http_status:null}))); }
 for(const payload of [mapped("seed",-1),mapped("seed",1.2),{seed_code:"seed",available_units:2,quantity:2}]){let rejected=false;try{run({schema_version:1,cases:[{case_id:"bad",phase:"change2",operations:[submit("bad","u",payload)]}]},domain)}catch{rejected=true}eq(rejected,true);}
 return {checks,cases:result.cases.length,observations:result.cases.reduce((n,c)=>n+c.observations.length,0)};
}
