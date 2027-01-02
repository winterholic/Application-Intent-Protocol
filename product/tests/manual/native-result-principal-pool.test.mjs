// Actual signed-JWT product server; independent result checks must not
// wait on a second checkout while a max-one business pool is held.
import assert from "node:assert/strict";
import { after, test } from "node:test";
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import { setTimeout as delay } from "node:timers/promises";
import { binary, cleanupTemp, run, startFixture } from "../../test-support/service-fixture.mjs";
import { requireTestDatabase } from "../../test-support/postgres-guard.mjs";

const database = requireTestDatabase().raw;
const definition = `
resource Member { fields { id: Id } }
actor Member
resource Project {
  fields { id: Id; owner: Member; archived: Bool }
  rows read when owner = actor
  expose read { select id,archived; sort id; budget { rows 10; depth 1; cost 100; deadline 1s } }
  transition archive { allow owner = actor; from archived = false; to archived = true }
  expose apply archive { target id; bulk maxRows 1 }
}
predicate owns(m: Member, p: Project) = p.owner = m
predicate isArchived(p: Project) = p.archived = true
operation read inspectProject {
  input { project: Project.Id }
  output { archived: Bool }
  allow owns(actor, this)
  effect none
  deadline 2s
  native keyed Project { key project = id; predicate archived = isArchived }
}
`;

after(cleanupTemp);

async function locker(schema, table) {
  assert.match(schema, /^aip_sem_[0-9a-f]{24}$/u);
  assert.ok(["project", "aip_idem", "aip_principals"].includes(table));
  const child = spawn("psql", [database, "-X", "-qAt", "-v", "ON_ERROR_STOP=1"], { stdio: ["pipe","pipe","pipe"] });
  const lines = [];
  let stderr = "";
  createInterface({ input: child.stdout }).on("line", line => lines.push(line));
  child.stderr.on("data", chunk => { stderr += String(chunk); });
  const exited = new Promise(resolve => child.once("exit", (code,signal) => resolve({code,signal})));
  async function waitLine(predicate) {
    const end = Date.now() + 4000;
    while (Date.now() < end) {
      const line = lines.find(predicate);
      if (line !== undefined) return line;
      if (child.exitCode !== null) throw new Error("owned locker exited: " + stderr);
      await delay(5);
    }
    throw new Error("owned locker marker missing: " + stderr);
  }
  try {
    child.stdin.write(`SELECT pg_backend_pid(); BEGIN; SET LOCAL lock_timeout='1s'; LOCK TABLE ${schema}.${table} IN ACCESS EXCLUSIVE MODE; SELECT 'held';\n`);
    const pid = Number(await waitLine(line => /^\d+$/u.test(line)));
    await waitLine(line => line === "held");
    return {
      pid,
      async release() {
        child.stdin.write("COMMIT; SELECT 'released';\n\\q\n");
        await waitLine(line => line === "released");
        const result = await exited;
        assert.equal(result.code, 0, stderr);
      },
      async abort() { if (child.exitCode === null && child.signalCode === null) child.kill("SIGKILL"); await exited; },
    };
  } catch (error) {
    child.kill("SIGKILL");
    await exited;
    throw error;
  }
}

async function blocked(f, holder, table) {
  assert.ok(Number.isSafeInteger(holder) && holder > 0);
  const end = Date.now() + 750;
  while (Date.now() < end) {
    const answer = f.sql(`SELECT pid FROM pg_stat_activity
     WHERE datname=current_database() AND ${holder}=ANY(pg_blocking_pids(pid))
     AND wait_event_type='Lock' AND position('${f.schema}.${table}' in replace(query,'"',''))>0 AND query NOT LIKE 'LOCK TABLE%'`);
    if (answer) {
      const rows = answer.split("\n").map(Number);
      assert.equal(rows.length, 1, "one actual waiting backend");
      assert.ok(rows[0] > 0 && rows[0] !== holder);
      return rows[0];
    }
    await delay(5);
  }
  throw new Error("owned lock did not block " + table);
}

for (const wire of ["safe","decimal"]) test("independent native operation, REST and receipt revalidation with max-one pool " + wire, {timeout:120000}, async () => {
  const f = await startFixture({
    definition, wire,
    actors:{direct:1,rest:2,status:3,replay:4,control:5,"floor-direct":6,"floor-rest":7,"floor-write":8,"floor-receipt":9},
    seed:"INSERT INTO ${S}.member(id) VALUES(1),(2),(3),(4),(5),(6),(7),(8),(9); INSERT INTO ${S}.project(id,owner_id,archived) VALUES(11,1,false),(12,2,false),(13,3,false),(14,4,false),(15,5,false),(16,6,false),(17,7,false),(18,8,false),(19,9,false);",
    config:{
      db_pool:{max_size:1,acquire_timeout_ms:250,idle_timeout_ms:60000},
      rest_routes:[{kind:"read",path:"/rest/projects/{project}",operation:"inspectProject"}]
    },
  });
  const id = n => wire === "safe" ? n : String(n);
  const native = n => ({operation:"inspectProject",input:{project:id(n)}});
  const request = (n,key) => ({key,request:{apply:"Project.archive",target:{ids:[id(n)]}}});
  const get = async (n, token) => {
    const response = await fetch(f.base + "/rest/projects/" + n, {
      headers: {authorization:"Bearer " + f.tokens[token], "x-aip-contract":f.fingerprint},
      signal:AbortSignal.timeout(8000),
    });
    return response.json();
  };
  const post = async (path, body, token) => (await f.post(path,body,{token})).body;
  const snapshot = () => ({
    projects:f.sql("SELECT id,owner_id,archived FROM ${S}.project ORDER BY id"),
    receipts:f.sql("SELECT principal,key,request,result::text FROM ${S}.aip_idem ORDER BY principal,key")
  });
  try {
    // Native keyed and REST GET are the same authenticated projection. A
    // direct result/read and new write also remain healthy in a pool of one.
    for (const [token,n] of [["direct",11],["rest",12],["control",15]]) {
      const a=await post("/operation",native(n),token);
      const b=await get(n,token);
      assert.equal(a.ok,true,JSON.stringify(a));
      assert.equal(a.output.archived,false);
      assert.deepEqual(b,a);
    }
    const directRead=await post("/read",{query:{read:"Project",select:["id","archived"],limit:1}},"control");
    assert.equal(directRead.ok,true,JSON.stringify(directRead));
    for (const [token,n] of [["status",13],["replay",14],["control",15]]) {
      const r=request(n,"archive-"+token);
      const fresh=await post("/apply",r,token);
      assert.equal(fresh.ok,true,JSON.stringify(fresh));
      assert.deepEqual(fresh.changed,[id(n)]);
      assert.notEqual(fresh.replayed,true);
      const status=await post("/status",r,token);
      assert.equal(status.ok,true,JSON.stringify(status));
      const replay=await post("/apply",r,token);
      assert.equal(replay.ok,true,JSON.stringify(replay));
      assert.equal(replay.replayed,true);
      assert.deepEqual(replay.changed,[id(n)]);
    }
    const cases=[
      ["direct","project",()=>post("/operation",native(11),"direct")],
      ["rest","project",()=>get(12,"rest")],
      ["status","aip_idem",()=>post("/status",request(13,"archive-status"),"status")],
      ["replay","aip_idem",()=>post("/apply",request(14,"archive-replay"),"replay")],
    ];
    for(const [token,table,call] of cases){
      const before=snapshot();
      let dataLock, principalLock, pending;
      try {
        dataLock=await locker(f.schema,table);
        pending=call();
        pending.catch(()=>{});
        // This identifies the business SQL after actual JWT admission.
        const businessPid=await blocked(f,dataLock.pid,table);
        // The product operator command commits before the result lookup
        // starts. This is not an assertion about a revoke after the lookup's
        // own database snapshot has already been established.
        const revoked=JSON.parse(run(binary,["service","principal","--config",f.configPath,"revoke","--subject",token]));
        assert.equal(revoked.ok,true);
        assert.match(token,/^(direct|rest|status|replay)$/u);
        assert.equal(f.sql(`SELECT enabled,min_iat>0 FROM ${f.schema}.aip_principals WHERE subject='${token}'`),"f|t");
        assert.equal(await blocked(f,dataLock.pid,table),businessPid);
        principalLock=await locker(f.schema,"aip_principals");
        await dataLock.release(); dataLock=undefined;
        // The independent result-boundary lookup must now be observed
        // waiting at the principal table, not a second pool checkout.
        const resultPid=await blocked(f,principalLock.pid,"aip_principals");
        assert.notEqual(resultPid,businessPid);
        await principalLock.release();
        principalLock=undefined;
        const reply=await pending; pending=undefined;
        assert.equal(reply.ok,false,JSON.stringify(reply));
        assert.equal(reply.code,"WIRE.UNAUTHENTICATED",JSON.stringify(reply));
        for(const field of ["output","rows","changed","unchanged","replayed","tags","contractFingerprint"])
          assert.ok(!Object.hasOwn(reply,field),"revoked response leaked "+field);
        assert.deepEqual(snapshot(),before,"result refusal does not change existing effects/receipts");
        assert.equal((await call()).code,"WIRE.UNAUTHENTICATED");
      } finally {
        if(dataLock)await dataLock.abort();
        if(principalLock)await principalLock.abort();
        if(pending)await pending.catch(()=>{});
      }
    }
    assert.equal((await get(15,"control")).output.archived,true);
    assert.equal((await post("/status",request(15,"archive-control"),"control")).ok,true);
    assert.equal((await post("/apply",request(15,"archive-control"),"control")).replayed,true);
    assert.equal(f.sql("SELECT count(*) FROM ${S}.aip_idem"),"3");

    // A floor raise below the signed token's iat changes the observed
    // durable grant without invalidating the same bearer for *new* requests.
    // Native write leases already reject this exact race; result paths must
    // not silently substitute the fresh grant for an admitted older one.
    const oldReceipt=request(19,"floor-receipt-archive");
    const existing=await post("/apply",oldReceipt,"floor-receipt");
    assert.equal(existing.ok,true,JSON.stringify(existing));
    assert.deepEqual(existing.changed,[id(19)]);
    const issuedAt=token=>JSON.parse(Buffer.from(f.tokens[token].split(".")[1],"base64url").toString("utf8")).iat;
    const floorCases=[
      {token:"floor-direct",actor:6,table:"project",beforeFloor:0,newFloor:1,
       call:()=>post("/operation",native(16),"floor-direct"), fresh:r=>assert.equal(r.output.archived,false)},
      {token:"floor-rest",actor:7,table:"project",beforeFloor:0,newFloor:1,
       call:()=>get(17,"floor-rest"), fresh:r=>assert.equal(r.output.archived,false)},
      {token:"floor-write",actor:8,table:"project",beforeFloor:0,newFloor:1,
       call:()=>post("/apply",request(18,"floor-write-archive"),"floor-write"),
       fresh:r=>{assert.deepEqual(r.changed,[id(18)]);assert.notEqual(r.replayed,true);}},
      {token:"floor-receipt",actor:9,table:"aip_idem",beforeFloor:0,newFloor:1,
       call:()=>post("/status",oldReceipt,"floor-receipt"), fresh:r=>assert.deepEqual(r.changed,[id(19)])},
      {token:"floor-receipt",actor:9,table:"aip_idem",beforeFloor:1,newFloor:issuedAt("floor-receipt"),
       call:()=>post("/apply",oldReceipt,"floor-receipt"), fresh:r=>{assert.equal(r.replayed,true);assert.deepEqual(r.changed,[id(19)]);}},
    ];
    for(const {token,actor,table,beforeFloor,newFloor,call,fresh} of floorCases){
      assert.match(token,/^floor-(direct|rest|write|receipt)$/u);
      assert.ok(Number.isSafeInteger(newFloor)&&newFloor>beforeFloor&&issuedAt(token)>=newFloor,
        "same bearer must still satisfy the new inclusive floor");
      const principal=()=>f.sql(`SELECT enabled,min_iat FROM ${f.schema}.aip_principals WHERE subject='${token}'`);
      assert.equal(principal(),`t|${beforeFloor}`);
      const before=snapshot();
      let dataLock,pending;
      try{
        dataLock=await locker(f.schema,table);
        pending=call();
        pending.catch(()=>{});
        const admittedPid=await blocked(f,dataLock.pid,table);
        // The actual supported operator command raises not-before without
        // disabling or remapping the principal. The business SQL is still
        // blocked, so the old grant's later check must see the new floor.
        const bound=JSON.parse(run(binary,["service","principal","--config",f.configPath,"bind",
          "--subject",token,"--actor",String(actor),"--not-before",String(newFloor)]));
        assert.equal(bound.ok,true,JSON.stringify(bound));
        assert.equal(principal(),`t|${newFloor}`);
        assert.equal(await blocked(f,dataLock.pid,table),admittedPid);
        await dataLock.release();dataLock=undefined;
        const old=await pending;pending=undefined;
        assert.equal(old.ok,false,JSON.stringify(old));
        assert.equal(old.code,"WIRE.UNAUTHENTICATED",JSON.stringify(old));
        for(const field of ["output","rows","changed","unchanged","replayed","tags","contractFingerprint"])
          assert.ok(!Object.hasOwn(old,field),"old grant leaked "+field);
        assert.deepEqual(snapshot(),before,"old grant must neither mutate nor expose its settled receipt");

        // The very same signed token is now independently admitted with the
        // fresh captured grant. A new native write commits once; read and
        // replay never alter the earlier business effect or receipt.
        const current=await call();
        assert.equal(current.ok,true,JSON.stringify(current));
        fresh(current);
        if(token!=="floor-write")assert.deepEqual(snapshot(),before);
        else{
          assert.equal(f.sql("SELECT archived FROM ${S}.project WHERE id=18"),"t");
          assert.equal(f.sql("SELECT count(*) FROM ${S}.aip_idem WHERE key='floor-write-archive'"),"1");
          const same=await call();
          assert.equal(same.ok,true,JSON.stringify(same));
          assert.equal(same.replayed,true);
        }
      }finally{
        if(dataLock)await dataLock.abort();
        if(pending)await pending.catch(()=>{});
      }
    }
    assert.equal(f.sql("SELECT count(*) FROM ${S}.aip_idem"),"5");
    assert.equal((await get(15,"control")).output.archived,true);
  } finally { await f.stop(); }
});
