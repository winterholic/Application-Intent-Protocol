// Ordinary reading-room reservations through the real CLI, generated clients,
// and PostgreSQL principal lifecycle. No worker, external provider or app server.
import assert from "node:assert/strict";
import { after, test } from "node:test";
import { binary, cleanupTemp, run, startFixture } from "../test-support/service-fixture.mjs";
import { pythonRun, sdkEntry, tsClient, until } from "./final-support.mjs";

const definition = `
resource Patron { fields { id: Id } rows read when true }
actor Patron
resource Reservation {
  fields { id: Id; patron: Patron; title: Text(1..60) }
  rows read when patron = actor
  expose create { allow patron = actor; fields patron, title }
  expose read { select id, title; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
`;
const query = {read:"Reservation", select:["id","title"], sort:[{field:"id",dir:"asc"}], limit:20};
const seed = "INSERT INTO ${S}.patron(id) VALUES (1),(2); INSERT INTO ${S}.reservation(id,patron_id,title) VALUES (101,1,'Regional atlas'),(201,2,'Archive index');";
const authError = error => error?.code === "WIRE.UNAUTHENTICATED";
const scopeError = error => error?.code === "CLIENT.SCOPE_CONFLICT";
const titles = rows => rows.map(row => row.title).sort();
after(cleanupTemp);

for (const wire of ["decimal","safe"]) test(`ordinary generated reading-room session and lifecycle (${wire})`, {timeout:120_000}, async () => {
  const f = await startFixture({definition, seed, wire, actors:{user:1,other:2}, unboundSubjects:["unbound"], sdkImport:sdkEntry});
  try {
    const id = value => wire === "safe" ? value : String(value);
    assert.equal(f.serviceFingerprint,f.fingerprint);
    const session = token => f.post("/session", {}, {token,contract:false});
    const anonymous = await session("");
    assert.equal(anonymous.body.ok,true);
    assert.equal(anonymous.body.principal.actorId,null);
    assert.equal(anonymous.body.remainingMs,null);
    const unknown = await session("unbound");
    assert.equal(unknown.body.ok,false);
    assert.equal(unknown.body.code,"WIRE.UNAUTHENTICATED");

    const reader = await tsClient(f,"user");
    const other = await tsClient(f,"other");
    assert.equal((await reader.session()).actorId,"1", "session identity remains a string on both ID wires");
    const current = await reader.checkSession();
    assert.equal(current.actorId,"1");
    assert.ok(Number.isSafeInteger(current.remainingMs) && current.remainingMs>0 && current.remainingMs<=600000);
    assert.deepEqual((await reader.read(query)).rows,[{id:id(101),title:"Regional atlas"}]);
    assert.deepEqual((await other.read(query)).rows,[{id:id(201),title:"Archive index"}]);
    await assert.rejects(reader.replaceSession(f.tokens.other),scopeError);
    assert.equal((await reader.session()).actorId,"1");

    const created = await reader.bundle(b=>{b.create("Reservation",{patron:id(1),title:"Reading lamp"});},{key:"reading-room-one"});
    assert.equal(created.ok,true,JSON.stringify(created));
    assert.equal(created.created.length,1);
    const expectedReader = [{id:created.created[0].id,title:"Reading lamp"},{id:id(101),title:"Regional atlas"}]
      .sort((a,b)=>Number(a.id)-Number(b.id));
    assert.deepEqual((await reader.read(query)).rows,expectedReader);
    assert.deepEqual((await other.read(query)).rows,[{id:id(201),title:"Archive index"}]);

    // A separately running generated Python consumer uses its own session and writes a different ordinary reservation.
    const py = pythonRun(f,`
from aip_sdk import AipError
q=json.loads(os.environ["QUERY"])
observed=client.check_session()
created=client.create("Reservation", {"patron":json.loads(os.environ["OWNER"]),"title":"Local history"}, key="reading-room-two")
assert created["ok"] is True
try:
    client.replace_session(os.environ["OTHER_TOKEN"])
except AipError as error:
    conflict=error.code
else:
    raise AssertionError("different principal accepted")
print(json.dumps({"actorId":observed["actorId"],"remainingMs":observed["remainingMs"],"conflict":conflict,"created":created["created"][0],"rows":client.read(q)}))
`,{token:"other",env:{QUERY:JSON.stringify(query),OWNER:JSON.stringify(id(2)),OTHER_TOKEN:f.tokens.user}});
    assert.equal(py.actorId,"2");
    assert.equal(py.conflict,"CLIENT.SCOPE_CONFLICT");
    assert.ok(Number.isSafeInteger(py.remainingMs) && py.remainingMs>0 && py.remainingMs<=600000);
    const expectedOther = [{id:py.created.id,title:"Local history"},{id:id(201),title:"Archive index"}]
      .sort((a,b)=>Number(a.id)-Number(b.id));
    assert.deepEqual(py.rows,expectedOther);
    assert.deepEqual(titles((await reader.read(query)).rows),["Reading lamp","Regional atlas"]);

    const operator = (command, args, options={}) => run(binary,["service","principal","--config",f.configPath,command,...args],options);
    // Existing operator contract refuses changing a subject's established actor; no application-specific endpoint required.
    const conflict = operator("bind",["--subject","user","--actor","2"],{allowFail:true});
    assert.notEqual(conflict.status,0);
    assert.equal(JSON.parse(conflict.stderr).code,"PRINCIPAL_CONFLICT");
    assert.equal((await reader.checkSession()).actorId,"1");
    operator("revoke",["--subject","user"]);
    assert.equal((await session("user")).body.code,"WIRE.UNAUTHENTICATED");
    await assert.rejects(reader.checkSession(),authError);
    assert.equal(reader.cache.size(),0,"fresh refusal must invalidate prior cached data");
    await assert.rejects(reader.read(query),authError);
    const revoked = pythonRun(f,`
from aip_sdk import AipError
errors=[]
for operation in [client.check_session,lambda:client.read(json.loads(os.environ["QUERY"]))]:
    try: operation()
    except AipError as error: errors.append(error.code)
    else: raise AssertionError("revoked principal accepted")
print(json.dumps(errors))
`,{token:"user",env:{QUERY:JSON.stringify(query)}});
    assert.deepEqual(revoked,["WIRE.UNAUTHENTICATED","WIRE.UNAUTHENTICATED"]);
    assert.deepEqual((await (await tsClient(f,"other")).read(query)).rows,expectedOther);

    // Rebind the same actor; the previous credential remains refused. Wait for DB min_iat rather than guessing by sleep.
    operator("bind",["--subject","user","--actor","1"]);
    const minIat = Number(f.sql("SELECT min_iat FROM ${S}.aip_principals WHERE subject='user'"));
    await until("local fixture issuance time",()=>Math.floor(Date.now()/1000)>=minIat,{tries:40,ms:100});
    const issued = Math.floor(Date.now()/1000);
    const renewed = f.forge({sub:"user",iat:issued,nbf:issued,exp:issued+600});
    assert.equal((await session("user")).body.code,"WIRE.UNAUTHENTICATED");
    assert.deepEqual(await reader.replaceSession(renewed),[]);
    assert.equal((await reader.checkSession()).actorId,"1");
    assert.deepEqual((await reader.read(query)).rows,expectedReader);
    const stored = JSON.parse(f.sql("SELECT json_agg(json_build_object('patron',patron_id,'title',title) ORDER BY patron_id,title) FROM ${S}.reservation"));
    assert.deepEqual(stored,[{patron:1,title:"Reading lamp"},{patron:1,title:"Regional atlas"},{patron:2,title:"Archive index"},{patron:2,title:"Local history"}]);
    await f.restart();
    assert.deepEqual((await (await tsClient(f,renewed)).read(query)).rows,expectedReader);
    assert.deepEqual((await (await tsClient(f,"other")).read(query)).rows,expectedOther);
  } finally { await f.stop(); }
});
