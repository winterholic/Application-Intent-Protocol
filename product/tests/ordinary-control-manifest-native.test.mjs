// Independent synthetic control catalog; real worker-free PG/HTTP and official SDK.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { after, test } from "node:test";
import { binary, cleanupTemp, root, run, startFixture } from "../test-support/service-fixture.mjs";

const fixture=join(root,"product/tests/fixtures/control_manifest");
const definition=readFileSync(join(fixture,"app.aip"),"utf8");
const seed=[
  "INSERT INTO ${S}.controller(id,enabled,duty) VALUES (1,true,'CURATOR'),(2,true,'OBSERVER'),(3,false,'CURATOR'),(4,true,'SUPERVISOR')",
  "INSERT INTO ${S}.control_section(id,code,caption,instructions) VALUES (11,'thermal','Operator thermal','Inspect thermal deviation before changing limits'),(22,'flow','Flow delivery','Verify pressure before tuning the pump'),(90,'custom','Custom','Custom section')",
  "INSERT INTO ${S}.control_parameter(id,code,section_id,caption,kind,value_json,constraints_json) VALUES (101,'cycle_limit',11,'Maximum cycle time','NUMBER','55','{\"max\":60,\"min\":1}'),(102,'pump_target',22,'Target flow rate','NUMBER','24','{\"max\":80,\"min\":4}'),(103,'flow_mode',11,'Delivery mode','LABEL','\"continuous\"',NULL),(900,'custom_value',90,'Unrelated','SWITCH','false',NULL)"
].join(";")+";";
const actors={curator:1,observer:2,inactive:3,supervisor:4};
after(cleanupTemp);
for(const wire of ["decimal","safe"]){
  test(`independent manifest reconciliation preserves overrides; explicit correction audited (${wire})`,{timeout:120_000},async()=>{
    const f=await startFixture({definition,seed,wire,actors});
    try{
      const invoke=replace=>JSON.parse(run("python3",[join(fixture,"apply_manifest.py"),"--url",f.base,"--fingerprint",f.fingerprint,...(replace?["--reconcile"]:[])],{
        env:{PYTHONPATH:join(root,"product/python"),PYTHONDONTWRITEBYTECODE:"1",AIP_CONTROL_TEST_TOKEN:f.tokens.curator}
      }));
      const value=key=>f.sql("SELECT value_json FROM ${S}.control_parameter WHERE code='"+key+"'");
      const where=key=>f.sql("SELECT s.code FROM ${S}.control_parameter p JOIN ${S}.control_section s ON p.section_id=s.id WHERE p.code='"+key+"'");
      const custom=()=>f.sql("SELECT to_jsonb(p) FROM ${S}.control_parameter p WHERE code='custom_value'");
      const before=custom();
      assert.equal(f.sql("SELECT count(*) FROM ${S}.control_parameter"),"4");
      assert.deepEqual(invoke(false),{ok:true,sections_written:1,parameters_written:3});
      assert.equal(f.sql("SELECT count(*) FROM ${S}.control_parameter"),"7");
      assert.equal(f.sql("SELECT count(*) FROM ${S}.control_section"),"4");
      assert.equal(value("cycle_limit"),"55");assert.equal(where("flow_mode"),"thermal");
      assert.equal(value("warning_limit"),"5");assert.equal(value("overheat_alarm"),"true");
      assert.equal(f.sql("SELECT caption FROM ${S}.control_section WHERE code='thermal'"),"Operator thermal");
      assert.equal(f.sql("SELECT constraints_json IS NULL FROM ${S}.control_parameter WHERE code='report_label'"),"t");
      assert.equal(custom(),before);
      assert.deepEqual(invoke(false),{ok:true,sections_written:0,parameters_written:0});
      assert.deepEqual(invoke(true),{ok:true,sections_written:1,parameters_written:2});
      assert.equal(value("cycle_limit"),"12");assert.equal(where("flow_mode"),"flow");
      assert.equal(f.sql("SELECT caption FROM ${S}.control_section WHERE code='thermal'"),"Temperature control");
      assert.equal(custom(),before);
      const entries=JSON.parse(run(binary,["service","audit","--config",f.configPath,"list","--resource","ControlParameter","--target-id","101"])).audit.filter(e=>e.transition!=="$create");
      assert.equal(entries.length,1,JSON.stringify(entries));assert.equal(String(entries[0].actorId),"1");
      assert.equal(entries[0].transition,"revise");assert.equal(entries[0].via,"apply");
      assert.equal(entries[0].before.value_json,"55");assert.equal(entries[0].after.value_json,"12");
      const moved=JSON.parse(run(binary,["service","audit","--config",f.configPath,"list","--resource","ControlParameter","--target-id","103"])).audit.filter(e=>e.transition!=="$create");
      assert.equal(moved.length,1,JSON.stringify(moved));assert.equal(moved[0].transition,"revise");
      assert.deepEqual(invoke(true),{ok:true,sections_written:0,parameters_written:0});
      await f.restart();
      assert.deepEqual(invoke(false),{ok:true,sections_written:0,parameters_written:0});
      assert.deepEqual(invoke(true),{ok:true,sections_written:0,parameters_written:0});
    }finally{await f.stop();}
  });
  test(`control catalog mutation requires enabled management authority (${wire})`,{timeout:120_000},async()=>{
    const f=await startFixture({definition,seed,wire,actors});
    try{
      const id=n=>wire==="safe"?n:String(n);
      const snapshot=()=>f.sql("SELECT json_build_array((SELECT json_agg(s ORDER BY id) FROM ${S}.control_section s),(SELECT json_agg(p ORDER BY id) FROM ${S}.control_parameter p))");
      const original=snapshot();
      const requests=[
        {apply:"ControlParameter.revise",target:{ids:[id(101)]},values:{value_json:"99"}},
        {create:"ControlSection",values:{code:"forbidden",caption:"No",instructions:"No"}},
        {apply:"ControlSection.revise",target:{ids:[id(11)]},values:{caption:"No"}},
        {create:"ControlParameter",values:{code:"forbidden",section:id(11),caption:"No",kind:"NUMBER",value_json:"1",constraints_json:null}},
      ];
      const write=(request,subject,key)=>f.post("/apply",{key,request:{atomic:[request]}},{token:subject}).then(r=>r.body);
      for(const subject of ["observer","inactive",""]){
        for(const [i,request] of requests.entries()){
          const denied=await write(request,subject,"control-denied-"+(subject||"guest")+"-"+i);
          assert.equal(denied.ok,false,JSON.stringify(denied));assert.equal(snapshot(),original);
        }
      }
      const allowed=await write(requests[0],"supervisor","control-supervisor-write");
      assert.equal(allowed.ok,true,JSON.stringify(allowed));
      assert.equal(f.sql("SELECT value_json FROM ${S}.control_parameter WHERE id=101"),"99");
      assert.equal(f.sql("SELECT count(*) FROM ${S}.control_parameter"),"4");
    }finally{await f.stop();}
  });
}
