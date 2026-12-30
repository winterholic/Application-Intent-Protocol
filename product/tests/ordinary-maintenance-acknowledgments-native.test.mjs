// Independent actual generated Python SDK HTML view + PostgreSQL cutoff oracle.
import assert from "node:assert/strict";
import {spawn} from "node:child_process";
import {once} from "node:events";
import {readFileSync} from "node:fs";
import {join} from "node:path";
import {createInterface} from "node:readline";
import {after,test} from "node:test";
import {connect} from "../sdk/index.ts";
import {cleanupTemp,root,startFixture} from "../test-support/service-fixture.mjs";
const dir=join(root,"product/tests/fixtures/ordinary-maintenance-acknowledgments");
const definition=readFileSync(join(dir,"app.aip"),"utf8");
const S="${S}";
const now="2026-12-30T12:00:00+00:00", fresh="2026-12-30T11:00:00Z", old="2026-11-30T12:00:00Z", cutoff="2026-12-23T12:00:00Z";
const seed=[
  "INSERT INTO ${S}.mechanic(id) VALUES(1),(2)",
  `INSERT INTO ${S}.board(id,title,last_event_at) VALUES(1,'Hydraulic bay','${fresh}'),(2,'Electrical bay','${fresh}'),(3,'Archive cabinet','${old}'),(4,'Empty store',NULL),(5,'Boundary shift','${cutoff}'),(6,'Air monitor','${fresh}'),(7,'Equal mark','${fresh}')`,
  `INSERT INTO ${S}.bulletin(id,board_id,title,updated_at) VALUES
  (101,1,'Fresh & visible','${fresh}'),(102,1,'Acknowledged','${fresh}'),(103,1,'Old marker','${fresh}'),(104,1,'Outdated item','${old}'),(105,1,'Exactly boundary','${cutoff}'),
  (201,2,'Cleared board item','${fresh}'),(202,2,'Specific marker wins','${fresh}'),(301,3,'Outdated cabinet record','${old}'),(501,5,'Boundary item','${cutoff}'),(601,6,'Stale board item','${fresh}'),(701,7,'Board mark is not a clear','${fresh}')`
].join(";")+";";
after(cleanupTemp);
async function launch(f,wire,subject,days){
  const child=spawn("python3",["-B",join(dir,"view.py")],{cwd:f.dir,env:{...process.env,PYTHONDONTWRITEBYTECODE:"1",PYTHONPATH:[f.dir,join(root,"product/python")].join(":"),AIP_TEST_BASE:f.base,AIP_TEST_VIEW_TOKEN:subject?f.tokens[subject]:"",AIP_TEST_WIRE:wire,AIP_TEST_VIEW_NOW:now,AIP_TEST_TRACKING_DAYS:days===undefined?undefined:String(days)},stdio:["ignore","pipe","pipe"]});
  let stderr="";
  child.stderr.setEncoding("utf8");child.stderr.on("data",chunk=>{stderr+=chunk;});
  const lines=createInterface({input:child.stdout});
  let timer;
  const stop=async()=>{
    lines.close();
    if(child.exitCode===null&&child.signalCode===null){
      const stopped=once(child,"exit");child.kill("SIGTERM");await stopped;
    }
  };
  try{
    const data=await Promise.race([once(lines,"line").then(([line])=>JSON.parse(line)),once(child,"error").then(([err])=>{throw err;}),once(child,"exit").then(([code])=>{throw new Error("view exited "+code+": "+stderr);}),new Promise((_,reject)=>{timer=setTimeout(()=>reject(new Error("UI startup timeout: "+stderr)),10000);})]);
    return {base:"http://127.0.0.1:"+data.port,stop};
  }catch(error){await stop();throw error;}finally{clearTimeout(timer);}
}
function parseHtml(text){
  assert.ok(text.startsWith("<ul>")&&text.endsWith("</ul>"),"expected actual list markup");
  const rows=[...text.matchAll(/<li data-id="([0-9]+)" class="(unread|read)">([^<]*)<\/li>/g)].map(m=>[Number(m[1]),m[2]]);
  assert.equal(new Set(rows.map(r=>r[0])).size,rows.length);
  assert.equal((text.match(/<li /g)||[]).length,rows.length);
  return rows;
}
for(const wire of ["decimal","safe"]){
  test(`independent maintenance acknowledgments render cutoff and private scope (${wire})`,{timeout:120_000},async()=>{
    const f=await startFixture({definition,seed,wire,actors:{primary:1,other:2},sdkImport:join(root,"product/sdk/index.ts")});
    const hosts=[];
    try{
      const id=n=>wire==="safe"?n:String(n);
      const {contract}=await import(join(f.dir,"binding.ts"));
      const sdk=who=>connect(f.base,f.tokens[who],contract);
      const create=async(who,resource,values,key)=>{
        const r=await sdk(who).bundle({atomic:[{create:resource,values}]},{key});assert.equal(r.ok,true,JSON.stringify(r));
      };
      await create("primary","BulletinSeen",{viewer:id(1),bulletin:id(102),acknowledged_at:now},"ack-fresh");
      await create("primary","BulletinSeen",{viewer:id(1),bulletin:id(103),acknowledged_at:"2026-12-30T09:00:00Z"},"ack-stale");
      await create("primary","BulletinSeen",{viewer:id(1),bulletin:id(202),acknowledged_at:"2026-12-30T09:00:00Z"},"specific-stale");
      await create("primary","BoardSeen",{viewer:id(1),board:id(2),acknowledged_at:now,cleared_at:now},"board-clear");
      await create("primary","BoardSeen",{viewer:id(1),board:id(6),acknowledged_at:"2026-12-30T09:00:00Z",cleared_at:null},"board-stale");
      await create("primary","BoardSeen",{viewer:id(1),board:id(7),acknowledged_at:fresh,cleared_at:null},"board-equal");
      await create("other","BoardSeen",{viewer:id(2),board:id(1),acknowledged_at:now,cleared_at:now},"private-board");
      await create("other","BulletinSeen",{viewer:id(2),bulletin:id(101),acknowledged_at:now},"private-other");
      const deny=await sdk("primary").bundle({atomic:[{create:"BulletinSeen",values:{viewer:id(2),bulletin:id(105),acknowledged_at:now}}]},{key:"denied-foreign"});
      assert.equal(deny.ok,false);
      const visible=await sdk("primary").read({read:"BulletinSeen",select:["bulletin"],sort:[{field:"id",dir:"asc"}]});
      assert.deepEqual(visible.rows.map(r=>r.bulletin),[102,103,202].map(id));
      assert.equal(f.sql("SELECT count(*) FROM ${S}.bulletin_seen"),"4");
      assert.equal(f.sql("SELECT count(*) FROM ${S}.board_seen"),"4");
      const scopedBoards=await sdk("primary").read({read:"BoardSeen",select:["board"],sort:[{field:"id",dir:"asc"}]});
      assert.deepEqual(scopedBoards.rows.map(r=>r.board),[2,6,7].map(id));
      const anonymous=connect(f.base,null,contract);
      assert.deepEqual((await anonymous.read({read:"BulletinSeen",select:["bulletin"]})).rows,[]);
      assert.deepEqual((await anonymous.read({read:"BoardSeen",select:["board"]})).rows,[]);
      const readBoardOracle=(board,subject,days)=>JSON.parse(f.sql(`SELECT coalesce(json_agg(json_build_array(b.id,CASE WHEN ${subject??0}=0 OR ${days}=0 OR b.updated_at < TIMESTAMPTZ '${now}' - interval '${days} days' THEN 'read' WHEN coalesce(s.acknowledged_at,l.cleared_at) IS NULL OR b.updated_at > coalesce(s.acknowledged_at,l.cleared_at) THEN 'unread' ELSE 'read' END) ORDER BY b.id),'[]')
        FROM ${S}.bulletin b LEFT JOIN ${S}.bulletin_seen s ON s.bulletin_id=b.id AND s.viewer_id=${subject??0}
        LEFT JOIN ${S}.board_seen l ON l.board_id=b.board_id AND l.viewer_id=${subject??0}
        WHERE b.board_id=${board}`));
      const listOracle=(subject,days)=>JSON.parse(f.sql(`SELECT json_agg(json_build_array(b.id,CASE WHEN ${subject??0}=0 OR ${days}=0 OR b.last_event_at IS NULL OR b.last_event_at < TIMESTAMPTZ '${now}' - interval '${days} days' THEN 'read'
        WHEN l.acknowledged_at IS NULL THEN CASE WHEN b.last_event_at > TIMESTAMPTZ '${now}' - interval '${days} days' THEN 'unread' ELSE 'read' END
        WHEN b.last_event_at > l.acknowledged_at THEN 'unread' ELSE 'read' END) ORDER BY b.id)
        FROM ${S}.board b LEFT JOIN ${S}.board_seen l ON l.board_id=b.id AND l.viewer_id=${subject??0}`));
      const view=async(subject,days)=>{
        const host=await launch(f,wire,subject,days);hosts.push(host);return host;
      };
      const route=async(host,path)=>{
        const r=await fetch(host.base+path);assert.equal(r.status,200,path);
        assert.match(r.headers.get("content-type"),/text\/html/);
        return r.text();
      };
      const primary=await view("primary",undefined);
      const first=await route(primary,"/board/1");
      assert.ok(first.includes("Fresh &amp; visible"));
      assert.deepEqual(parseHtml(first),[[101,"unread"],[102,"read"],[103,"unread"],[104,"read"],[105,"unread"]]);
      assert.deepEqual(parseHtml(first),readBoardOracle(1,1,7));
      const cleared=parseHtml(await route(primary,"/board/2"));
      assert.deepEqual(cleared,[[201,"read"],[202,"unread"]]);
      assert.deepEqual(cleared,readBoardOracle(2,1,7));
      assert.deepEqual(parseHtml(await route(primary,"/board/3")),readBoardOracle(3,1,7));
      assert.deepEqual(parseHtml(await route(primary,"/board/4")),[]);
      assert.deepEqual(parseHtml(await route(primary,"/board/5")),[[501,"unread"]]);
      assert.deepEqual(parseHtml(await route(primary,"/board/6")),[[601,"unread"]]);
      assert.deepEqual(parseHtml(await route(primary,"/board/7")),[[701,"unread"]]);
      for(const board of [5,6,7]){assert.deepEqual(parseHtml(await route(primary,"/board/"+board)),readBoardOracle(board,1,7));}
      const index=parseHtml(await route(primary,"/"));
      assert.deepEqual(index,[[1,"unread"],[2,"read"],[3,"read"],[4,"read"],[5,"read"],[6,"unread"],[7,"read"]]);
      assert.deepEqual(index,listOracle(1,7));
      const other=await view("other",7);
      assert.deepEqual(parseHtml(await route(other,"/board/1")),readBoardOracle(1,2,7));
      assert.deepEqual(parseHtml(await route(other,"/")),listOracle(2,7));
      const guest=await view(null,7);
      assert.deepEqual(parseHtml(await route(guest,"/board/1")),readBoardOracle(1,null,7));
      assert.deepEqual(parseHtml(await route(guest,"/")),listOracle(null,7));
      const disabled=await view("primary",0);
      assert.deepEqual(parseHtml(await route(disabled,"/board/1")),readBoardOracle(1,1,0));
      assert.deepEqual(parseHtml(await route(disabled,"/board/2")),readBoardOracle(2,1,0));
      assert.deepEqual(parseHtml(await route(disabled,"/")),listOracle(1,0));
    }finally{
      const stopped=await Promise.allSettled(hosts.map(host=>host.stop()));
      try { assert.ok(stopped.every(result=>result.status==="fulfilled")); }
      finally { await f.stop(); }
    }
  });
}
