// Independent commissioning catalogue: the selected record is a designation,
// not an automatically recomputed global maximum. Explicit source sequence
// resolves fallback, while an independent issue date survives a withdrawal.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {join} from "node:path";
import {connect} from "../sdk/index.ts";
import {cleanupTemp,startFixture,root} from "../test-support/service-fixture.mjs";
import {pythonRun} from "./final-support.mjs";
const definition=`
actor Curator
resource Curator { fields { id: Id } }
resource Catalogue {
 fields { id: Id; selected: Impression? on delete set null; sequence: Int?; credit: Text?; issue: Date? }
 rows read when true
 expose read { select id,selected,sequence,credit,issue; sort id; budget { rows 50; depth 1; cost 1000; deadline 2s } }
}
resource Commission {
 fields { id: Id; catalogue: Catalogue; commissioned: Bool; selected: Impression? on delete set null; editionDate: Date? }
 rows read when true
 expose read { select id,selected,editionDate; sort id; budget { rows 50; depth 1; cost 1000; deadline 2s } }
}
resource Impression {
 fields { id: Id; commission: Commission; sequence: Int; credit: Text; issued: Date; available: Bool }
 rows read when true
 transition withdraw {
  from available = true
  allow true
  to available = false
  update Catalogue when this.commission.selected = this.id and this.commission.catalogue.selected = this.id where id = this.commission.catalogue {
   selected = latest Impression i where i.commission.catalogue = this.commission.catalogue and i.available = true and i.commission.commissioned = true and i.id != this.id order by i.sequence select i.id
   sequence = latest Impression i where i.commission.catalogue = this.commission.catalogue and i.available = true and i.commission.commissioned = true and i.id != this.id order by i.sequence select i.sequence
   credit = latest Impression i where i.commission.catalogue = this.commission.catalogue and i.available = true and i.commission.commissioned = true and i.id != this.id order by i.sequence select i.credit
   issue = latest Impression i where i.commission.catalogue = this.commission.catalogue and i.available = true and i.commission.commissioned = true and i.id != this.id order by i.sequence select i.issued
  }
  update Commission when this.commission.selected = this.id where id = this.commission {
   selected = latest Impression i where i.commission = this.commission and i.available = true and i.id != this.id order by i.sequence select i.id
  }
 }
 transition retire {
  from available = true
  allow true
  delete
  update Catalogue when this.commission.selected = this.id and this.commission.catalogue.selected = this.id where id = this.commission.catalogue {
   selected = latest Impression i where i.commission.catalogue = this.commission.catalogue and i.available = true and i.commission.commissioned = true and i.id != this.id order by i.sequence select i.id
   sequence = latest Impression i where i.commission.catalogue = this.commission.catalogue and i.available = true and i.commission.commissioned = true and i.id != this.id order by i.sequence select i.sequence
   credit = latest Impression i where i.commission.catalogue = this.commission.catalogue and i.available = true and i.commission.commissioned = true and i.id != this.id order by i.sequence select i.credit
   issue = latest Impression i where i.commission.catalogue = this.commission.catalogue and i.available = true and i.commission.commissioned = true and i.id != this.id order by i.sequence select i.issued
  }
  update Commission when this.commission.selected = this.id where id = this.commission {
   selected = latest Impression i where i.commission = this.commission and i.available = true and i.id != this.id order by i.sequence select i.id
   editionDate = latest Impression i where i.commission = this.commission and i.available = true and i.id != this.id order by i.sequence select i.issued
  }
 }
 transition reinstate {
  from available = false
  allow true
  to available = true
  update Catalogue when this.commission.commissioned = true and (this.commission.catalogue.selected = null or this.commission.catalogue.sequence < this.sequence) where id = this.commission.catalogue {
   selected = this.id
   sequence = this.sequence
   credit = this.credit
   issue = this.issued
  }
  update Commission where id = this.commission {
   selected = latest Impression i where i.commission = this.commission and (i.available = true or i.id = this.id) order by i.sequence select i.id
  }
 }
 expose apply withdraw { target id; bulk maxRows 1 }
 expose apply retire { target id; bulk maxRows 1 }
 expose apply reinstate { target id; bulk maxRows 1 }
 expose read { select id,commission,sequence,issued,available; sort id; budget { rows 100; depth 1; cost 1000; deadline 2s } }
}
`;
const policies=[
 // withdraw: non-designated, local-only designation, dual designation,
 // distinct chronological capture and source order, empty fallback, and
 // uncommissioned alternative excluded from the catalogue projection.
 {name:"non-designated",op:"withdraw",local:2,global:2,target:1,expectedLocal:2,expectedGlobal:2},
 {name:"local only",op:"withdraw",local:3,global:4,target:3,expectedLocal:2,expectedGlobal:4},
 {name:"dual designation",op:"withdraw",local:3,global:3,target:3,expectedLocal:2,expectedGlobal:4},
 {name:"sparse source sequence",op:"withdraw",local:3,global:3,target:3,other:false,expectedLocal:2,expectedGlobal:2},
 {name:"empty fallback",op:"withdraw",local:3,global:3,target:3,available:[3],other:false,expectedLocal:null,expectedGlobal:null},
 {name:"uncommissioned alternative",op:"withdraw",local:3,global:3,target:3,commissioned:false,expectedLocal:2,expectedGlobal:2},
 // reinstate: higher and lower sequence, designated stale global selection,
 // unpublished commission, null local pointer, and null global pointer.
 {name:"higher sequence",op:"reinstate",local:2,global:2,target:3,expectedLocal:3,expectedGlobal:3},
 {name:"lower sequence",op:"reinstate",local:3,global:3,target:1,expectedLocal:3,expectedGlobal:3},
 {name:"preserve designated stale",op:"reinstate",local:3,global:2,target:1,expectedLocal:3,expectedGlobal:2},
 {name:"uncommissioned reinstatement",op:"reinstate",local:2,global:4,target:3,firstCommissioned:false,expectedLocal:3,expectedGlobal:4},
 {name:"null local",op:"reinstate",local:null,global:4,target:1,expectedLocal:3,expectedGlobal:4},
 {name:"null global",op:"reinstate",local:2,global:null,target:3,expectedLocal:3,expectedGlobal:3},
];
const scenarios=[...policies,...policies.filter(s=>s.op==="withdraw").map(s=>({...s,name:"physical "+s.name,op:"retire"}))];
const seq={1:13,2:45,3:97,4:71},date={1:"2026-08-27",2:"2026-08-02",3:"2026-08-12",4:"2026-08-20"};
const offset=i=>100*(i+1);
const S="$" + "{S}";
function createSeed(){
 let sql="INSERT INTO ${S}.curator(id) VALUES(1);";
 for(const [i,s] of scenarios.entries()){
  const n=offset(i),ref=k=>k===null?"NULL":n+k;
  sql+=`INSERT INTO ${S}.catalogue(id) VALUES(${n}); INSERT INTO ${S}.commission(id,catalogue_id,commissioned,edition_date) VALUES(${n+10},${n},${s.firstCommissioned!==false},'2026-07-01'),(${n+20},${n},${s.commissioned!==false},'2026-06-01');`;
  for(const k of [1,2,3,4]){
   const available=s.available?s.available.includes(k):!(s.op==="reinstate"&&s.target===k)&&!(k===4&&s.other===false);
   sql+=`INSERT INTO ${S}.impression(id,commission_id,sequence,credit,issued,available) VALUES(${n+k},${n+(k===4?20:10)},${seq[k]},'studio-${k}','${date[k]}',${available});`;
  }
  sql+=`UPDATE ${S}.commission SET selected_id=${ref(s.local)} WHERE id=${n+10}; UPDATE ${S}.commission SET selected_id=${n+4} WHERE id=${n+20};`;
  if(s.global!==null)sql+=`UPDATE ${S}.catalogue SET selected_id=${ref(s.global)},sequence=${seq[s.global]},credit='studio-${s.global}',issue='${date[s.global]}' WHERE id=${n};`;
 }
 return sql;
}
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("commissioned series designation "+wire,{timeout:120000},async()=>{
 const f=await startFixture({definition,seed:createSeed(),wire,actors:{curator:1},sdkImport:join(root,"product/sdk/index.ts")});
 try{
  const {contract}=await import(join(f.dir,"binding.ts"));
  const client=connect(f.base,f.tokens.curator,contract),id=n=>n===null?null:wire==="safe"?n:String(n);
  const all=()=>JSON.parse(f.sql("SELECT json_build_object('c',(SELECT json_agg(to_jsonb(c) ORDER BY id) FROM ${S}.catalogue c),'p',(SELECT json_agg(to_jsonb(p) ORDER BY id) FROM ${S}.commission p),'i',(SELECT json_agg(to_jsonb(i) ORDER BY id) FROM ${S}.impression i))"));
  for(const [i,s] of scenarios.entries()){
   const n=offset(i),ref=k=>k===null?null:n+k;
   const before=all();
   const request={atomic:[{apply:"Impression."+s.op,target:{ids:[id(n+s.target)]}}]};
   const result=await client.bundle(request,{key:"commission-"+i});assert.equal(result.ok,true,s.name+JSON.stringify(result));
   const after=all(),summary=after.c.find(r=>r.id===n),local=after.p.find(r=>r.id===n+10);
   assert.deepEqual([summary.selected_id,summary.sequence,summary.credit,summary.issue],s.expectedGlobal===null?[null,null,null,null]:[ref(s.expectedGlobal),seq[s.expectedGlobal],"studio-"+s.expectedGlobal,date[s.expectedGlobal]],s.name);
   const issueDate=s.op==="retire"&&s.local===s.target?(s.expectedLocal===null?null:date[s.expectedLocal]):"2026-07-01";
   assert.deepEqual([local.selected_id,local.edition_date],[ref(s.expectedLocal),issueDate],s.name);
   assert.deepEqual(after.c.filter(r=>r.id!==n),before.c.filter(r=>r.id!==n),s.name);
   assert.deepEqual(after.p.filter(r=>r.id!==n+10),before.p.filter(r=>r.id!==n+10),s.name);
   assert.deepEqual(after.i.filter(r=>r.id!==n+s.target),before.i.filter(r=>r.id!==n+s.target),s.name);
   if(s.op==="retire")assert.equal(after.i.some(r=>r.id===n+s.target),false);
   else assert.equal(after.i.find(r=>r.id===n+s.target).available,s.op==="reinstate");
   const sqlFallback=JSON.parse(f.sql("SELECT COALESCE((SELECT json_build_array(i.id,i.sequence,i.credit,i.issued) FROM ${S}.impression i JOIN ${S}.commission p ON p.id=i.commission_id WHERE p.catalogue_id="+n+" AND p.commissioned AND i.available ORDER BY i.sequence DESC LIMIT 1), '[null,null,null,null]'::json)"));
   if(s.op!=="reinstate"&&s.local===s.target&&s.global===s.target)assert.deepEqual([summary.selected_id,summary.sequence,summary.credit,summary.issue],sqlFallback,s.name);
   const expectedLocal=JSON.parse(f.sql("SELECT COALESCE((SELECT json_build_array(id,issued) FROM ${S}.impression WHERE commission_id="+(n+10)+" AND available ORDER BY sequence DESC LIMIT 1),'[null,null]'::json)"));
   if(s.op==="reinstate"||s.local===s.target)assert.equal(local.selected_id,expectedLocal[0],s.name);
   if(s.op==="retire"&&s.local===s.target)assert.equal(local.edition_date,expectedLocal[1],s.name);
   const row=(await client.read({read:"Catalogue",select:["id","selected","sequence","credit","issue"],sort:[{field:"id",dir:"asc"}]})).rows.find(r=>r.id===id(n));
   assert.deepEqual([row.selected,row.sequence,row.credit,row.issue],[id(summary.selected_id),summary.sequence,summary.credit,summary.issue],s.name);
   const py=pythonRun(f,`
rows=binding.read_catalogue(client,{"read":"Catalogue","select":["id","selected","sequence","credit","issue"],"sort":[{"field":"id","dir":"asc"}]})
print(json.dumps([row for row in rows if str(row["id"])==os.environ["CATALOGUE"]][0]))
`,{token:"curator",env:{CATALOGUE:String(n)}});
   assert.deepEqual([py.selected,py.sequence,py.credit,py.issue],[row.selected,row.sequence,row.credit,row.issue],s.name+" Python");
   assert.equal((await client.bundle(request,{key:"commission-"+i})).ok,true);assert.deepEqual(all(),after,s.name+" replay");
  }
  assert.equal(f.sql("SELECT count(*) FROM ${S}.aip_idem"),String(scenarios.length));
  const snapshot=all();
  assert.equal((await client.bundle({atomic:[{apply:"Impression.withdraw",target:{ids:[id(999999)]}}]},{key:"commission-absent"})).ok,false);
  assert.deepEqual(all(),snapshot);

 }finally{await f.stop();}
});
