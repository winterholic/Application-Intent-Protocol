// WP-7 cross-path reuse matrix on a real PostgreSQL service (verification only, no new syntax).
//
// One declared item must behave the same on every ingress path that can reach it. Five items (budget preset, field default, declared
// business error / `require ... else`, effect `when` with input, workflow step `when`) are each declared ONCE per domain, in two unrelated
// domains (warehouse dispatch, clinic appointments), and are driven through: HTTP /apply, REST alias, sync /operation, atomic bundle,
// compose, write extension, durable job enqueue, nested ctx.jobs child, workflow step, TypeScript SDK and Python SDK.
// Each (item x path) cell records expected, observed and negative cases (an unauthorized caller sees no typed rule detail, invalid input
// is refused, a refused write leaves nothing behind). Every domain runs once as written and then once per item with exactly ONE token of
// that item's rule edited in the definition text; the last test requires every applicable cell of the edited item to move, so one edit in
// one place changes that item on every path with no other edit. Cells that cannot exist are recorded as NOT_APPLICABLE with the reason.
//
//   AIP_TEST_DATABASE_URL=... AIP_TEST_ADMIN_URL=... AIP_BIN=<path to aip> \
//     AIP_MATRIX_OUT=<optional json path> node --test product/tests/manual/cross-path-matrix-native.test.mjs
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {readFileSync,writeFileSync} from "node:fs";
import {join} from "node:path";
import {binary,cleanupTemp,run,startFixture} from "../../test-support/service-fixture.mjs";
import {pythonRun,sdkEntry,tsClient,until} from "../final-support.mjs";

const fixture=(name)=>readFileSync(new URL("../fixtures/cross-path-matrix/"+name,import.meta.url),"utf8");
const MATRIX=[];
after(()=>{
 cleanupTemp();
 if(process.env.AIP_MATRIX_OUT)writeFileSync(process.env.AIP_MATRIX_OUT,JSON.stringify(MATRIX,null,1));
});

// ---------------------------------------------------------------- domains
// `params(e)`: what the definition means when the items flagged in `e` have had their one token edited (all false in the base run).
const WAREHOUSE={
 name:"warehouse",definition:fixture("warehouse.aip"),worker:{"warehouse.mjs":fixture("warehouse.mjs")},
 edits:{
  require:["predicate staged(w: Int) = w >= 40","predicate staged(w: Int) = w >= 20"],
  preset:["budget Standard { rows 5;","budget Standard { rows 3;"],
  default:['default "manual"','default "auto"'],
  when:["create Scan when input.boxes >= 10","create Scan when input.boxes >= 20"],
  wfwhen:["when input.express = true","when input.express = false"],
 },
 params:(e)=>({rows:e.preset?3:5,literal:e.default?"auto":"manual",create:(n)=>n>=(e.when?20:10),second:(n)=>n<10,flipAccepted:e.require,ranStep:(p)=>p.express===!e.wfwhen}),
 measures:{always:60,flip:30},limits:[3,4,6],probes:{small:5,mid:12},
 wfProbes:[{n:12,express:true},{n:12,express:false}],
 error:{name:"NOT_STAGED",msg:"Pallet is not staged for dispatch"},
 seed:`INSERT INTO \${S}.picker(id,docks) VALUES (1,5),(2,0);
  INSERT INTO \${S}.bin(id,free) SELECT g,0 FROM generate_series(1,400) g;
  INSERT INTO \${S}.pallet(id,owner_id,bin_id,weight,dispatched,released)
   SELECT g,1,g,CASE WHEN g<=100 THEN 60 ELSE 30 END,false,false FROM generate_series(1,200) g;
  INSERT INTO \${S}.pallet(id,owner_id,bin_id,weight,dispatched,released) SELECT g,2,g,60,false,false FROM generate_series(301,320) g;`,
 pool:{always:1,flip:101,bob:301},
 names:{resource:"Pallet",childRes:"Scan",ref:"pallet",guarded:"Pallet.dispatch",input:"boxes",release:"release",read:"Pallet",
  quote:"quote",quoteIn:(m)=>({weight:m}),reserve:"reserve",reserveIn:(m)=>({weight:m}),
  dispatchJob:"dispatchJob",dispatchIn:(id,n)=>({pallet:id,boxes:n}),scanJob:"scanJob",scanIn:(id)=>({pallet:id}),
  readJob:"readJob",viaDispatch:"viaDispatch",viaReserve:"viaReserve",viaScan:"viaScan",viaRead:"viaRead",rawReserve:"rawReserve",rawDispatch:"rawDispatch",
  flow:"fulfil",flowIn:(id,m,p)=>({pallet:id,weight:m,boxes:p.n,express:p.express}),flowStep:"scan",flowGate:"gate",
  ext:"Pallet.dispatchVia",extIn:(id,n)=>({pallet:id,boxes:n}),
  composeReq:(id)=>({compose:"Pallet",targets:{ids:[id]},steps:[{create:"Scan",values:{pallet:{item:""}}},{transition:"release"}]}),
  createValues:(id,supply)=>({pallet:id,...(supply?{kind:supply}:{})}),supply:"custom",literalField:"kind",
  unlisted:(id)=>({pallet:id,boxes:7}),nullLiteral:(id)=>({pallet:id,kind:null}),
  restApply:(id)=>"/rest/pallets/"+id+"/dispatch",restCreate:"/rest/scans",
  restRoutes:[{kind:"apply",path:"/rest/pallets/{id}/dispatch",transition:"Pallet.dispatch"},{kind:"create",path:"/rest/scans",resource:"Scan"}]},
 sql:{
  done:(id)=>`SELECT dispatched FROM \${S}.pallet WHERE id=${id}`,
  relDone:(id)=>`SELECT released FROM \${S}.pallet WHERE id=${id}`,
  created:(id)=>`SELECT count(*)>0 FROM \${S}.scan WHERE pallet_id=${id} AND note='bulk'`,
  second:(id)=>`SELECT free=1 FROM \${S}.bin WHERE id=${id}`,
  children:(id)=>`SELECT count(*) FROM \${S}.scan WHERE pallet_id=${id}`,
  plain:(id)=>`SELECT count(*) FROM \${S}.scan WHERE pallet_id=${id} AND note IS NULL`,
  defaults:(id,supplied)=>`SELECT row_to_json(t) FROM (SELECT kind AS lit, boxes::text AS other, (by_id=1) AS actor, (abs(extract(epoch from now()-at))<300) AS now FROM \${S}.scan WHERE pallet_id=${id} AND note IS ${supplied?"NOT NULL":"NULL"} ORDER BY id DESC LIMIT 1) t`,
  defaultsAny:(id)=>`SELECT row_to_json(t) FROM (SELECT kind AS lit, boxes::text AS other, (by_id=1) AS actor, (abs(extract(epoch from now()-at))<300) AS now FROM \${S}.scan WHERE pallet_id=${id} ORDER BY id DESC LIMIT 1) t`,
 },
 otherDefault:"0",
};
const CLINIC={
 name:"clinic",definition:fixture("clinic.aip"),worker:{"clinic.mjs":fixture("clinic.mjs")},
 edits:{
  require:["predicate fits(m: Int) = m <= 60","predicate fits(m: Int) = m <= 100"],
  preset:["budget Roster { rows 4;","budget Roster { rows 2;"],
  default:['default "KRW"','default "USD"'],
  when:["create Invoice when input.billed >= 100","create Invoice when input.billed >= 200"],
  wfwhen:["when input.billed >= 50","when input.billed >= 200"],
 },
 params:(e)=>({rows:e.preset?2:4,literal:e.default?"USD":"KRW",create:(n)=>n>=(e.when?200:100),second:(n)=>n<100,flipAccepted:e.require,ranStep:(p)=>p.n>=(e.wfwhen?200:50)}),
 measures:{always:30,flip:90},limits:[2,3,5],probes:{small:60,mid:150},
 wfProbes:[{n:30},{n:150},{n:250}],
 error:{name:"TOO_LONG",msg:"Appointment is longer than the room allows"},
 seed:`INSERT INTO \${S}.clinician(id,seats) VALUES (1,5),(2,0);
  INSERT INTO \${S}.visit(id,clinician_id,minutes,closed,checked_in)
   SELECT g,1,CASE WHEN g<=100 THEN 30 ELSE 90 END,false,false FROM generate_series(1,200) g;
  INSERT INTO \${S}.visit(id,clinician_id,minutes,closed,checked_in) SELECT g,2,30,false,false FROM generate_series(301,320) g;
  INSERT INTO \${S}.reminder(id,visit_id) SELECT id,id FROM \${S}.visit;`,
 pool:{always:1,flip:101,bob:301},
 names:{resource:"Visit",childRes:"Invoice",ref:"visit",guarded:"Visit.close",input:"billed",release:"checkin",read:"Visit",
  quote:"checkRoom",quoteIn:(m)=>({minutes:m}),reserve:"holdSlot",reserveIn:(m)=>({minutes:m}),
  dispatchJob:"closeJob",dispatchIn:(id,n)=>({visit:id,billed:n}),scanJob:"invoiceJob",scanIn:(id)=>({visit:id}),
  readJob:"rosterJob",viaDispatch:"viaClose",viaReserve:"viaHold",viaScan:"viaInvoice",viaRead:"viaRoster",rawReserve:"rawHold",rawDispatch:"rawClose",
  flow:"visitFlow",flowIn:(id,m,p)=>({visit:id,minutes:m,billed:p.n}),flowStep:"invoice",flowGate:"hold",
  ext:"Visit.closeVia",extIn:(id,n)=>({visit:id,billed:n}),
  composeReq:(id)=>({compose:"Visit",targets:{ids:[id]},steps:[{create:"Invoice",values:{visit:{item:""}}},{transition:"checkin"}]}),
  createValues:(id,supply)=>({visit:id,...(supply?{currency:supply}:{})}),supply:"EUR",literalField:"currency",
  unlisted:(id)=>({visit:id,phase:"SENT"}),nullLiteral:(id)=>({visit:id,currency:null}),
  restApply:(id)=>"/rest/visits/"+id+"/close",restCreate:"/rest/invoices",
  restRoutes:[{kind:"apply",path:"/rest/visits/{id}/close",transition:"Visit.close"},{kind:"create",path:"/rest/invoices",resource:"Invoice"}]},
 sql:{
  done:(id)=>`SELECT closed FROM \${S}.visit WHERE id=${id}`,
  relDone:(id)=>`SELECT checked_in FROM \${S}.visit WHERE id=${id}`,
  created:(id)=>`SELECT count(*)>0 FROM \${S}.invoice WHERE visit_id=${id} AND note='billed'`,
  second:(id)=>`SELECT NOT EXISTS (SELECT 1 FROM \${S}.reminder WHERE visit_id=${id})`,
  children:(id)=>`SELECT count(*) FROM \${S}.invoice WHERE visit_id=${id}`,
  plain:(id)=>`SELECT count(*) FROM \${S}.invoice WHERE visit_id=${id} AND note IS NULL`,
  defaults:(id,supplied)=>`SELECT row_to_json(t) FROM (SELECT currency AS lit, phase::text AS other, (issuer_id=1) AS actor, (abs(extract(epoch from now()-issued_at))<300) AS now FROM \${S}.invoice WHERE visit_id=${id} AND note IS ${supplied?"NOT NULL":"NULL"} ORDER BY id DESC LIMIT 1) t`,
  defaultsAny:(id)=>`SELECT row_to_json(t) FROM (SELECT currency AS lit, phase::text AS other, (issuer_id=1) AS actor, (abs(extract(epoch from now()-issued_at))<300) AS now FROM \${S}.invoice WHERE visit_id=${id} ORDER BY id DESC LIMIT 1) t`,
 },
 otherDefault:"DRAFT",
};

// ---------------------------------------------------------------- helpers
const oneToken=(text,[from,to])=>{assert.equal(text.split(from).length-1,1,"the edit token occurs exactly once: "+from);return text.replace(from,to);};
/** Normalized shape of an outcome, free of request ids, run ids and row ids so that two runs can be compared. */
const norm=(b)=>b.ok===true?{ok:true}:{ok:false,code:b.code,...(b.appCode?{appCode:b.appCode,msg:b.msg}:{})};
const thrown=(e)=>({ok:false,code:e.code,...(e.appCode?{appCode:e.appCode,msg:e.message}:{})});
const noTyped=(o)=>o.ok===false&&o.appCode===undefined&&o.code!=="WIRE.RULE_REFUSED"&&o.code!=="WIRE.EXTENSION_REJECTED";
const runOutcome=(s)=>{
 const run=s.run;
 if(run.state==="SUCCEEDED")return {ok:true};
 return {ok:false,code:run.error,...(run.rejection?{appCode:run.rejection.appCode,msg:run.rejection.message}:{})};
};

const ITEMS=["require","preset","default","when","wfwhen"];
/** `edited` is null for the base definition, or the one item whose single token is changed. */
async function runDomain(D,edited){
 const P=D.params(Object.fromEntries(ITEMS.map(i=>[i,i===edited])));
 const N=D.names,E=D.error;
 const variant=edited?"edit:"+edited:"base";
 let definition=D.definition;
 if(edited)definition=oneToken(definition,D.edits[edited]);
 const f=await startFixture({definition,actors:{alice:1,bob:2},extensions:D.worker,sdkImport:sdkEntry,seed:D.seed,wire:"decimal",config:{rest_routes:N.restRoutes}});
 try{
  const sql=(q)=>f.sql(q);
  const cursor={always:D.pool.always,flip:D.pool.flip,bob:D.pool.bob};
  const fresh=(kind)=>String(cursor[kind]++);
  let keyN=0;const key=(p)=>p+"-"+(++keyN);
  const typed={ok:false,code:"WIRE.RULE_REFUSED",appCode:E.name,msg:E.msg};
  const rejected={ok:false,code:"WIRE.EXTENSION_REJECTED",appCode:E.name,msg:E.msg};
  const flipOutcome=(refusal)=>P.flipAccepted?{ok:true}:refusal;
  const bool=(q)=>sql(q)==="t";

  // ---- transports (each returns a normalized outcome)
  const post=(path,body,token="alice")=>f.post(path,body,{token}).then(r=>r.body);
  const applyHttp=(request,token)=>post("/apply",{key:key("h"),request},token).then(norm);
  const rest=async(path,body,token="alice")=>{
   const r=await fetch(f.base+path,{method:"POST",headers:{authorization:"Bearer "+f.tokens[token],"x-aip-contract":f.fingerprint,"content-type":"application/json","idempotency-key":key("r")},body:JSON.stringify(body)});
   return norm(await r.json());
  };
  const ts={};const tsFor=async(token)=>ts[token]??=await tsClient(f,token);
  const tsApply=async(request,token="alice")=>norm(await (await tsFor(token)).apply(request,{key:key("t")}));
  const tsThrow=async(fn)=>{try{await fn();return {ok:true};}catch(e){return thrown(e);}};
  // Python runs a list of calls in one interpreter and returns one normalized outcome per call.
  const py=(calls,token="alice")=>pythonRun(f,`
from aip_sdk import AipError, rule_refusal
out=[]
for c in json.loads(os.environ["CALLS"]):
    try:
        if c["k"]=="apply":
            r=client.apply(c["request"],key=c["key"])
            if r.get("ok"):
                out.append({"ok":True})
            else:
                o={"ok":False,"code":r.get("code")}
                ref=rule_refusal(r)
                if ref: o["appCode"]=ref.app_code; o["msg"]=str(ref)
                out.append(o)
        elif c["k"]=="read":
            out.append({"ok":True,"rows":len(client.read(c["query"]))})
        elif c["k"]=="operation":
            client.operation(c["name"],c["input"]); out.append({"ok":True})
        elif c["k"]=="enqueue":
            client.jobs.enqueue(c["name"],c["input"],c["key"]); out.append({"ok":True})
    except AipError as e:
        o={"ok":False,"code":e.code}
        if getattr(e,"app_code",None): o["appCode"]=e.app_code; o["msg"]=str(e)
        out.append(o)
print(json.dumps(out))
`,{token,env:{CALLS:JSON.stringify(calls)}});
  const settle=async(id,token="alice")=>until("job to settle",async()=>{const s=(await f.post("/jobs/status",{id},{token})).body;return s.run&&!["QUEUED","RUNNING","CANCEL_REQUESTED"].includes(s.run.state)?s:null;},{tries:600});
  const enqueue=(operation,input,token="alice")=>post("/jobs/enqueue",{operation,input,key:key("j"),delayMs:0},token);
  /** Enqueue and wait: a refused enqueue answers at once, an admitted run is reported by its final state. */
  const job=async(operation,input,token="alice")=>{
   const e=await enqueue(operation,input,token);
   if(!e.ok)return {outcome:norm(e)};
   const s=await settle(e.run.id,token);
   return {outcome:runOutcome(s),run:s.run,id:e.run.id};
  };
  const output=async(id,token="alice")=>(await f.post("/jobs/result",{id},{token})).body.output;
  const jobOut=async(operation,input,token="alice")=>{const r=await job(operation,input,token);return {...r,out:r.run&&r.outcome.ok?await output(r.id,token):undefined};};

  // ---- observers
  const effects=(id)=>({done:bool(D.sql.done(id)),created:bool(D.sql.created(id)),second:bool(D.sql.second(id))});
  const untouched={done:false,created:false,second:false};
  const afterGuard=(ok,n)=>ok?{done:true,created:P.create(n),second:P.second(n)}:untouched;
  const defaultsOf=(id,supplied=false)=>{const text=sql(D.sql.defaults(id,supplied));return text?JSON.parse(text):null;};
  const DEFAULTED={lit:P.literal,other:D.otherDefault,actor:true,now:true};
  const SUPPLIED={...DEFAULTED,lit:N.supply};

  // ---- recorder
  const cell=(item,path,checks,negatives=[])=>{
   const row={domain:D.name,variant,item,path,status:"PASS",checks,negatives};
   MATRIX.push(row);
   try{
    for(const c of [...checks,...negatives])assert.deepEqual(c.observed,c.expected,`${D.name}/${variant} ${item} x ${path}: ${c.name}`);
   }catch(e){row.status="FAIL";throw e;}
  };
  const check=(name,observed,expected)=>({name,expected,observed});
  const na=(item,path,why)=>MATRIX.push({domain:D.name,variant,item,path,status:"NOT_APPLICABLE",why,checks:[],negatives:[]});

  // ---- matrix -------------------------------------------------------------------------------------------------------------
  const badBoxes=0;
  const unauthorizedGuard=async(invoke,effectsVia=effects)=>{
   const id=fresh("always");
   const o=await invoke(id,D.probes.mid,"bob");
   return [check("a caller who is not the owner sees no typed rule detail",{typed:!noTyped(o),state:effectsVia(id)},{typed:false,state:untouched})];
  };
  const invalidGuard=async(invoke,effectsVia=effects)=>{
   const id=fresh("always");
   const o=await invoke(id,badBoxes,"alice");
   return [check("out-of-range input is refused before any rule runs",{typed:!noTyped(o),state:effectsVia(id)},{typed:false,state:untouched})];
  };
  /** One cell for "require" and one for "when" + "default via effect" on a path that carries the transition's input. */
  const guardCells=async(path,invoke,{shapeRefusal=(x)=>x,effectsVia=effects,whenWith=invoke,defaultViaEffect=true}={})=>{
   const alwaysId=fresh("always"),flip=fresh("flip");
   const mid=D.probes.mid;
   const accepted=await invoke(alwaysId,mid);
   const boundary=await invoke(flip,mid);
   // The accepted row above also served as the `when` probe for the mid input; the small input runs on a new row.
   const small=fresh("always");
   const smallOutcome=await whenWith(small,D.probes.small);
   const negatives=[...await unauthorizedGuard(invoke,effectsVia),...await invalidGuard(invoke,effectsVia)];
   cell("require",path,[
    check("measure accepted in both definitions passes",accepted,{ok:true}),
    check("boundary measure follows the one predicate",boundary,flipOutcome(shapeRefusal(typed))),
    check("boundary state: refused leaves nothing, accepted runs the guards",effectsVia(flip),afterGuard(P.flipAccepted,mid)),
   ],negatives);
   cell("effect-when",path,[
    check("mid input: create guard and delete/update guard",{outcome:accepted,...effectsVia(alwaysId)},{outcome:{ok:true},...afterGuard(true,mid)}),
    check("small input: create guard and delete/update guard",{outcome:smallOutcome,...effectsVia(small)},{outcome:{ok:true},...afterGuard(true,D.probes.small)}),
   ],negatives);
   if(defaultViaEffect){
    const row=P.create(mid)?defaultsOf(alwaysId,true):null;
    cell("default",path+" (effect create)",[
     check("a create effect that omits the fields gets the declared defaults",row,P.create(mid)?DEFAULTED:null),
    ]);
   }
  };

  // ===== P1 HTTP /apply ======================================================================================================
  {
   const invoke=(id,n,token="alice")=>applyHttp({apply:N.guarded,target:{ids:[id]},input:{[N.input]:n}},token);
   await guardCells("HTTP /apply",invoke);
   // Field defaults through a public create.
   const id1=fresh("always"),id2=fresh("always"),id3=fresh("always");
   const omitted=await applyHttp({atomic:[{create:N.childRes,values:N.createValues(id1)}]});
   const supplied=await applyHttp({atomic:[{create:N.childRes,values:N.createValues(id2,N.supply)}]});
   const unlisted=await applyHttp({atomic:[{create:N.childRes,values:N.unlisted(id3)}]});
   const nulled=await applyHttp({atomic:[{create:N.childRes,values:N.nullLiteral(id3)}]});
   const anon=await f.post("/apply",{key:key("h"),request:{atomic:[{create:N.childRes,values:N.createValues(id3)}]}},{token:""});
   const foreign=await applyHttp({atomic:[{create:N.childRes,values:N.createValues(fresh("bob"))}]});
   cell("default","HTTP /apply (create)",[
    check("omitted fields are filled by the server",{outcome:omitted,row:defaultsOf(id1)},{outcome:{ok:true},row:DEFAULTED}),
    check("a listed field is a choice: the supplied value wins",{outcome:supplied,row:defaultsOf(id2)},{outcome:{ok:true},row:SUPPLIED}),
   ],[
    check("a field the create does not list cannot be sent",{outcome:unlisted.code,rows:sql(D.sql.children(id3))},{outcome:"WIRE.FIELD_NOT_EXPOSED",rows:"0"}),
    check("explicit null is never read as omitted",{outcome:nulled.code,rows:sql(D.sql.children(id3))},{outcome:"WIRE.BAD_VALUE",rows:"0"}),
    check("an anonymous caller is refused and nothing is stored",{ok:anon.body.ok,rows:sql(D.sql.children(id3))},{ok:false,rows:"0"}),
    check("a target the caller cannot see is refused without rule detail",{typed:!noTyped(foreign)},{typed:false}),
   ]);
   // Budget preset through /read.
   const reads=[];for(const limit of D.limits){const b=(await f.post("/read",{query:{read:N.read,select:["id"],limit}},{token:"alice"})).body;reads.push(b.ok?{ok:true,rows:b.rows.length}:{ok:false,code:b.code});}
   const none=await f.post("/read",{query:{read:N.read,select:["id"],limit:1}},{token:""});
   const badLimit=(await f.post("/read",{query:{read:N.read,select:["id"],limit:0}},{token:"alice"})).body;
   const mine=(await f.post("/read",{query:{read:N.read,select:["id"],limit:D.limits[0]}},{token:"bob"})).body;
   cell("preset","HTTP /read",[
    check("limits at/below the preset pass, above it are refused",reads,D.limits.map(l=>l<=P.rows?{ok:true,rows:l}:{ok:false,code:"WIRE.ROWS_EXCEEDED"})),
   ],[
    check("a caller without a token sees no row",none.body.ok===true?none.body.rows.length:0,0),
    check("a non-positive limit is refused",{ok:badLimit.ok},{ok:false}),
    check("another caller only ever sees their own rows",mine.rows.every(r=>Number(r.id)>=D.pool.bob),true),
   ]);
  }

  // ===== P2 REST alias =======================================================================================================
  {
   const invoke=(id,n,token="alice")=>rest(N.restApply(id),{input:{[N.input]:n}},token);
   await guardCells("REST alias POST apply",invoke);
   const id1=fresh("always"),id2=fresh("always");
   const omitted=await rest(N.restCreate,N.createValues(id1));
   const unlisted=await rest(N.restCreate,N.unlisted(id2));
   const foreign=await rest(N.restCreate,N.createValues(fresh("bob")));
   cell("default","REST alias POST create",[
    check("omitted fields are filled by the server",{outcome:omitted,row:defaultsOf(id1)},{outcome:{ok:true},row:DEFAULTED}),
   ],[
    check("a field outside the public create contract is refused",{typed:!noTyped(unlisted),rows:sql(D.sql.children(id2))},{typed:false,rows:"0"}),
    check("a target the caller cannot see is refused without rule detail",{typed:!noTyped(foreign)},{typed:false}),
   ]);
   na("preset","REST alias","REST read aliases bind a native keyed read operation, not an `expose read` budget; the alias has no preset to share");
  }

  // ===== P3 sync /operation ==================================================================================================
  {
   const op=(m,token="alice")=>post("/operation",{operation:N.quote,input:N.quoteIn(m)},token).then(norm);
   const ok=await op(D.measures.always),flipped=await op(D.measures.flip);
   cell("require","sync /operation",[
    check("measure accepted in both definitions passes",ok,{ok:true}),
    check("boundary measure follows the one predicate",flipped,flipOutcome(typed)),
   ],[
    check("a caller who fails allow gets ACCESS_DENIED, no typed detail",await op(D.measures.flip,"bob"),{ok:false,code:"WIRE.ACCESS_DENIED"}),
    check("a value outside the declared input type is refused before the rule",(await op(100000)).code,"WIRE.BAD_VALUE"),
   ]);
   for(const item of ["effect-when","default","preset"])na(item,"sync /operation","a read operation writes nothing and has no row budget");
  }

  // ===== P4 atomic bundle ====================================================================================================
  {
   const mid=D.probes.mid;
   const step=(id,n)=>({apply:N.guarded,target:{ids:[id]},input:{[N.input]:n}});
   const invoke=(id,n,token="alice")=>applyHttp({atomic:[step(id,n)]},token);
   await guardCells("atomic bundle",invoke);
   // All or nothing: the second step is the boundary row, so the first (always accepted) step is rolled back when it is refused.
   const a=fresh("always"),b=fresh("flip");
   const two=await applyHttp({atomic:[step(a,mid),step(b,mid)]});
   cell("require","atomic bundle (two steps)",[
    check("the bundle is refused as a whole with the declared error, or accepted whole",two,flipOutcome(typed)),
    check("the first step is rolled back when the second is refused",{a:effects(a),b:effects(b)},P.flipAccepted?{a:afterGuard(true,mid),b:afterGuard(true,mid)}:{a:untouched,b:untouched}),
   ]);
   const c=fresh("always"),createFirst=await applyHttp({atomic:[{create:N.childRes,values:N.createValues(c)},step(c,mid)]});
   cell("default","atomic bundle (create + apply)",[
    check("a create inside a bundle gets the same defaults",{outcome:createFirst,row:defaultsOf(c)},{outcome:{ok:true},row:DEFAULTED}),
   ]);
   na("preset","atomic bundle","a bundle writes; reads do not take part");
  }

  // ===== P5 compose ==========================================================================================================
  {
   const compose=(id,token="alice")=>applyHttp(N.composeReq(id),token);
   const a=fresh("always"),flip=fresh("flip");
   const ok=await compose(a),flipped=await compose(flip);
   const foreign=await compose(fresh("bob"),"alice");
   cell("require","compose",[
    check("measure accepted in both definitions passes",ok,{ok:true}),
    check("boundary measure follows the one predicate",flipped,flipOutcome(typed)),
    check("refused compose leaves neither the transition nor the created row",{rel:bool(D.sql.relDone(flip)),children:sql(D.sql.children(flip))},P.flipAccepted?{rel:true,children:"1"}:{rel:false,children:"0"}),
   ],[
    check("a target the caller cannot see is refused without rule detail",{typed:!noTyped(foreign)},{typed:false}),
   ]);
   cell("default","compose (create step)",[
    check("the created row of a compose step gets the defaults",defaultsOf(a),DEFAULTED),
   ]);
   na("effect-when","compose","a compose transition cannot declare `input`, so its effects cannot read one");
   na("preset","compose","a compose writes; reads do not take part");
  }

  // ===== P6 write extension (ctx.data.apply under /apply) ====================================================================
  {
   const invoke=(id,n,token="alice")=>applyHttp({extension:N.ext,input:N.extIn(id,n)},token);
   await guardCells("write extension /apply",invoke,{shapeRefusal:()=>rejected});
   na("default","write extension /apply","no extension-owned create: the created row of the transition effect is recorded above");
  }

  // ===== P7 durable job enqueue ==============================================================================================
  {
   // Transition rule reached inside a job body: the run fails once with the declared error in the rejection columns.
   const invoke=async(id,n,token="alice")=>(await job(N.dispatchJob,N.dispatchIn(id,n),token)).outcome;
   await guardCells("durable job (ctx.data.apply)",invoke,{shapeRefusal:()=>rejected});
   // Operation-level require is decided at enqueue, creating no run.
   const before=sql("SELECT count(*) FROM ${S}.aip_jobs");
   const ok=await job(N.reserve,N.reserveIn(D.measures.always));
   const flipped=await enqueue(N.reserve,N.reserveIn(D.measures.flip));
   const refusedNoRun=sql("SELECT count(*) FROM ${S}.aip_jobs");
   const bobEnq=await enqueue(N.reserve,N.reserveIn(D.measures.flip),"bob");
   const badEnq=await enqueue(N.reserve,N.reserveIn(100000));
   const flippedRun=P.flipAccepted?await settle(flipped.run.id):null;
   cell("require","durable job enqueue (operation require)",[
    check("measure accepted in both definitions is admitted",ok.outcome,{ok:true}),
    check("boundary measure follows the one predicate at enqueue",P.flipAccepted?{ok:flipped.ok}:norm(flipped),P.flipAccepted?{ok:true}:typed),
    check("a refused enqueue creates no run",P.flipAccepted?true:refusedNoRun===String(Number(before)+1),true),
    ...(P.flipAccepted?[check("the admitted boundary run completes",runOutcome(flippedRun),{ok:true})]:[]),
   ],[
    check("a caller who fails allow gets ACCESS_DENIED, no typed detail",norm(bobEnq),{ok:false,code:"WIRE.ACCESS_DENIED"}),
    check("invalid input is refused before the rule",badEnq.code,"WIRE.BAD_VALUE"),
   ]);
   // Defaults through a job-owned create.
   const c=fresh("always");
   const created=await job(N.scanJob,N.scanIn(c));
   const foreign=await job(N.scanJob,N.scanIn(fresh("bob")));
   cell("default","durable job (ctx.data.create)",[
    check("a create made by a job gets the defaults",{outcome:created.outcome,row:defaultsOf(c)},{outcome:{ok:true},row:DEFAULTED}),
   ],[
    check("a target the caller cannot see ends the run without rule detail",{typed:!noTyped(foreign.outcome)},{typed:false}),
   ]);
   // Preset through a job-owned read.
   const reads=[];for(const limit of D.limits){const o=await jobOut(N.readJob,{limit});reads.push(o.out?{rows:o.out.rows,code:o.out.code}:o.outcome);}
   cell("preset","durable job (ctx.data.read)",[
    check("limits at/below the preset read, above it are refused by the same budget",reads,D.limits.map(l=>l<=P.rows?{rows:l,code:"OK"}:{rows:0,code:"WIRE.ROWS_EXCEEDED"})),
   ]);
  }

  // ===== P8 nested ctx.jobs child ============================================================================================
  {
   // A child is admitted like a request of the parent's principal. Worker code only ever receives the platform code of a refused child
   // (never the appCode), so a parent that catches sees `WIRE.RULE_REFUSED`; a parent that does not catch ends with the declared error
   // in its rejection columns (child admission), or with a plain extension error when the refusal happened inside the child's body.
   const nestedOut=async(operation,input,token="alice")=>{const r=await jobOut(operation,input,token);return r.out??r.outcome;};
   const seenBy=(o)=>({ok:o.ok,code:o.code});
   const OK={ok:true,code:"OK"};
   const reserveOk=await nestedOut(N.viaReserve,N.reserveIn(D.measures.always));
   const reserveFlip=await nestedOut(N.viaReserve,N.reserveIn(D.measures.flip));
   const rawOk=(await job(N.rawReserve,N.reserveIn(D.measures.always))).outcome;
   const rawFlip=(await job(N.rawReserve,N.reserveIn(D.measures.flip))).outcome;
   const bobNested=await nestedOut(N.viaReserve,N.reserveIn(D.measures.flip),"bob");
   cell("require","nested ctx.jobs child (child admission)",[
    check("catching parent, measure accepted in both definitions",seenBy(reserveOk),OK),
    check("catching parent: the child's require is decided by the one predicate",seenBy(reserveFlip),P.flipAccepted?OK:{ok:false,code:"WIRE.RULE_REFUSED"}),
    check("uncaught: measure accepted in both definitions",rawOk,{ok:true}),
    check("uncaught: the parent run ends with the declared error and text",rawFlip,flipOutcome(rejected)),
   ],[
    check("a caller who fails the child's allow sees no typed detail",{ok:bobNested.ok,typed:bobNested.code==="WIRE.RULE_REFUSED"||bobNested.appCode!==undefined},{ok:false,typed:false}),
   ]);
   const mid=D.probes.mid,small=D.probes.small;
   const a=fresh("always"),b=fresh("flip"),s=fresh("always");
   const dispatchA=await nestedOut(N.viaDispatch,N.dispatchIn(a,mid));
   const dispatchB=await nestedOut(N.viaDispatch,N.dispatchIn(b,mid));
   const dispatchS=await nestedOut(N.viaDispatch,N.dispatchIn(s,small));
   cell("effect-when","nested ctx.jobs child (child body)",[
    check("mid input: create guard and delete/update guard",{parent:seenBy(dispatchA),...effects(a)},{parent:OK,...afterGuard(true,mid)}),
    check("small input: create guard and delete/update guard",{parent:seenBy(dispatchS),...effects(s)},{parent:OK,...afterGuard(true,small)}),
   ]);
   const rawBody=(await job(N.rawDispatch,N.dispatchIn(fresh("flip"),mid))).outcome;
   cell("require","nested ctx.jobs child (child body transition)",[
    check("the transition's require inside the child's body is decided by the same predicate, state follows",{ok:dispatchB.ok===true||dispatchB.code===undefined,state:effects(b)},{ok:P.flipAccepted,state:afterGuard(P.flipAccepted,mid)}),
    check("catching parent sees only the platform code of a refused child body",P.flipAccepted?null:seenBy(dispatchB),P.flipAccepted?null:{ok:false,code:"WIRE.EXTENSION_REJECTED"}),
    check("uncaught refusal inside a child body ends the parent without typed detail",P.flipAccepted?{ok:true}:rawBody,P.flipAccepted?{ok:true}:{ok:false,code:"WIRE.EXTENSION_ERROR"}),
   ]);
   const c=fresh("always");
   const created=await nestedOut(N.viaScan,N.scanIn(c));
   cell("default","nested ctx.jobs child (ctx.data.create)",[
    check("a create made by a child gets the defaults",{parent:seenBy(created),row:defaultsOf(c)},{parent:OK,row:DEFAULTED}),
   ]);
   const reads=[];for(const limit of D.limits){const o=await nestedOut(N.viaRead,{limit});reads.push({rows:o.rows,code:o.code});}
   cell("preset","nested ctx.jobs child (ctx.data.read)",[
    check("limits at/below the preset read, above it are refused by the same budget",reads,D.limits.map(l=>l<=P.rows?{rows:l,code:"OK"}:{rows:0,code:"WIRE.ROWS_EXCEEDED"})),
   ]);
  }

  // ===== P9 workflow steps ===================================================================================================
  {
   const steps=(id)=>JSON.parse(sql("SELECT COALESCE(json_object_agg(step,json_build_object('state',state,'error',error)),'{}'::json) FROM ${S}.aip_workflow_steps WHERE run_id='"+id+"'"));
   const runFlow=async(id,m,probe,token="alice")=>{const r=await job(N.flow,N.flowIn(id,m,probe),token);return {...r,steps:r.id?steps(r.id):{}};};
   // `require` at step admission: the first step is the operation whose require decides; a refusal stops the flow before any later step.
   const fA=fresh("always"),fF=fresh("flip");
   const probe=D.wfProbes[1];
   const okRun=await runFlow(fA,D.measures.always,probe);
   const flipRun=await runFlow(fF,D.measures.flip,probe);
   const stepState=(r,name)=>r.steps[name]?.state??"ABSENT";
   cell("require","workflow step (step admission)",[
    check("measure accepted in both definitions runs the flow",okRun.outcome,{ok:true}),
    check("the boundary measure follows the one predicate at step admission",flipRun.outcome,P.flipAccepted?{ok:true}:{ok:false,code:"WIRE.RULE_REFUSED"}),
    check("a refused step names the declared error and no later step starts",P.flipAccepted?null:{gate:flipRun.steps[N.flowGate]?.error,later:stepState(flipRun,"dispatch")!=="ABSENT"&&stepState(flipRun,"close")!=="ABSENT"},P.flipAccepted?null:{gate:"WIRE.RULE_REFUSED "+E.name,later:false}),
   ],[
    check("a caller who fails the step's allow sees no typed detail",await(async()=>{const r=await runFlow(fresh("bob"),D.measures.flip,probe,"bob");return {typed:r.steps[N.flowGate]?.error?.startsWith("WIRE.RULE_REFUSED")===true};})(),{typed:false}),
   ]);
   // Effect guards reached through the flow's transition step.
   cell("effect-when","workflow step (transition inside a step job)",[
    check("effects follow the same guards as every other path",effects(fA),afterGuard(true,probe.n)),
   ]);
   // Step `when`: both probes on accepted rows.
   const results=[];
   for(const p of D.wfProbes){
    const id=fresh("always");
    const r=await runFlow(id,D.measures.always,p);
    results.push({outcome:r.outcome,step:stepState(r,N.flowStep),created:Number(sql(D.sql.plain(id)))>0});
   }
   cell("workflow-when","workflow step",[
    check("the guarded step runs or is SKIPPED by the one condition, later work is unaffected",results,D.wfProbes.map(p=>({outcome:{ok:true},step:P.ranStep(p)?"SUCCEEDED":"SKIPPED",created:P.ranStep(p)}))),
   ],[
    check("a start with a missing workflow input is refused",(await enqueue(N.flow,{},"alice")).code,"WIRE.BAD_VALUE"),
    check("another caller cannot read the run",(await (async()=>{const e=await enqueue(N.flow,N.flowIn(fresh("always"),D.measures.always,D.wfProbes[0]));return (await f.post("/jobs/status",{id:e.run.id},{token:"bob"})).body.code;})()),"WIRE.NOT_FOUND"),
   ]);
   // Defaults made by the guarded step's create.
   const ranId=fresh("always");
   const ran=D.wfProbes.find(p=>P.ranStep(p));
   assert.ok(ran,"at least one probe runs the guarded step in every variant");
   await runFlow(ranId,D.measures.always,ran);
   cell("default","workflow step (ctx.data.create in a step job)",[
    check("a create made by a step job gets the defaults",defaultsOf(ranId),DEFAULTED),
   ]);
   na("preset","workflow step","a step runs a job; the job-read cell covers the preset");
   // A workflow cannot be a ctx.jobs child, so the workflow-step `when` has no nested path: the definition is refused statically.
   const probePath=join(f.dir,"probe.aip");
   writeFileSync(probePath,definition+`\noperation job probeParent { input { n: Int(1..2) } output { ok: Bool } allow actor != null access jobs.${N.flow} effect managed deadline 20s implementation "${D.name}.probeParent" }\n`);
   const checked=run(binary,["service","check",probePath],{allowFail:true});
   assert.notEqual(checked.status,0,"a parent that lists a workflow under jobs.* is refused");
   assert.equal(JSON.parse(checked.stdout||checked.stderr).diagnostics[0].code,"DEF.UNKNOWN_SYMBOL");
   na("workflow-when","nested ctx.jobs child","a workflow is not callable by ctx.jobs.run: `access jobs.<workflow>` is refused statically with DEF.UNKNOWN_SYMBOL (asserted)");
   na("workflow-when","REST alias / sync /operation / bundle / compose / write extension","these paths carry a transition, a create or a read; only a durable job enqueue starts a workflow");
  }

  // ===== P10 TypeScript SDK ==================================================================================================
  {
   const invoke=(id,n,token="alice")=>tsApply({apply:N.guarded,target:{ids:[id]},input:{[N.input]:n}},token);
   await guardCells("TypeScript SDK apply",invoke);
   const client=await tsFor("alice");
   const {ruleRefusal}=await import("file://"+sdkEntry);
   const refusedResult=await client.apply({apply:N.guarded,target:{ids:[fresh("flip")]},input:{[N.input]:D.probes.mid}},{key:key("t")});
   const helper=P.flipAccepted?null:ruleRefusal(refusedResult);
   cell("require","TypeScript SDK ruleRefusal helper",[
    check("the SDK helper reads the declared refusal from the result",P.flipAccepted?null:{appCode:helper?.appCode,message:helper?.message},P.flipAccepted?null:{appCode:E.name,message:E.msg}),
   ]);
   const op=(m,token="alice")=>tsFor(token).then(c=>tsThrow(()=>c.operation(N.quote,N.quoteIn(m))));
   const enq=(m,token="alice")=>tsFor(token).then(c=>tsThrow(()=>c.jobs.enqueue(N.reserve,N.reserveIn(m),{key:key("t")})));
   cell("require","TypeScript SDK operation / jobs.enqueue",[
    check("operation: accepted measure",await op(D.measures.always),{ok:true}),
    check("operation: boundary measure",await op(D.measures.flip),flipOutcome(typed)),
    check("jobs.enqueue: accepted measure",await enq(D.measures.always),{ok:true}),
    check("jobs.enqueue: boundary measure",await enq(D.measures.flip),flipOutcome(typed)),
   ],[
    check("operation: a caller who fails allow gets ACCESS_DENIED",await op(D.measures.flip,"bob"),{ok:false,code:"WIRE.ACCESS_DENIED"}),
    check("jobs.enqueue: a caller who fails allow gets ACCESS_DENIED",await enq(D.measures.flip,"bob"),{ok:false,code:"WIRE.ACCESS_DENIED"}),
   ]);
   const i1=fresh("always"),i2=fresh("always");
   const omitted=await tsApply({atomic:[{create:N.childRes,values:N.createValues(i1)}]});
   const unlisted=await tsApply({atomic:[{create:N.childRes,values:N.unlisted(i2)}]});
   cell("default","TypeScript SDK apply (create)",[
    check("omitted fields are filled by the server",{outcome:omitted,row:defaultsOf(i1)},{outcome:{ok:true},row:DEFAULTED}),
   ],[
    check("an unlisted field is refused",unlisted.code,"WIRE.FIELD_NOT_EXPOSED"),
   ]);
   const reads=[];for(const limit of D.limits)reads.push(await tsThrow(async()=>{const r=await client.read({read:N.read,select:["id"],limit});assert.equal(r.rows.length,limit);}));
   cell("preset","TypeScript SDK read",[
    check("limits at/below the preset pass, above it raise the budget error",reads,D.limits.map(l=>l<=P.rows?{ok:true}:{ok:false,code:"WIRE.ROWS_EXCEEDED"})),
   ]);
   const wf=[];
   for(const p of D.wfProbes){
    const id=fresh("always");
    const q=await client.jobs.enqueue(N.flow,N.flowIn(id,D.measures.always,p),{key:key("t")});
    const s=await settle(q.id);
    wf.push({outcome:runOutcome(s),created:Number(sql(D.sql.plain(id)))>0});
   }
   cell("workflow-when","TypeScript SDK jobs.enqueue",[
    check("the guarded step runs or is skipped by the one condition",wf,D.wfProbes.map(p=>({outcome:{ok:true},created:P.ranStep(p)}))),
   ],[
    check("an input the workflow does not declare is refused",await tsThrow(()=>client.jobs.enqueue(N.flow,{},{key:key("t")})).then(o=>o.code),"WIRE.BAD_VALUE"),
   ]);
  }

  // ===== P11 Python SDK ======================================================================================================
  {
   const mid=D.probes.mid;
   const a=fresh("always"),b=fresh("flip"),c=fresh("always"),i1=fresh("always"),i2=fresh("always");
   const step=(id,n)=>({apply:N.guarded,target:{ids:[id]},input:{[N.input]:n}});
   const results=py([
    {k:"apply",request:step(a,mid),key:key("p")},
    {k:"apply",request:step(b,mid),key:key("p")},
    {k:"apply",request:step(c,D.probes.small),key:key("p")},
    {k:"operation",name:N.quote,input:N.quoteIn(D.measures.always)},
    {k:"operation",name:N.quote,input:N.quoteIn(D.measures.flip)},
    {k:"enqueue",name:N.reserve,input:N.reserveIn(D.measures.always),key:key("p")},
    {k:"enqueue",name:N.reserve,input:N.reserveIn(D.measures.flip),key:key("p")},
    {k:"apply",request:{atomic:[{create:N.childRes,values:N.createValues(i1)}]},key:key("p")},
    {k:"apply",request:{atomic:[{create:N.childRes,values:N.unlisted(i2)}]},key:key("p")},
    ...D.limits.map(limit=>({k:"read",query:{read:N.read,select:["id"],limit}})),
    {k:"apply",request:step(fresh("always"),badBoxes),key:key("p")},
   ]);
   const [rA,rB,rC,opOk,opFlip,enqOk,enqFlip,createOk,createBad,...rest2]=results;
   const reads=rest2.slice(0,D.limits.length),badInput=rest2[D.limits.length];
   const bobResults=py([{k:"operation",name:N.quote,input:N.quoteIn(D.measures.flip)},{k:"enqueue",name:N.reserve,input:N.reserveIn(D.measures.flip),key:key("p")},{k:"apply",request:step(fresh("always"),mid),key:key("p")}],"bob");
   cell("require","Python SDK apply / operation / jobs.enqueue",[
    check("apply: accepted measure",rA,{ok:true}),
    check("apply: boundary measure (rule_refusal helper fills appCode/msg)",rB,flipOutcome(typed)),
    check("operation: accepted measure",opOk,{ok:true}),
    check("operation: boundary measure",opFlip,flipOutcome(typed)),
    check("jobs.enqueue: accepted measure",enqOk,{ok:true}),
    check("jobs.enqueue: boundary measure",enqFlip,flipOutcome(typed)),
   ],[
    check("operation: a caller who fails allow gets ACCESS_DENIED",bobResults[0],{ok:false,code:"WIRE.ACCESS_DENIED"}),
    check("jobs.enqueue: a caller who fails allow gets ACCESS_DENIED",bobResults[1],{ok:false,code:"WIRE.ACCESS_DENIED"}),
    check("apply: a caller who is not the owner sees no typed detail",{typed:!noTyped(bobResults[2])},{typed:false}),
    check("apply: out-of-range input is refused before the rule",{typed:!noTyped(badInput)},{typed:false}),
   ]);
   cell("effect-when","Python SDK apply",[
    check("mid input",{outcome:rA,...effects(a)},{outcome:{ok:true},...afterGuard(true,mid)}),
    check("small input",{outcome:rC,...effects(c)},{outcome:{ok:true},...afterGuard(true,D.probes.small)}),
   ]);
   cell("default","Python SDK apply (create)",[
    check("omitted fields are filled by the server",{outcome:createOk,row:defaultsOf(i1)},{outcome:{ok:true},row:DEFAULTED}),
   ],[
    check("an unlisted field is refused",createBad.code,"WIRE.FIELD_NOT_EXPOSED"),
   ]);
   cell("preset","Python SDK read",[
    check("limits at/below the preset pass, above it raise the budget error",reads.map(r=>r.ok?{ok:true}:{ok:false,code:r.code}),D.limits.map(l=>l<=P.rows?{ok:true}:{ok:false,code:"WIRE.ROWS_EXCEEDED"})),
   ]);
   const wfCalls=D.wfProbes.map(p=>({id:fresh("always"),p}));
   const enq=py(wfCalls.map(({id,p})=>({k:"enqueue",name:N.flow,input:N.flowIn(id,D.measures.always,p),key:key("p")})));
   const badEnq=py([{k:"enqueue",name:N.flow,input:{},key:key("p")}]);
   const wf=[];
   for(const [i,{id,p}] of wfCalls.entries()){
    assert.deepEqual(enq[i],{ok:true});
    const run=await until("workflow run",async()=>{const r=sql("SELECT id||' '||state FROM ${S}.aip_jobs WHERE operation='"+N.flow+"' AND input->>'"+Object.keys(N.flowIn(id,D.measures.always,p))[0]+"'='"+id+"'");return r&&!/ (QUEUED|RUNNING)$/.test(r)?r:null;},{tries:600});
    wf.push({outcome:run.endsWith(" SUCCEEDED")?{ok:true}:{ok:false,state:run.split(" ")[1]},created:Number(sql(D.sql.plain(id)))>0});
   }
   cell("workflow-when","Python SDK jobs.enqueue",[
    check("the guarded step runs or is skipped by the one condition",wf,D.wfProbes.map(p=>({outcome:{ok:true},created:P.ranStep(p)}))),
   ],[
    check("an input the workflow does not declare is refused",badEnq[0].code,"WIRE.BAD_VALUE"),
   ]);
  }
 }finally{await f.stop();}
}

for(const D of [WAREHOUSE,CLINIC])for(const edited of [null,...ITEMS])test(`cross-path matrix: ${D.name} (${edited?"only the "+edited+" token edited":"base definition"})`,{timeout:900000},()=>runDomain(D,edited));

// The base run and each single-token run have identical requests; only the definition differs. Every applicable cell of the edited item
// must therefore have moved, so one edit in one place changes that item on every path that reaches it.
const DELTA_ITEM={require:"require",preset:"preset",default:"default",when:"effect-when",wfwhen:"workflow-when"};
test("one edit in one place moves every applicable path of that item",()=>{
 const key=(r)=>r.domain+"|"+r.item+"|"+r.path;
 const report={};
 for(const D of [WAREHOUSE,CLINIC]){
  const base=new Map(MATRIX.filter(r=>r.domain===D.name&&r.variant==="base").map(r=>[key(r),r]));
  assert.ok(base.size>0,"the base matrix ran");
  for(const edited of ITEMS){
   const run=MATRIX.filter(r=>r.domain===D.name&&r.variant==="edit:"+edited);
   assert.equal(run.length,base.size,"the edited run has the same cells as the base run: "+D.name+" "+edited);
   const moved=[],stayed=[],otherMoved=[];
   for(const cell of run){
    const before=base.get(key(cell));
    assert.ok(before,"every edited cell has a base cell: "+key(cell));
    assert.equal(cell.status,before.status,"a cell is applicable in the base and the edited run alike: "+key(cell));
    if(cell.status!=="PASS")continue;
    const changed=JSON.stringify(before.checks.map(c=>c.observed))!==JSON.stringify(cell.checks.map(c=>c.observed));
    if(cell.item===DELTA_ITEM[edited])(changed?moved:stayed).push(cell.path);
    else if(changed)otherMoved.push(cell.item+" | "+cell.path);
   }
   report[D.name+" / "+edited]={moved:moved.length,unmoved:stayed,otherItemsMoved:otherMoved.length};
   assert.ok(moved.length>0,"editing the "+edited+" token moved the cells of that item");
   assert.deepEqual(stayed,[],"every cell of the edited item moved ("+D.name+", "+edited+")");
  }
 }
 console.log(JSON.stringify(report));
});
