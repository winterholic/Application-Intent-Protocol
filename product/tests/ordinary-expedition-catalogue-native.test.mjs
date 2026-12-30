// Independent UUID public catalogue, count-only release and role lifecycle.
import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
import {join} from "node:path";
import {after,test} from "node:test";
import {cleanupTemp,root,startFixture,run,binary} from "../test-support/service-fixture.mjs";
import {connect} from "../sdk/index.ts";
import {pythonRun,sdkEntry} from "./final-support.mjs";
const definition=readFileSync(join(root,"product/tests/fixtures/ordinary-expedition-catalogue/app.aip"),"utf8");
const uuid=(prefix,n)=>prefix+"0000000-0000-4000-8000-"+String(n).padStart(12,"0");
const guide=n=>uuid("1",n), report=n=>uuid("2",n), response=n=>uuid("3",n);
const roles=["SCOUT","SCOUT","KEEPER","WARDEN","SCOUT","SCOUT"];
const region=["RIDGE","WOODS","BOG"];
const timestamp="2026-10-14T03:00:00Z";
const guideValues=roles.map((role,i)=>"('"+guide(i+1)+"','"+role+"',"+(i===4?"true":i===5?"NULL":"false")+",'"+timestamp+"','"+timestamp+"')").join(",");
const reportValues=Array.from({length:15},(_,i)=>"('"+report(i+1)+"','Traverse "+(i+1)+"','"+region[i%3]+"',"+(i<3?20:Math.max(0,18-i)) +","+(i===13?"true":i===14?"NULL":"false")+",'"+timestamp+"','"+timestamp+"')").join(",");
const endorsements=[];
for(let i=1;i<=15;i++){
  endorsements.push([1,i],[2,i]);
  if(i>3&&i%2===0)endorsements.push([3,i]);
  if(i%4===0)endorsements.push([5,i]);
}
const endorsementValues=endorsements.map(([g,r],i)=>"('"+response(i+1)+"','"+guide(g)+"','"+report(r)+"','"+timestamp+"')").join(",");
const seed="INSERT INTO ${S}.guide(id,responsibility,paused,joined_at,changed_at) VALUES "+guideValues+"; INSERT INTO ${S}.trek_report(id,trail_label,district,sightings,archived,surveyed_at,revised_at) VALUES "+reportValues+"; INSERT INTO ${S}.trail_endorsement(id,guide_id,report_id,recorded_at) VALUES "+endorsementValues;
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("independent expedition catalogue and role lifecycle ("+wire+")",{timeout:120000},async()=>{
  const f=await startFixture({definition,seed,wire,actors:{scout:guide(1),other:guide(2),keeper:guide(3),warden:guide(4),paused:guide(5),unknown:guide(6)},unboundSubjects:["unbound"],sdkImport:sdkEntry});
  try{
    const checked=JSON.parse(run(binary,["service","check",f.appPath]));
    assert.equal(checked.ok,true);assert.ok(checked.advisories.some(a=>a.code==="DEF.ADVISORY_PUBLIC_COUNT"));
    const {contract}=await import(join(f.dir,"binding.ts"));
    const client=(who,base=f.base)=>connect(base,who===null?null:f.tokens[who],contract);
    const query={read:"TrekReport",select:["id","trailLabel","district","sightings","endorsements"],sort:[{field:"sightings",dir:"desc"},{field:"id",dir:"asc"}]};
    const stored=(name)=>JSON.parse(f.sql("SELECT COALESCE(json_agg(t ORDER BY id),'[]') FROM ${S}."+name+" t"));
    const snapshot=()=>[stored("guide"),stored("trek_report"),stored("trail_endorsement")];
    const oracle=(district=null)=>JSON.parse(f.sql("SELECT COALESCE(json_agg(json_build_object('id',id,'trailLabel',trail_label,'district',district,'sightings',sightings,'endorsements',endorsements) ORDER BY sightings DESC,id),'[]') FROM (SELECT r.id,r.trail_label,r.district,r.sightings,(SELECT count(*) FROM ${S}.trail_endorsement e WHERE e.report_id=r.id) endorsements FROM ${S}.trek_report r WHERE r.archived=false"+(district?" AND district='"+district+"'":"")+") report"));
    const read=async(who,q=query,base=f.base)=>(await client(who,base).read(q)).rows;
    const data=oracle();
    assert.equal(data.length,13);
    assert.deepEqual(await read(null),data);
    assert.deepEqual(await read("scout"),data);
    assert.deepEqual(await read("other"),data);
    for(const who of ["paused","unknown"])assert.deepEqual(await read(who),[]);
    for(const district of region){
      const filter=[{field:"district",op:"eq",value:district}];
      assert.deepEqual(await read(null,{...query,filter}),oracle(district));
      assert.deepEqual(await read("scout",{...query,filter}),oracle(district));
    }
    assert.ok(!data.some(r=>[report(14),report(15)].includes(r.id)));
    const reactionQuery={read:"TrailEndorsement",select:["id","guide","report"],sort:[{field:"id",dir:"asc"}]};
    for(const who of ["scout","other","keeper"]){
      const rows=await read(who,reactionQuery);
      const expected=JSON.parse(f.sql("SELECT COALESCE(json_agg(json_build_object('id',id,'guide',guide_id,'report',report_id) ORDER BY id),'[]') FROM ${S}.trail_endorsement WHERE guide_id='"+({scout:guide(1),other:guide(2),keeper:guide(3)})[who]+"'"));
      assert.deepEqual(rows,expected);
    }
    for(const who of [null,"paused","unknown"])assert.deepEqual(await read(who,reactionQuery),[]);
    const score=r=>r.sightings*2+r.endorsements*3;
    const rank=rows=>rows.map(r=>({id:r.id,score:score(r)})).sort((a,b)=>b.score-a.score||a.id.localeCompare(b.id));
    const independent=JSON.parse(f.sql("SELECT json_agg(json_build_object('id',id,'score',score) ORDER BY score DESC,id) FROM (SELECT r.id,r.sightings*2+(SELECT count(*) FROM ${S}.trail_endorsement e WHERE e.report_id=r.id)*3 AS score FROM ${S}.trek_report r WHERE r.archived=false) ranked"));
    assert.deepEqual(rank(await read(null)),independent);
    assert.deepEqual(rank(await read("scout")),independent);
    assert.deepEqual(independent.slice(0,3).map(x=>x.id),[report(1),report(2),report(3)]);
    assert.equal(new Set(independent.slice(0,3).map(x=>x.score)).size,1);
    // Stable UUID tie break, complete cursor traversal on both guest/member.
    for(const who of [null,"scout"]){
      const rows=[];let after;
      for(let page=0;page<4;page++){
        const got=await read(who,{...query,limit:5,...(after?{after}:{})});
        rows.push(...got);if(got.length<5)break;
        after={id:got.at(-1).id,sightings:got.at(-1).sightings};
      }
      assert.deepEqual(rows,data);assert.equal(new Set(rows.map(r=>r.id)).size,13);
    }
    const py=pythonRun(f,`
q=json.loads(os.environ["Q"])
print(json.dumps(client.read(q)))
`,{token:"scout",env:{Q:JSON.stringify(query)}});
    assert.deepEqual(py,data);
    const aggregate=async(who,district,base=f.base)=>client(who,base).aggregate({aggregate:"TrekReport.districtSightings",input:{district}});
    const summed=d=>Number(f.sql("SELECT COALESCE(sum(sightings),0) FROM ${S}.trek_report WHERE archived=false AND district='"+d+"'"));
    for(const district of region)for(const who of ["keeper","warden"])assert.equal(await aggregate(who,district),summed(district));
    const denied=async(fn)=>assert.rejects(fn,error=>error?.code==="WIRE.ACCESS_DENIED");
    for(const who of [null,"scout","other","paused","unknown"])await denied(()=>aggregate(who,"RIDGE"));
    const second=await f.addInstance();
    try{
      const roleQuery={read:"Guide",select:["id","responsibility","paused"],sort:[{field:"id",dir:"asc"}]};
      assert.deepEqual((await read("scout",roleQuery)).map(r=>r.id),[guide(1)]);
      assert.equal((await read("keeper",roleQuery)).length,6);
      const before=snapshot(), patch=(who,id,role,key,base=f.base)=>client(who,base).bundle({atomic:[{apply:"Guide.appoint",target:{ids:[id]},values:{responsibility:role}}]},{key});
      for(const who of ["scout","other","keeper","paused"]){
        const bad=await patch(who,guide(1),"WARDEN","deny-"+who);
        assert.equal(bad.ok,false);assert.deepEqual(snapshot(),before);
      }
      const paused=await patch("warden",guide(5),"KEEPER","paused-appoint");
      assert.equal(paused.ok,false);assert.deepEqual(snapshot(),before);
      const enumBad=(await f.post("/apply",{request:{atomic:[{apply:"Guide.appoint",target:{ids:[guide(1)]},values:{responsibility:"UNKNOWN"}}]},key:"bad-responsibility"},{token:"warden"})).body;
      assert.equal(enumBad.ok,false);assert.deepEqual(snapshot(),before);
      await denied(()=>aggregate("scout","RIDGE",second.base));
      const promoted=await patch("warden",guide(1),"KEEPER","promote");
      assert.equal(promoted.ok,true);
      assert.equal(await aggregate("scout","RIDGE",second.base),summed("RIDGE"));
      assert.equal((await read("scout",roleQuery,second.base)).length,6);
      const demoted=await patch("warden",guide(1),"SCOUT","demote",second.base);
      assert.equal(demoted.ok,true);
      await denied(()=>aggregate("scout","RIDGE"));
      assert.deepEqual((await read("scout",roleQuery)).map(r=>r.id),[guide(1)]);
      const deleteBefore=snapshot(), archive=(who,key)=>client(who).bundle({atomic:[{apply:"TrekReport.archive",target:{ids:[report(1)]}}]},{key});
      for(const who of ["scout","paused"]){
        const refused=await archive(who,"archive-deny-"+who);
        assert.equal(refused.ok,false);assert.deepEqual(snapshot(),deleteBefore);
      }
      assert.equal((await archive("keeper","archive-ok")).ok,true);
      const after=snapshot();
      assert.deepEqual(after[0],deleteBefore[0]);assert.deepEqual(after[2],deleteBefore[2]);
      assert.equal(after[1].find(r=>r.id===report(1)).archived,true);
      assert.deepEqual(await read(null),oracle());
      assert.deepEqual(await read("scout",query,second.base),oracle());
      assert.deepEqual(rank(await read(null)).slice(0,2).map(r=>r.id),[report(2),report(3)]);
      assert.ok(!rank(await read(null)).some(r=>r.id===report(1)));
      assert.equal(await aggregate("keeper","RIDGE",second.base),summed("RIDGE"));
      assert.equal((await archive("keeper","archive-repeat")).ok,false);assert.deepEqual(snapshot(),after);
    }finally{await second.stop()}
  }finally{await f.stop()}
});

