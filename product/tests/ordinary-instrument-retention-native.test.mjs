import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
import {join} from "node:path";
import {after,test} from "node:test";
import {connect} from "../sdk/index.ts";
import {binary,cleanupTemp,root,run,startFixture} from "../test-support/service-fixture.mjs";
const definition=readFileSync(join(root,"product/tests/fixtures/ordinary-instrument-retention/app.aip"),"utf8");
const people="INSERT INTO ${S}.technician(id,label,administrator,reviewer) VALUES(1,'Origin lab',false,false),(2,'Receiving lab',true,true),(3,'Reviewer',false,true),(4,'Other lab',false,false),(5,'Retiring observer',false,false),(6,'Experiment operator',false,false),(7,'Packet holder',false,false),(8,'Annotation author',false,false),(9,'Spare technician',false,false);";
const experiment="INSERT INTO ${S}.experiment(id,operator_id,label) VALUES(11,6,'Calibration run'); INSERT INTO ${S}.measurement(id,experiment_id,operator_id,label) VALUES(21,11,6,'Reference measurement');";
const actors={origin:1,admin:2,reviewer:3,third:4};
after(cleanupTemp);
for(const wire of ["decimal","safe"]){
  const id=n=>wire==="safe"?Number(n):String(n);
  const fixture=seed=>startFixture({definition,seed,wire,actors,sdkImport:join(root,"product/sdk/index.ts")});
  const client=async f=>{const {contract}=await import(join(f.dir,"binding.ts"));return who=>connect(f.base,f.tokens[who],contract);};
  const audit=(f,resource,target)=>JSON.parse(run(binary,["service","audit","--config",f.configPath,"list","--resource",resource,"--target-id",String(target)])).audit;
  const remove=(sdk,who,action,targets,key)=>sdk(who).bundle({atomic:[{apply:action,target:{ids:targets.map(id)}}]},{key});
  test("retention copy/annotation scoped audited delete "+wire,{timeout:120000},async()=>{
    const f=await fixture(people);
    try{
      const sdk=await client(f);
      const created=await sdk("origin").bundle({atomic:[
        {create:"PacketCopy",values:{owner:id(1),submittedBy:id(1),labRecipient:id(2),batch:"optic-cal-42",title:"Optical calibration"}},
        {create:"PacketCopy",values:{owner:id(2),submittedBy:id(1),labRecipient:id(2),batch:"optic-cal-42",title:"Optical calibration"}}
      ]},{key:"retention-create"});
      assert.equal(created.ok,true,JSON.stringify(created));
      const [a,b]=created.created.map(x=>x.id);
      const notes=await sdk("origin").bundle({atomic:[
        {create:"PacketNote",values:{packet:a,recordedBy:id(1),note:"origin-only copy annotation"}},
        {create:"PacketNote",values:{packet:b,recordedBy:id(1),note:"receiving copy annotation"}}
      ]},{key:"retention-notes"});
      assert.equal(notes.ok,true,JSON.stringify(notes));const [x,y]=notes.created.map(v=>v.id);
      const counts=()=>JSON.parse(f.sql("SELECT json_build_array((SELECT count(*) FROM ${S}.packet_copy),(SELECT count(*) FROM ${S}.packet_note))"));
      assert.deepEqual(counts(),[2,2]);
      assert.deepEqual((await sdk("third").read({read:"PacketCopy",select:["id"]})).rows,[]);
      assert.deepEqual((await sdk("origin").read({read:"PacketNote",select:["id"]})).rows.map(row=>row.id),[x]);
      assert.deepEqual((await sdk("admin").read({read:"PacketNote",select:["id"]})).rows.map(row=>row.id),[y]);
      for(const [who,k] of [["origin",a],["admin",b]]){
        assert.deepEqual((await sdk(who).read({read:"PacketCopy",select:["id","owner"],filter:[{field:"owner",op:"eq",value:id(who==="origin"?1:2)}]})).rows.map(row=>row.id),[k]);
      }
      for(const who of ["third","admin"]){assert.equal((await remove(sdk,who,"PacketCopy.discard",[a],"retention-denied-"+who)).ok,false);assert.deepEqual(counts(),[2,2]);}
      assert.equal((await remove(sdk,"origin","PacketCopy.discard",[a],"retention-discard")).ok,true);
      assert.deepEqual(counts(),[1,1]);
      assert.deepEqual(JSON.parse(f.sql("SELECT json_build_array((SELECT count(*) FROM ${S}.packet_copy WHERE id="+Number(a)+"),(SELECT count(*) FROM ${S}.packet_note WHERE id="+Number(x)+"),(SELECT count(*) FROM ${S}.packet_copy WHERE id="+Number(b)+"),(SELECT count(*) FROM ${S}.packet_note WHERE id="+Number(y)+"))")),[0,0,1,1]);
      assert.deepEqual((await sdk("origin").read({read:"PacketCopy",select:["id"],filter:[{field:"owner",op:"eq",value:id(1)}]})).rows,[]);
      assert.deepEqual((await sdk("admin").read({read:"PacketCopy",select:["id"],filter:[{field:"owner",op:"eq",value:id(2)}]})).rows.map(row=>row.id),[b]);
      const rootAudit=audit(f,"PacketCopy",a);assert.deepEqual(rootAudit.map(r=>r.transition),["discard","$create"]);assert.equal(rootAudit[0].transition,"discard");assert.equal(rootAudit[0].after,null);assert.equal(rootAudit[0].before.title,"Optical calibration");
      const childAudit=audit(f,"PacketNote",x);assert.deepEqual(childAudit.map(r=>r.transition),["discard:delete","$create"]);assert.equal(childAudit[0].transition,"discard:delete");assert.equal(childAudit[0].after,null);assert.equal(childAudit[0].before.note,"origin-only copy annotation");
      assert.deepEqual(audit(f,"PacketCopy",b).map(r=>r.transition),["$create"]);assert.deepEqual(audit(f,"PacketNote",y).map(r=>r.transition),["$create"]);
    }finally{await f.stop();}
  });
  test("review flag physical bulk and rejected mixed atomic rollback "+wire,{timeout:120000},async()=>{
    const f=await fixture(people+experiment);
    try{
      const sdk=await client(f), keys=[];
      for(let i=1;i<=4;i++){
        const created=await sdk("origin").bundle({atomic:[{create:"ReviewFlag",values:{raisedBy:id(1),measurement:id(21),reason:"Calibration deviation "+i,accepted:false}}]},{key:"flag-create-"+i});
        assert.equal(created.ok,true,JSON.stringify(created));const k=created.created[0].id;keys.push(k);
        assert.equal((await remove(sdk,"origin","ReviewFlag.accept",[k],"flag-accept-"+i)).ok,true);
      }
      const remaining=()=>JSON.parse(f.sql("SELECT coalesce(json_agg(id ORDER BY id),'[]'::json) FROM ${S}.review_flag"));
      assert.deepEqual(remaining(),keys.map(Number));assert.equal((await remove(sdk,"origin","ReviewFlag.clear",[keys[0]],"flag-denied")).ok,false);assert.deepEqual(remaining(),keys.map(Number));
      assert.equal((await remove(sdk,"reviewer","ReviewFlag.clear",keys.slice(0,2),"flag-bulk")).ok,true);
      assert.deepEqual(remaining(),keys.slice(2).map(Number));
      assert.equal((await remove(sdk,"admin","ReviewFlag.clear",[keys[2]],"flag-single")).ok,true);
      assert.deepEqual(remaining(),[Number(keys[3])]);
      assert.equal((await remove(sdk,"reviewer","ReviewFlag.clear",[keys[3],999999],"flag-mixed")).ok,false);
      assert.deepEqual(remaining(),[Number(keys[3])]);
      const row=audit(f,"ReviewFlag",keys[0]);assert.deepEqual(row.map(r=>r.transition),["clear","accept","$create"]);assert.equal(row[0].transition,"clear");assert.equal(row[0].after,null);assert.equal(row[0].before.reason,"Calibration deviation 1");
      const survivor=audit(f,"ReviewFlag",keys[3]);assert.deepEqual(survivor.map(r=>r.transition),["accept","$create"]);
      const cap=Array.from({length:51},(_,i)=>1001+i);
      f.sql("INSERT INTO ${S}.review_flag(id,raised_by_id,measurement_id,reason,accepted) SELECT n,1,21,'Retained calibration flag',true FROM generate_series(1001,1051) n");
      assert.equal((await remove(sdk,"reviewer","ReviewFlag.clear",cap,"flag-over-cap")).ok,false);
      assert.deepEqual(remaining(),[Number(keys[3]),...cap]);
      assert.equal((await remove(sdk,"reviewer","ReviewFlag.clear",cap.slice(0,50),"flag-cap")).ok,true);
      assert.deepEqual(remaining(),[Number(keys[3]),cap[50]]);
      assert.deepEqual(audit(f,"ReviewFlag",cap[0]).map(r=>r.transition),["clear"]);
      assert.deepEqual(audit(f,"ReviewFlag",cap[50]),[]);
    }finally{await f.stop();}
  });
  test("authorized nonself retirement explicit owned cleanup and retained references "+wire,{timeout:120000},async()=>{
    const extra=[
      "INSERT INTO ${S}.packet_copy(id,owner_id,submitted_by_id,lab_recipient_id,batch,title) VALUES(31,7,7,1,'retained-copy','Pending measurement'),(32,1,1,2,'owner-copy','Archived notes')",
      "INSERT INTO ${S}.packet_note(id,packet_id,recorded_by_id,note) VALUES(41,32,8,'Retained technician annotation')",
      "INSERT INTO ${S}.training_badge(id,technician_id,code) VALUES(51,5,'safety'),(52,9,'retained')",
      "INSERT INTO ${S}.watch_setting(id,technician_id,experiment_id,active) VALUES(61,5,11,true)",
      "INSERT INTO ${S}.bench_acknowledgment(id,technician_id,bench,acknowledged) VALUES(71,5,'optics',now())",
      "INSERT INTO ${S}.run_acknowledgment(id,technician_id,experiment_id,acknowledged) VALUES(81,5,11,now())",
      "INSERT INTO ${S}.rotation_duty(id,technician_id,duty) VALUES(91,5,'review intake')"
    ].join(";")+";";
    const f=await fixture(people+experiment+extra);
    try{
      const sdk=await client(f);
      const peopleCount=()=>Number(f.sql("SELECT count(*) FROM ${S}.technician"));
      const refs=()=>JSON.parse(f.sql("SELECT json_build_array((SELECT count(*) FROM ${S}.experiment),(SELECT count(*) FROM ${S}.measurement),(SELECT count(*) FROM ${S}.packet_copy),(SELECT count(*) FROM ${S}.packet_note))"));
      const cleanupRows=()=>JSON.parse(f.sql("SELECT json_build_array((SELECT count(*) FROM ${S}.training_badge WHERE technician_id=5),(SELECT count(*) FROM ${S}.watch_setting WHERE technician_id=5),(SELECT count(*) FROM ${S}.bench_acknowledgment WHERE technician_id=5),(SELECT count(*) FROM ${S}.run_acknowledgment WHERE technician_id=5),(SELECT count(*) FROM ${S}.rotation_duty WHERE technician_id=5))"));
      assert.equal(peopleCount(),9);assert.deepEqual(refs(),[1,1,2,1]);assert.deepEqual(cleanupRows(),[1,1,1,1,1]);
      assert.equal((await remove(sdk,"origin","Technician.retire",[5],"retire-member")).ok,false);
      assert.equal((await remove(sdk,"admin","Technician.retire",[2],"retire-self")).ok,false);
      for(const n of [6,7,8]){assert.equal((await remove(sdk,"admin","Technician.retire",[n],"retire-reference-"+n)).ok,false);assert.equal(peopleCount(),9);assert.deepEqual(refs(),[1,1,2,1]);assert.deepEqual(cleanupRows(),[1,1,1,1,1]);}
      assert.equal((await remove(sdk,"admin","Technician.retire",[5],"retire-observer")).ok,true);
      assert.equal(peopleCount(),8);assert.equal(f.sql("SELECT count(*) FROM ${S}.technician WHERE id=5"),"0");
      assert.deepEqual(cleanupRows(),[0,0,0,0,0]);assert.deepEqual(refs(),[1,1,2,1]);assert.equal(f.sql("SELECT count(*) FROM ${S}.training_badge WHERE technician_id=9"),"1");
      assert.equal((await remove(sdk,"admin","Technician.retire",[999999],"retire-unknown")).ok,false);assert.equal(peopleCount(),8);
      const subject=audit(f,"Technician",5);assert.equal(subject.length,1);assert.equal(subject[0].transition,"retire");assert.equal(subject[0].after,null);assert.equal(subject[0].before.label,"Retiring observer");
      for(const [resource,target] of [["TrainingBadge",51],["WatchSetting",61],["BenchAcknowledgment",71],["RunAcknowledgment",81],["RotationDuty",91]]){
        const rows=audit(f,resource,target);assert.equal(rows.length,1);assert.equal(rows[0].transition,"retire:delete");assert.equal(rows[0].after,null);
      }
      assert.deepEqual(audit(f,"Technician",6),[]);assert.deepEqual(audit(f,"Technician",7),[]);assert.deepEqual(audit(f,"Technician",8),[]);
    }finally{await f.stop();}
  });
}
