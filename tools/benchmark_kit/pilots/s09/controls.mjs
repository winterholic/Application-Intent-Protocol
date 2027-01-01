import {run,require} from "../draft-core.mjs";
import {domain} from "./reference.mjs";
const op=(request_id,kind,fields)=>({request_id,kind,...fields});
const create=(id,draft_id,budget=4,prompt="Specimen audio")=>op(id,"create",{draft_id,prompt,budget});
const advance=(id,draft_id,steps)=>op(id,"advance",{draft_id,steps});
const action=(id,kind,draft_id)=>op(id,kind,{draft_id});
const config=(id,model)=>op(id,"configure",{model});
export const example={schema_version:1,cases:[
 {case_id:"stream",phase:"initial",operations:[create("create","d"),advance("first","d",2),action("partial","events","d"),advance("finish","d",9),action("final","events","d"),create("again","d"),action("cancel","cancel","d"),config("unsupported","detailed")]},
 {case_id:"models",phase:"change1",operations:[create("a","a"),config("switch","detailed"),create("b","b"),advance("finishA","a",10),advance("finishB","b",10),action("readA","events","a"),action("readB","events","b"),create("again","a"),create("conflict","a",4,"changed")]},
 {case_id:"cancel",phase:"change2",operations:[config("switch","detailed"),create("create","d",8),advance("partial","d",2),action("cancel","cancel","d"),advance("later","d",8),action("read","events","d"),action("again","cancel","d"),create("short","s",1),advance("exhaust","s",8),action("ended","cancel","s"),action("missing","read","missing")]}
]};
export function controls(){
 const result=run(example,domain);let checks=0;
 const eq=(a,b)=>{require(JSON.stringify(a)===JSON.stringify(b),"S09 control mismatch: "+JSON.stringify([a,b]));checks++;};
 const rows=phase=>Object.fromEntries(result.cases.find(c=>c.phase===phase&&c.mode==="integration").observations.map(r=>[r.request_id,r]));
 const a=rows("initial"),b=rows("change1"),c=rows("change2");
 eq(a.partial.data.events.map(e=>e.sequence),[1,2]);eq(a.final.data.events.map(e=>e.text).join(""),"Museum recording summary complete");eq(a.final.data.receipt.usage,{unit:"fixture_chunk",input_units:1,output_units:4});eq(a.final.data.receipt.state,"COMPLETED");eq(a.first.http_status,null);eq(a.again.code,"REPLAYED");eq(a.cancel.code,"UNSUPPORTED");eq(a.unsupported.code,"UNSUPPORTED");
 eq(b.readA.data.receipt.model,"concise");eq(b.readB.data.receipt.model,"detailed");eq(b.readA.data.receipt.state,"COMPLETED");eq(b.readB.data.receipt.state,"BUDGET_EXHAUSTED");eq(b.readB.data.receipt.text,"Detailed museum recording transcript");eq(Object.keys(b.readA.data.receipt),Object.keys(b.readB.data.receipt));eq(b.again.data.model,"concise");eq(b.conflict.code,"CONFLICT");
 eq(c.cancel.data.state,"CANCELLED");eq(c.read.data.receipt.state,"CANCELLED");eq(c.read.data.receipt.budget,8);eq(c.read.data.receipt.usage.output_units,2);eq(c.read.data.events.map(e=>e.sequence),[1,2]);eq(c.later.data,c.cancel.data);eq(c.again.code,"REPLAYED");eq(c.exhaust.data.state,"BUDGET_EXHAUSTED");eq(c.exhaust.data.usage.output_units,1);eq(c.ended.code,"CONFLICT");eq(c.missing.code,"NOT_FOUND");
 for(const phase of ["initial","change1","change2"]){const n=result.cases.find(c=>c.phase===phase&&c.mode==="native"),i=result.cases.find(c=>c.phase===phase&&c.mode==="integration");eq(n.observations,i.observations.map(r=>({...r,http_status:null}))); }
 for(const budget of [0,17,1.5,"4"]){let rejected=false;try{run({schema_version:1,cases:[{case_id:"bad",phase:"change2",operations:[create("bad","d",budget)]}]},domain)}catch{rejected=true}eq(rejected,true);}
 return {checks,cases:result.cases.length,observations:result.cases.reduce((n,c)=>n+c.observations.length,0)};
}
