// Independent search lifecycle with actual generated SDK and PostgreSQL, no worker.
import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
import {join} from "node:path";
import {after,test} from "node:test";
import {connect} from "../sdk/index.ts";
import {cleanupTemp,root,startFixture} from "../test-support/service-fixture.mjs";

const definition=readFileSync(join(root,"product/tests/fixtures/ordinary-restoration-exhibits/app.aip"),"utf8");
const seed="INSERT INTO ${S}.keeper(id,supervisor) VALUES (1,false),(2,true),(3,false)";
after(cleanupTemp);
for(const wire of ["decimal","safe"]){
  test(`restoration exhibit search follows committed edits and parent visibility (${wire})`,{timeout:120_000},async()=>{
    const f=await startFixture({definition,seed,wire,actors:{author:1,supervisor:2,visitor:3},sdkImport:join(root,"product/sdk/index.ts")});
    try{
      const id=n=>wire==="safe"?n:String(n);
      const {contract}=await import(join(f.dir,"binding.ts"));
      assert.equal(contract.fingerprint,f.serviceFingerprint);
      // Each independent query uses a fresh SDK: no stale cross-client cache.
      const sdk=subject=>connect(f.base,f.tokens[subject],contract);
      let n=0;
      const bundle=(subject,atomic)=>sdk(subject).bundle({atomic},{key:"exhibit-"+(++n)});
      const successful=async(subject,request)=>{
        const r=await bundle(subject,[request]);assert.equal(r.ok,true,JSON.stringify(r));return r;
      };
      const create=async(title,summary)=>{
        const exhibit=(await successful("author",{create:"Exhibit",values:{owner:id(1),title,published:false,screened:false,retired:false}})).created[0].id;
        const note=(await successful("author",{create:"ConservationNote",values:{exhibit,writer:id(1),summary,released:false,revision:0}})).created[0].id;
        await successful("author",{apply:"ConservationNote.release",target:{ids:[note]}});
        return {exhibit,note};
      };
      const apply=(subject,name,target,rest={})=>successful(subject,{apply:name,target:{ids:[target]},...rest});
      const search=async(subject,resource,field,term)=>{
        const r=await sdk(subject).read({read:resource,select:["id",field],filter:[{field,op:"contains",value:term}],sort:[{field:"id",dir:"asc"}]});
        const actual=r.rows.map(x=>[x.id,x[field]]);
        // Independent oracle reads the stored rows without service policy or
        // SQL substring filters, then checks visible scope and literal JS includes.
        const subjects={author:1,supervisor:2,visitor:3};
        const actor=subjects[subject];
        const db=JSON.parse(f.sql(resource==="Exhibit"
          ? "SELECT coalesce(json_agg(json_build_array(e.id,e.title,e.owner_id,e.published,e.screened,true,e.retired) ORDER BY e.id),'[]') FROM ${S}.exhibit e"
          : "SELECT coalesce(json_agg(json_build_array(n.id,n.summary,e.owner_id,e.published,e.screened,n.released,e.retired) ORDER BY n.id),'[]') FROM ${S}.conservation_note n JOIN ${S}.exhibit e ON e.id=n.exhibit_id"));
        const oracle=db.filter(([_,value,owner,published,screened,released,retired])=>value.includes(term)&&(!retired||(resource!=="Exhibit"&&actor===2))&&(!screened||actor===2)&&(owner===actor||actor===2||(published&&released))).map(([row,value])=>[id(row),value]);
        assert.deepEqual(actual,oracle,JSON.stringify({subject,resource,field,term}));
        return actual;
      };
      const titles=(subject,term)=>search(subject,"Exhibit","title",term);
      const notes=(subject,term)=>search(subject,"ConservationNote","summary",term);
      const specimen=await create("Bronze patina folio","Copper analysis recorded in spring");
      const exhibit=specimen.exhibit,note=specimen.note;
      assert.deepEqual(await titles("author","Bronze"),[[exhibit,"Bronze patina folio"]]);
      assert.deepEqual(await titles("visitor","Bronze"),[]);
      assert.deepEqual(await notes("author","spring"),[[note,"Copper analysis recorded in spring"]]);
      assert.deepEqual(await notes("visitor","spring"),[]);
      assert.equal(f.sql("SELECT published IS FALSE FROM ${S}.exhibit WHERE id="+exhibit),"t");
      const deny=await bundle("visitor",[{apply:"Exhibit.display",target:{ids:[exhibit]}}]);
      assert.equal(deny.ok,false);
      assert.equal(f.sql("SELECT published IS FALSE FROM ${S}.exhibit WHERE id="+exhibit),"t");
      await apply("author","Exhibit.display",exhibit);
      assert.deepEqual(await titles("visitor","Bronze"),[[exhibit,"Bronze patina folio"]]);
      assert.deepEqual(await notes("visitor","spring"),[[note,"Copper analysis recorded in spring"]]);
      await apply("author","ConservationNote.revise",note,{values:{summary:"Copper analysis recorded in autumn"},expect:{revision:0}});
      assert.equal(f.sql("SELECT revision FROM ${S}.conservation_note WHERE id="+note),"1");
      assert.equal(f.sql("SELECT summary FROM ${S}.conservation_note WHERE id="+note),"Copper analysis recorded in autumn");
      assert.deepEqual(await notes("visitor","spring"),[]);
      assert.deepEqual(await notes("visitor","autumn"),[[note,"Copper analysis recorded in autumn"]]);
      const stale=await bundle("author",[{apply:"ConservationNote.revise",target:{ids:[note]},values:{summary:"stale"},expect:{revision:0}}]);
      assert.equal(stale.ok,false);
      assert.deepEqual(await notes("visitor","autumn"),[[note,"Copper analysis recorded in autumn"]]);
      const forbidden=await bundle("author",[{apply:"Exhibit.screen",target:{ids:[exhibit]}}]);assert.equal(forbidden.ok,false);assert.equal(f.sql("SELECT screened IS FALSE FROM ${S}.exhibit WHERE id="+exhibit),"t");
      await apply("supervisor","Exhibit.screen",exhibit);
      assert.equal(f.sql("SELECT screened FROM ${S}.exhibit WHERE id="+exhibit),"t");
      assert.deepEqual(await titles("visitor","Bronze"),[]);
      assert.deepEqual(await notes("visitor","autumn"),[]);
      assert.deepEqual(await titles("author","Bronze"),[]);
      assert.deepEqual(await notes("author","autumn"),[]);
      assert.deepEqual(await titles("supervisor","Bronze"),[[exhibit,"Bronze patina folio"]]);
      assert.deepEqual(await notes("supervisor","autumn"),[[note,"Copper analysis recorded in autumn"]]);
      await apply("supervisor","Exhibit.restore",exhibit);
      assert.deepEqual(await titles("visitor","Bronze"),[[exhibit,"Bronze patina folio"]]);
      assert.deepEqual(await notes("visitor","autumn"),[[note,"Copper analysis recorded in autumn"]]);
      // Imported/logically retired data can still exist in storage. It must
      // not be searchable by its former author or an ordinary reader; the
      // supervisor retains explicit inspection access to the stored note.
      await apply("supervisor","Exhibit.retire",exhibit);
      assert.equal(f.sql("SELECT retired FROM ${S}.exhibit WHERE id="+exhibit),"t");
      assert.equal(f.sql("SELECT count(*) FROM ${S}.conservation_note WHERE id="+note),"1");
      for(const who of ["author","visitor"]){assert.deepEqual(await titles(who,"Bronze"),[]);assert.deepEqual(await notes(who,"autumn"),[]);}
      assert.deepEqual(await titles("supervisor","Bronze"),[]);
      assert.deepEqual(await notes("supervisor","autumn"),[[note,"Copper analysis recorded in autumn"]]);
      await apply("supervisor","Exhibit.remove",exhibit);
      for (const who of ["author","visitor","supervisor"]){
        assert.deepEqual(await titles(who,"Bronze"),[]);
        assert.deepEqual(await notes(who,"autumn"),[]);
      }
      assert.equal(f.sql("SELECT count(*) FROM ${S}.exhibit WHERE id="+exhibit),"0");
      assert.equal(f.sql("SELECT count(*) FROM ${S}.conservation_note WHERE id="+note),"0");

      // The direct physical transition is also supported without a retention stage.
      const direct=await create("Discarded reference","discarded sample");
      await apply("author","Exhibit.display",direct.exhibit);
      await apply("supervisor","Exhibit.remove",direct.exhibit);
      assert.deepEqual(await titles("author","Discarded"),[]);
      assert.deepEqual(await notes("visitor","discarded"),[]);
      assert.equal(f.sql("SELECT count(*) FROM ${S}.exhibit WHERE id="+direct.exhibit),"0");
      assert.equal(f.sql("SELECT count(*) FROM ${S}.conservation_note WHERE id="+direct.note),"0");

      const literal=await create("Silver 80% restored","join A_B seam");
      await apply("author","Exhibit.display",literal.exhibit);
      const wildcardDecoy=await create("Tin 80X restored","join AXB seam");
      await apply("author","Exhibit.display",wildcardDecoy.exhibit);
      const matchedTitle=[[literal.exhibit,"Silver 80% restored"]];
      const matchedNote=[[literal.note,"join A_B seam"]];
      assert.deepEqual(await titles("visitor","Silver"),matchedTitle);
      assert.deepEqual(await titles("visitor","silver"),[]);
      assert.deepEqual(await titles("visitor","80%"),matchedTitle);
      assert.deepEqual(await titles("visitor","%"),matchedTitle);
      assert.deepEqual(await notes("visitor","A_B"),matchedNote);
      assert.deepEqual(await notes("visitor","_"),matchedNote);
      assert.deepEqual(await notes("visitor","AXB"),[[wildcardDecoy.note,"join AXB seam"]]);
      assert.deepEqual(await notes("visitor","AxB"),[]);
      assert.deepEqual(await titles("visitor","restored Silver"),[]);
      assert.deepEqual(await notes("visitor","seam join"),[]);
      await f.restart();
      assert.deepEqual(await titles("visitor","Silver"),matchedTitle);
      assert.deepEqual(await notes("visitor","A_B"),matchedNote);
      assert.deepEqual(await titles("visitor","Bronze"),[]);
      assert.equal(f.sql("SELECT count(*) FROM ${S}.exhibit"),"2");
      assert.equal(f.sql("SELECT count(*) FROM ${S}.conservation_note"),"2");
    }finally{await f.stop();}
  });
}
