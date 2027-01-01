import {run,require} from "../draft-core.mjs";
import {domain} from "./reference.mjs";
const op=(request_id,kind,fields)=>({request_id,kind,...fields});
const seed=[
 op("o1","create_org",{org_id:"o1",label:"Woodwork"}),
 op("o2","create_org",{org_id:"o2",label:"Print"}),
 op("d1","create_department",{org_id:"o1",department_id:"d1"}),
 op("d2","create_department",{org_id:"o1",department_id:"d2"}),
 op("d3","create_department",{org_id:"o2",department_id:"d3"}),
 op("t1","create_team",{org_id:"o1",department_id:"d1",team_id:"t1"}),
 op("t2","create_team",{org_id:"o2",department_id:"d3",team_id:"t2"}),
 op("m1","add_member",{org_id:"o1",member_id:"m1",person_id:"p1",role:"member",team_id:"t1"}),
 op("m2","add_member",{org_id:"o1",member_id:"m2",person_id:"p2",role:"organizer",team_id:"t1"}),
 op("m3","add_member",{org_id:"o2",member_id:"m3",person_id:"p1",role:"member",team_id:"t2"})
];
const roster=(id,org_id,person_id)=>op(id,"roster",{org_id,person_id});
const delegate=(id,org_id,member_id,role="planner")=>op(id,"delegate",{org_id,member_id,role});
const move=(id,org_id,team_id,department_id)=>op(id,"move_team",{org_id,team_id,department_id});
const list=(id,org_id,department_id)=>op(id,"teams",{org_id,department_id,person_id:"p1"});
export const example={schema_version:1,cases:[
 {case_id:"roster",phase:"initial",operations:[...seed,roster("read1","o1","p1"),roster("read2","o2","p1"),roster("absent","o2","p2"),delegate("unsupported","o1","m1")]},
 {case_id:"delegation",phase:"change1",operations:[...seed,roster("before","o1","p1"),delegate("change","o1","m1"),delegate("again","o1","m1"),delegate("wrong","o1","m2"),delegate("foreign","o1","m3"),roster("after","o1","p1"),move("unsupported","o1","t1","d2")]},
 {case_id:"move",phase:"change2",operations:[...seed,roster("before","o1","p1"),list("old","o1","d1"),move("foreign","o1","t1","d3"),move("move","o1","t1","d2"),move("again","o1","t1","d2"),list("oldafter","o1","d1"),list("newafter","o1","d2"),roster("after","o1","p1"),roster("other","o2","p1")]}
]};
export function controls(){
 const result=run(example,domain);let checks=0;
 const eq=(a,b)=>{require(JSON.stringify(a)===JSON.stringify(b),"S03 control mismatch: "+JSON.stringify([a,b]));checks++;};
 const rows=phase=>Object.fromEntries(result.cases.find(c=>c.phase===phase&&c.mode==="integration").observations.map(r=>[r.request_id,r]));
 const a=rows("initial"), b=rows("change1"), c=rows("change2");
 eq(a.read1.data.map(m=>m.member_id),["m1","m2"]);eq(a.read2.data.map(m=>m.member_id),["m3"]);eq(a.absent.code,"NOT_FOUND");eq(a.unsupported.http_status,405);
 eq(b.before.data.map(m=>m.role),["member","organizer"]);eq(b.after.data.map(m=>m.role),["planner","organizer"]);eq(b.again.code,"REPLAYED");eq(b.wrong.code,"CONFLICT");eq(b.foreign.code,"NOT_FOUND");eq(b.unsupported.code,"UNSUPPORTED");
 eq(c.old.data.map(t=>t.team_id),["t1"]);eq(c.foreign.code,"NOT_FOUND");eq(c.move.code,"MOVED");eq(c.again.code,"REPLAYED");eq(c.oldafter.data,[]);eq(c.newafter.data.map(t=>t.team_id),["t1"]);eq(c.before.data.map(m=>m.department_id),["d1","d1"]);eq(c.after.data.map(m=>m.department_id),["d2","d2"]);eq(c.after.data.map(m=>[m.member_id,m.team_id,m.person_id]),c.before.data.map(m=>[m.member_id,m.team_id,m.person_id]));eq(c.other.data[0].department_id,"d3");
 for(const phase of ["initial","change1","change2"]){const n=result.cases.find(c=>c.phase===phase&&c.mode==="native"),i=result.cases.find(c=>c.phase===phase&&c.mode==="integration");eq(n.observations,i.observations.map(r=>({...r,http_status:null}))); }
 const bad=JSON.parse(JSON.stringify(example));bad.cases[0].operations.push(bad.cases[0].operations[0]);let rejected=false;try{run(bad,domain)}catch{rejected=true}eq(rejected,true);
 return {checks,cases:result.cases.length,observations:result.cases.reduce((n,c)=>n+c.observations.length,0)};
}
