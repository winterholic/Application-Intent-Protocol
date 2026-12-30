import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
import {join} from "node:path";
import {after,test} from "node:test";
import {connect} from "../sdk/index.ts";
import {cleanupTemp,root,startFixture} from "../test-support/service-fixture.mjs";
const definition=readFileSync(join(root,"product/tests/fixtures/ordinary-artifact-projection/app.aip"),"utf8");
const seed=[
  "INSERT INTO ${S}.registrar(id,name,steward) VALUES(1,'reader',false),(2,'steward',true)",
  "INSERT INTO ${S}.recorder(id,label) VALUES(11,'Bronze scanner'),(22,'Glass scanner')",
  "INSERT INTO ${S}.channel(id,name) VALUES(1,'Mineral plates'),(2,'Astronomy plates')",
  "INSERT INTO ${S}.edition(id,channel_id,title,released,issue_time) VALUES(10,1,'Calcite series',true,'2026-03-03T12:00:00Z'),(20,1,'Obsidian series',true,'2026-03-04T12:00:00Z'),(30,2,'Nebula plates',true,'2026-04-04T12:00:00Z')",
  "INSERT INTO ${S}.scan_register(id,imported_at) SELECT n, '2026-06-01T12:00:00Z'::timestamptz FROM unnest(ARRAY[17,43,76,100,101,105,140,192]) AS n",
  "INSERT INTO ${S}.scan(id,edition_id,recorder_id,ordinal_id,captured,label,available) VALUES(101,10,11,17,'2026-03-01T12:00:00Z','Calcite base',true),(102,10,11,76,'2026-03-03T12:00:00Z','Calcite alternate',true),(201,20,22,43,'2026-03-02T12:00:00Z','Obsidian base',true),(202,20,22,100,'2026-03-04T12:00:00Z','Obsidian alternate',true),(301,30,11,101,'2026-04-03T12:00:00Z','Nebula first',true),(302,30,22,105,'2026-04-08T12:00:00Z','Nebula latest capture',true),(303,30,11,140,'2026-04-01T12:00:00Z','Nebula earlier capture',true),(304,30,22,192,'2026-04-04T12:00:00Z','Nebula later import',true)",
  "UPDATE ${S}.edition SET preview_id=CASE id WHEN 10 THEN 102 WHEN 20 THEN 202 WHEN 30 THEN 304 END",
  "UPDATE ${S}.channel SET head_id=CASE id WHEN 1 THEN 202 WHEN 2 THEN 304 END,source_id=22,credit='Glass scanner',headline=CASE id WHEN 1 THEN 'Obsidian series' ELSE 'Nebula plates' END,captured=CASE id WHEN 1 THEN '2026-03-04T12:00:00Z'::timestamptz ELSE '2026-04-04T12:00:00Z'::timestamptz END"
].join(";")+";";
after(cleanupTemp);
for(const wire of ["decimal","safe"]) test("independent scan publication projection "+wire,{timeout:120000},async()=>{
  const f=await startFixture({definition,seed,wire,actors:{reader:1,steward:2},sdkImport:join(root,"product/sdk/index.ts")});
  try{
    const id=n=>n===null?null:wire==="safe"?n:String(n);
    const {contract}=await import(join(f.dir,"binding.ts"));
    const sdk=who=>connect(f.base,f.tokens[who],contract);
    const apply=async(action,target,n)=>{
      const r=await sdk("steward").bundle({atomic:[{apply:action,target:{ids:[id(target)]}}]},{key:"projection-"+n});
      assert.equal(r.ok,true,JSON.stringify(r));return r;
    };
    const sqlOracle=channel=>JSON.parse(f.sql("SELECT COALESCE((SELECT json_build_array(s.id,s.recorder_id,r.label,e.title,to_char(s.captured AT TIME ZONE 'UTC','YYYY-MM-DD')) FROM ${S}.scan s JOIN ${S}.edition e ON e.id=s.edition_id JOIN ${S}.recorder r ON r.id=s.recorder_id WHERE s.available AND e.released AND e.channel_id="+channel+" ORDER BY s.ordinal_id DESC,s.id DESC LIMIT 1),json_build_array(NULL,NULL,NULL,NULL,NULL))"));
    const stored=channel=>JSON.parse(f.sql("SELECT json_build_array(head_id,source_id,credit,headline,to_char(captured AT TIME ZONE 'UTC','YYYY-MM-DD')) FROM ${S}.channel WHERE id="+channel));
    const projection=async(channel,head)=>{
      const expected=sqlOracle(channel);
      assert.equal(expected[0],head);
      assert.deepEqual(stored(channel),expected);
      const [row]=(await sdk("reader").read({read:"Channel",select:["id","head","source","credit","headline","captured"]})).rows.filter(r=>r.id===id(channel));
      assert.deepEqual([row.head,row.source,row.credit,row.headline,row.captured?.slice(0,10)??null],[id(expected[0]),id(expected[1]),expected[2],expected[3],expected[4]]);
      assert.equal(expected.every(x=>x===null)||expected.every(x=>x!==null),true);
    };
    const edition=(n,p,t)=>assert.deepEqual(JSON.parse(f.sql("SELECT json_build_array(preview_id,to_char(issue_time AT TIME ZONE 'UTC','YYYY-MM-DD')) FROM ${S}.edition WHERE id="+n)),[p,t]);
    await projection(1,202); await projection(2,304);
    const denied=await sdk("reader").bundle({atomic:[{apply:"Scan.hold",target:{ids:[id(202)]}}]},{key:"projection-reader-denied"});
    assert.equal(denied.ok,false); await projection(1,202);
    const rollback=await sdk("steward").bundle({atomic:[
      {apply:"Scan.destroy",target:{ids:[id(202)]}},
      {apply:"Edition.reissue",target:{ids:[id(20)]}}
    ]},{key:"projection-rollback"});
    assert.equal(rollback.ok,false);
    assert.equal(f.sql("SELECT count(*) FROM ${S}.scan WHERE id=202"),"1");
    await projection(1,202); edition(20,202,"2026-03-04");
    await apply("Edition.suspend",20,1);await projection(1,102);edition(20,202,"2026-03-04");
    await apply("Edition.reissue",20,2);await projection(1,202);edition(20,202,"2026-03-04");
    const before=stored(1);
    await apply("Scan.hold",102,3);await projection(1,202);assert.deepEqual(stored(1),before);edition(10,101,"2026-03-03");
    await apply("Scan.retrieve",102,4);await projection(1,202);edition(10,102,"2026-03-03");
    await apply("Scan.hold",202,5);await projection(1,102);edition(20,201,"2026-03-04");
    await apply("Scan.retrieve",202,6);await projection(1,202);edition(20,202,"2026-03-04");
    await apply("Scan.destroy",202,7);await projection(1,102);edition(20,201,"2026-03-02");
    assert.equal(f.sql("SELECT count(*) FROM ${S}.scan WHERE id=202"),"0");
    await apply("Edition.shred",20,8);await projection(1,102);
    assert.equal(f.sql("SELECT count(*) FROM ${S}.scan WHERE edition_id=20"),"0");
    await apply("Scan.hold",304,9);await projection(2,303);edition(30,303,"2026-04-04");
    assert.equal(f.sql("SELECT id FROM ${S}.scan WHERE edition_id=30 AND available ORDER BY captured DESC LIMIT 1"),"302");
    await apply("Scan.retrieve",304,10);await projection(2,304);
    await apply("Scan.destroy",304,11);await projection(2,303);edition(30,303,"2026-04-01");
    assert.equal(f.sql("SELECT count(*) FROM ${S}.scan WHERE id=304"),"0");
    assert.equal(f.sql("SELECT id FROM ${S}.scan WHERE edition_id=30 AND available ORDER BY captured DESC LIMIT 1"),"302");
    assert.equal(f.sql("SELECT count(*) FROM ${S}.scan_register WHERE id IN (101,105,140,192)"),"4");
    await apply("Edition.shred",10,12);await projection(1,null);
    await projection(2,303);
    await apply("Edition.shred",30,13);await projection(2,null);
  }finally{await f.stop();}
});
