import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
import {join} from "node:path";
import {after,test} from "node:test";
import {connect} from "../sdk/index.ts";
import {cleanupTemp,root,startFixture} from "../test-support/service-fixture.mjs";
const definition=readFileSync(join(root,"product/tests/fixtures/ordinary-conservation-disposal/app.aip"),"utf8");
const seed=[
  "INSERT INTO ${S}.qualification(id,label,disposal_certified,institute_director,disposal_supervisor) VALUES(1,'Observer',false,false,false),(2,'Conservator',true,false,false),(3,'Director',true,true,false),(4,'Collection assessor',true,false,false),(5,'Institute supervisor',true,false,true)",
  "INSERT INTO ${S}.conservator(id,name,qualification_id) VALUES(1,'Owner',2),(2,'Director',3),(3,'Collection assessor',4),(4,'Supervisor',5),(5,'Unassigned conservator',2),(6,'Assigned conservator',2),(7,'Assigned trainee',1)",
  "INSERT INTO ${S}.collection(id,label) VALUES(11,'Minerals'),(22,'Botanical fragments')",
  "INSERT INTO ${S}.duty_station(id,conservator_id,collection_id) VALUES(1,3,11),(2,6,11),(3,7,11)"
].join(";")+";";
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("independent conservation disposal scoped endorsement "+wire,{timeout:120000},async()=>{
  const f=await startFixture({definition,seed,wire,actors:{owner:1,director:2,assessor:3,supervisor:4,outsider:5,assigned:6,trainee:7},sdkImport:join(root,"product/sdk/index.ts")});
  try{
    const id=n=>wire==="safe"?n:String(n);
    const {contract}=await import(join(f.dir,"binding.ts"));
    const sdk=who=>connect(f.base,f.tokens[who],contract);
    let n=100;
    const actorIds={owner:1,director:2,assessor:3,supervisor:4,outsider:5,assigned:6,trainee:7};
    const oracle=(actor,collection)=>JSON.parse(f.sql("SELECT json_build_array(c.id=1 OR q.institute_director OR q.disposal_supervisor OR ((q.disposal_certified OR EXISTS(SELECT 1 FROM ${S}.endorsement e JOIN ${S}.qualification eq ON eq.id=e.qualification_id WHERE e.conservator_id=c.id AND eq.disposal_certified)) AND EXISTS(SELECT 1 FROM ${S}.duty_station ds WHERE ds.conservator_id=c.id AND ds.collection_id="+collection+"))) FROM ${S}.conservator c JOIN ${S}.qualification q ON q.id=c.qualification_id WHERE c.id="+actor))[0];
    const rowCounts=specimen=>JSON.parse(f.sql("SELECT json_build_array((SELECT count(*) FROM ${S}.specimen WHERE id="+specimen+"),(SELECT count(*) FROM ${S}.sample_vial WHERE specimen_id="+specimen+"))"));
    const attempt=async(who,collection,expected)=>{
      const specimen=++n;
      f.sql("INSERT INTO ${S}.specimen(id,collection_id,owner_id,label) VALUES("+specimen+","+collection+",1,'Reference specimen'); INSERT INTO ${S}.sample_vial(id,specimen_id,label) VALUES("+specimen+","+specimen+",'Subsample')");
      assert.deepEqual(rowCounts(specimen),[1,1]);
      assert.equal(oracle(actorIds[who],collection),expected);
      const receipt=await sdk(who).bundle({atomic:[{apply:"Specimen.deaccession",target:{ids:[id(specimen)]}}]},{key:"conservation-"+specimen});
      assert.equal(receipt.ok,expected,JSON.stringify(receipt));
      assert.deepEqual(rowCounts(specimen),expected?[0,0]:[1,1]);
      return receipt.ok;
    };
    const matrix=async()=>[
      await attempt("assessor",11,true),
      await attempt("supervisor",11,true),
      await attempt("director",11,true),
      await attempt("owner",11,true),
      await attempt("outsider",11,false),
      await attempt("assigned",11,true),
      await attempt("assigned",22,false)
    ];
    assert.equal(f.sql("SELECT count(*) FROM ${S}.endorsement"),"0");
    const empty=await matrix();
    f.sql("INSERT INTO ${S}.endorsement(id,conservator_id,qualification_id) VALUES(1,7,2)");
    assert.equal(f.sql("SELECT count(*) FROM ${S}.endorsement"),"1");
    const unrelated=await matrix();
    assert.deepEqual(empty,unrelated);
    f.sql("DELETE FROM ${S}.endorsement WHERE id=1");
    assert.equal(await attempt("trainee",11,false),false);
    f.sql("INSERT INTO ${S}.endorsement(id,conservator_id,qualification_id) VALUES(2,5,4)");
    assert.equal(await attempt("outsider",11,false),false);
    f.sql("DELETE FROM ${S}.endorsement WHERE id=2");
    f.sql("INSERT INTO ${S}.endorsement(id,conservator_id,qualification_id) VALUES(3,7,4)");
    assert.equal(await attempt("trainee",11,true),true);
    assert.equal(await attempt("trainee",22,false),false);
    // All assignments remain intact; only selected specimens and their
    // dependent samples can disappear, never the authority records.
    assert.equal(f.sql("SELECT count(*) FROM ${S}.duty_station"),"3");
    assert.equal(f.sql("SELECT count(*) FROM ${S}.endorsement"),"1");
  }finally{await f.stop();}
});
