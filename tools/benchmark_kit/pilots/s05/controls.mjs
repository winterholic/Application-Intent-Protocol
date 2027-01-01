import {run,require} from "../draft-core.mjs";
import {domain} from "./reference.mjs";
const op=(request_id,kind,fields)=>({request_id,kind,...fields});
const join=(id,member_id,label,channel_id="c")=>op(id,"join",{channel_id,member_id,label});
const append=(id,member_id,message_id,body,channel_id="c")=>op(id,"append",{channel_id,member_id,message_id,body});
const read=(id,cursor,member_id="a",channel_id="c")=>op(id,"messages",{channel_id,member_id,cursor});
const pin=(id,message_id)=>op(id,"pin",{channel_id:"c",member_id:"a",message_id});
const pins=id=>op(id,"pins",{channel_id:"c",member_id:"a"});
const archive=(id,archived_label)=>op(id,"archive_member",{channel_id:"c",member_id:"b",archived_label});
const seed=[join("ja","a","Ari"),join("jb","b","Bo"),join("jo","a","Other","other"),append("first","a","z","Warm up"),append("second","b","a","Ready"),append("external","a","a","Other room","other")];
export const example={schema_version:1,cases:[
 {case_id:"reconnect",phase:"initial",operations:[...seed,read("before",0),append("again","b","a","Ready"),append("conflict","b","a","Changed"),append("third","a","m","Begin"),read("reconnect",2),read("empty",3),read("future",4),read("other",0,"a","other"),pin("unsupported","z")]},
 {case_id:"pin",phase:"change1",operations:[...seed,read("before",0),pin("pin2","a"),pin("pin1","z"),pin("again","a"),pin("missing","no"),pins("pinned"),read("after",0),archive("unsupported","Former")]},
 {case_id:"archive",phase:"change2",operations:[...seed,pin("pin","a"),read("before",0),archive("archive","Former Bo"),archive("again","Former Bo"),archive("conflict","Other label"),append("departed","b","new","Bye"),read("departedread",0,"b"),read("after",0),pins("pinned"),read("other",0,"a","other")]}
]};
export function controls(){
 const result=run(example,domain);let checks=0;
 const eq=(a,b)=>{require(JSON.stringify(a)===JSON.stringify(b),"S05 control mismatch: "+JSON.stringify([a,b]));checks++;};
 const rows=phase=>Object.fromEntries(result.cases.find(c=>c.phase===phase&&c.mode==="integration").observations.map(r=>[r.request_id,r]));
 const a=rows("initial"),b=rows("change1"),c=rows("change2");
 eq(a.before.data.messages.map(m=>[m.message_id,m.sequence]),[["z",1],["a",2]]);eq(a.again.code,"REPLAYED");eq(a.conflict.code,"CONFLICT");
 eq(a.reconnect.data.messages.map(m=>m.message_id),["m"]);eq(a.reconnect.data.next_cursor,3);eq(a.empty.data.messages,[]);eq(a.future.code,"CONFLICT");eq(a.other.data.messages.map(m=>m.body),["Other room"]);eq(a.unsupported.code,"UNSUPPORTED");
 eq(b.pin2.code,"PINNED");eq(b.again.code,"REPLAYED");eq(b.missing.code,"NOT_FOUND");eq(b.pinned.data.map(m=>m.message_id),["z","a"]);eq(b.before.data,b.after.data);eq(b.unsupported.code,"UNSUPPORTED");
 eq(c.archive.data.archived,true);eq(c.again.code,"REPLAYED");eq(c.conflict.code,"CONFLICT");eq(c.departed.code,"CONFLICT");eq(c.departedread.code,"CONFLICT");
 eq(c.before.data.messages.map(m=>m.label),["Ari","Bo"]);eq(c.after.data.messages.map(m=>m.label),["Ari","Former Bo"]);
 eq(c.before.data.messages.map(({label,...rest})=>rest),c.after.data.messages.map(({label,...rest})=>rest));eq(c.pinned.data[0].label,"Former Bo");eq(c.other.data.messages[0].label,"Other");
 for(const phase of ["initial","change1","change2"]){const n=result.cases.find(c=>c.phase===phase&&c.mode==="native"),i=result.cases.find(c=>c.phase===phase&&c.mode==="integration");eq(n.observations,i.observations.map(r=>({...r,http_status:null}))); }
 for(const cursor of [-1,1.5,Number.MAX_SAFE_INTEGER+1,"1"]){const bad={schema_version:1,cases:[{case_id:"bad",phase:"initial",operations:[...seed,read("bad",cursor)]}]};let rejected=false;try{run(bad,domain)}catch{rejected=true}eq(rejected,true);}
 return {checks,cases:result.cases.length,observations:result.cases.reduce((n,c)=>n+c.observations.length,0)};
}
