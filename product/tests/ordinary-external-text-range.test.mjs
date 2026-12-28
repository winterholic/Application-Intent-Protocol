// Declared Text lengths remain ordinary assignment invariants on an adopted, unconstrained TEXT column.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { mkdtempSync, readFileSync, writeFileSync, rmSync } from "node:fs";
import { join, resolve } from "node:path";
import { tmpdir } from "node:os";
import { createInterface } from "node:readline";
import { test } from "node:test";
import { requireTestDatabase, withDatabase } from "../test-support/postgres-guard.mjs";

const root = resolve(import.meta.dirname, "../..");
const bin = resolve(process.env.AIP_BIN ?? join(root, "target/debug/aip"));
const admin = requireTestDatabase({ admin: true }).raw;

const definition = `
actor Operator
resource Operator { fields { id: Id } rows read when true }
resource Parcel {
  fields { id: Id; rawLabel: Text; printedLabel: Text(3..6); ready: Bool }
  rows read when true
  transition print {
    from ready = false
    allow actor != null
    to printedLabel = rawLabel, ready = true
    create Slip { parcel = this; label = rawLabel }
  }
  transition issue {
    from ready = false
    allow actor != null
    to ready = true
    create Slip { parcel = this; label = rawLabel }
  }
  transition revise {
    from ready = false
    allow actor != null
    to ready = true
    update Slip where parcel = this { label = rawLabel }
  }
  expose apply print { target id; bulk maxRows 2 }
  expose apply issue { target id; bulk maxRows 1 }
  expose apply revise { target id; bulk maxRows 1 }
}
resource Slip {
  fields { id: Id; parcel: Parcel; label: Text(3..6) }
  rows read when true
}
`;

test("ordinary adopted Text assignment length preserves the destination contract atomically", { timeout: 180_000 }, async () => {
  const temp = mkdtempSync(join(tmpdir(), "aip-external-text-range-"));
  const name = `aip_test_textrange_${process.pid}`;
  const env = { AIP_EXTERNAL_TEXT_DB: withDatabase(admin, name) };
  const source = "parcel_source";
  const settings = {
    schema: "aip_parcel_range", database_url_env: "AIP_EXTERNAL_TEXT_DB", listen: "127.0.0.1:0", wire: "decimal",
    auth: { issuer: "https://issuer.example", audience: "aip-api", jwks: { kind: "file", path: join(temp, "idp", "jwks.json") } },
  };
  const config = join(temp, "service.json");
  const app = join(temp, "app.aip");
  const map = join(temp, "mapping.json");
  let server;
  let lines;
  const run = (command, args) => {
    const result = spawnSync(command, args, { cwd: temp, env: { ...process.env, ...env }, encoding: "utf8", timeout: 120_000, maxBuffer: 8 << 20 });
    assert.equal(result.status, 0, `${command} ${args.join(" ")}\n${result.stdout}\n${result.stderr}`);
    return result.stdout.trim();
  };
  const sql = (statement, db = name) => run("psql", ["-X", "-q", "-A", "-t", "-v", "ON_ERROR_STOP=1", "-d", withDatabase(admin, db), "-c", statement]);
  const aip = (...args) => JSON.parse(run(bin, ["service", ...args]));
  try {
    sql(`CREATE DATABASE ${name} TEMPLATE template0 ENCODING 'UTF8';`, "postgres");
    sql(`CREATE SCHEMA ${source};
      CREATE TABLE ${source}.operator(id bigint PRIMARY KEY);
      CREATE TABLE ${source}.parcel(id bigint PRIMARY KEY, raw_label text NOT NULL, printed_label text NOT NULL, ready boolean NOT NULL);
      CREATE TABLE ${source}.slip(id bigserial PRIMARY KEY, parcel_id bigint NOT NULL REFERENCES ${source}.parcel(id), label text NOT NULL);
      INSERT INTO ${source}.operator VALUES(1);
      INSERT INTO ${source}.parcel VALUES (1,'차량A','old',false),(2,'copper','old',false),(3,'waytoolong','old',false),(4,'ab','old',false),
      (5,'quartz','old',false),(6,'longlabel','old',false),
      (7,'차량A','old',false),(8,'x','old',false);
      INSERT INTO ${source}.slip(parcel_id,label) VALUES (7,'old'),(8,'old');`);
    // Manual mapping of logical camelCase columns onto physical snake_case columns.
    writeFileSync(map, JSON.stringify({schema: source, tables: {
      Operator: {table:"operator",columns:{id:"id"}},
      Parcel: {table:"parcel",columns:{id:"id",rawLabel:"raw_label",printedLabel:"printed_label",ready:"ready"}},
      Slip: {table:"slip",columns:{id:"id",parcel:"parcel_id",label:"label"}},
    }}));
    const token = run(process.execPath,[join(root,"product/tools/dev-jwt.mjs"),"--dir",join(temp,"idp"),"--subject","operator-1"]);
    writeFileSync(config, JSON.stringify({...settings, external_mapping:map}));
    writeFileSync(app, definition);
    assert.equal(aip("check",app).ok,true);
    const plan = aip("adopt-external",app,"--config",config);
    assert.deepEqual(plan.businessDDL,[]);
    assert.equal(aip("adopt-external",app,"--config",config,"--apply",plan.digest).ok,true);
    assert.equal(aip("provision","--config",config).ok,true);
    assert.equal(aip("principal","--config",config,"bind","--subject","operator-1","--actor","1").ok,true);
    const binding=join(temp,"binding.ts");
    assert.equal(aip("gen",app,"--wire","decimal","--out",binding).ok,true);
    const fingerprint=/^export const contractFingerprint = "([0-9a-f]{64})";/mu.exec(readFileSync(binding,"utf8"))?.[1];
    assert.ok(fingerprint);
    server=spawn(bin,["service","serve",app,"--config",config],{cwd:temp,env:{...process.env,...env},stdio:["ignore","pipe","pipe"]});
    let stderr="";
    server.stderr.on("data",d=>stderr+=d);
    lines=createInterface({input:server.stdout});
    const started=await Promise.race([
      once(lines,"line").then(([line])=>JSON.parse(line)),
      once(server,"exit").then(([code])=>{throw Error(`service exit ${code}: ${stderr}`);}),
      new Promise((_,reject)=>setTimeout(()=>reject(Error(`startup timeout: ${stderr}`)),30000).unref()),
    ]);
    const apply=async (ids,key,transition="print")=>{
      const res=await fetch(`http://${started.address}/apply`,{method:"POST",headers:{authorization:`Bearer ${token}`,"x-aip-contract":fingerprint,"content-type":"application/json"},
        body:JSON.stringify({key,request:{apply:`Parcel.${transition}`,target:{ids}}}),signal:AbortSignal.timeout(15000)});
      return res.json();
    };
    assert.deepEqual((await apply(["1","2"],"valid")).changed,["1","2"]);
    assert.equal(sql(`SELECT string_agg(printed_label,',' ORDER BY id) FROM ${source}.parcel WHERE ready;`),"차량A,copper");
    assert.equal(sql(`SELECT count(*) FROM ${source}.slip;`),"4");
    for (const id of ["3","4"]) {
      const refused=await apply([id],`invalid-${id}`);
      assert.equal(refused.code,"WIRE.BAD_VALUE",JSON.stringify(refused));
      assert.equal(sql(`SELECT printed_label||':'||ready::text FROM ${source}.parcel WHERE id=${id};`),"old:false");
      assert.equal(sql(`SELECT count(*) FROM ${source}.slip;`),"4");
    }
    assert.deepEqual((await apply(["5"],"create-effect-valid","issue")).changed,["5"]);
    assert.equal(sql(`SELECT label FROM ${source}.slip WHERE parcel_id=5;`),"quartz");
    assert.equal((await apply(["6"],"create-effect-invalid","issue")).code,"WIRE.BAD_VALUE");
    assert.equal(sql(`SELECT count(*) FROM ${source}.slip WHERE parcel_id=6;`),"0");
    assert.equal(sql(`SELECT ready::text FROM ${source}.parcel WHERE id=6;`),"false");

    assert.deepEqual((await apply(["7"],"update-effect-valid","revise")).changed,["7"]);
    assert.equal(sql(`SELECT label FROM ${source}.slip WHERE parcel_id=7;`),"차량A");
    assert.equal((await apply(["8"],"update-effect-invalid","revise")).code,"WIRE.BAD_VALUE");
    assert.equal(sql(`SELECT label FROM ${source}.slip WHERE parcel_id=8;`),"old");
    assert.equal(sql(`SELECT ready::text FROM ${source}.parcel WHERE id=8;`),"false");
  } finally {
    if(server&&server.exitCode===null&&server.signalCode===null){const ended=once(server,"exit");server.kill("SIGTERM");await ended;}
    lines?.close();
    try{sql(`DROP DATABASE IF EXISTS ${name} WITH (FORCE);`,"postgres");}finally{rmSync(temp,{recursive:true,force:true});}
  }
});
