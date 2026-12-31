import {createHash} from "node:crypto";
import {planReceiptImport} from "./manifest.mjs";

// Fixture-only target binding and transactional link installation. The prior
// independent planner owns source reconciliation; this adapter adds the actual
// test schema and UUID-to-generated-certificate reverse pointers.
const object=(v,keys)=>v!==null&&typeof v==="object"&&!Array.isArray(v)&&
  Object.keys(v).length===keys.length&&keys.every(k=>Object.hasOwn(v,k));
const fail=code=>{throw new Error(code);};
const uuid=v=>typeof v==="string"&&/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/u.test(v);
const ordinal=v=>typeof v==="string"&&/^[1-9][0-9]*$/u.test(v)&&BigInt(v)<9223372036854775807n;
const hash=v=>createHash("sha256").update(JSON.stringify(v)).digest("hex");
function allocatorOf(v){
 if(!object(v,["increment","cache","cycle","max"])||v.increment!=="1"||v.cache!=="1"||v.cycle!==false||v.max!=="9223372036854775807")fail("IMPORT_ALLOCATOR_UNSUPPORTED");
 return {increment:v.increment,cache:v.cache,cycle:v.cycle,max:v.max};
}
function targetOf(v){
 if(!object(v,["database","schema","definitionDigest","structureDigest"])||typeof v.database!=="string"||typeof v.schema!=="string"||
    !/^aip_test_[a-z0-9_]+$/u.test(v.database)||!/^aip_sem_[0-9a-f]{24}$/u.test(v.schema)||
    typeof v.definitionDigest!=="string"||!/^[0-9a-f]{64}$/u.test(v.definitionDigest)||
    typeof v.structureDigest!=="string"||!/^[0-9a-f]{64}$/u.test(v.structureDigest))fail("BAD_TEST_TARGET");
 return {database:v.database,schema:v.schema,definitionDigest:v.definitionDigest,structureDigest:v.structureDigest};
}
function linksOf(v){
 if(!Array.isArray(v))fail("BAD_LINK_INVENTORY");
 const used=new Set();
 const rows=v.map(row=>{
  if(!object(row,["reading","ordinal","legacy","admitted","visible","retired"])||!uuid(row.reading)||(row.ordinal!==null&&!ordinal(row.ordinal))||
     ![row.legacy,row.admitted,row.visible,row.retired].every(v=>typeof v==="boolean"))fail("BAD_LINK_INVENTORY");
  if(used.has(row.reading))fail("DUPLICATE_LINK");
  used.add(row.reading);
  return {reading:row.reading,ordinal:row.ordinal,legacy:row.legacy,admitted:row.admitted,visible:row.visible,retired:row.retired};
 });
 return rows.sort((a,b)=>a.reading.localeCompare(b.reading));
}
export function planTargetedImport(manifest,snapshot){
 if(!object(manifest,["revision","sourceHighWater","receipts","sourceLabel"])||
    !object(snapshot,["target","revision","expectedReadings","existingReceipts","allocatedHighWater","links","sourceLabel","allocator"]))fail("BAD_SHAPE");
 const {target,links,sourceLabel,allocator,...source}=snapshot;
 const {sourceLabel:manifestLabel,...archive}=manifest;
 if(typeof sourceLabel!=="string"||!sourceLabel.trim()||[...sourceLabel].length>120||sourceLabel.includes("\0")||sourceLabel!==manifestLabel)fail("SOURCE_LABEL_MISMATCH");
 const actualTarget=targetOf(target),actualAllocator=allocatorOf(allocator);
 const core=planReceiptImport(archive,source);
 const canonicalLinks=linksOf(links),byReading=new Map(canonicalLinks.map(r=>[r.reading,r.ordinal]));
 const receipts=new Map(core.existing.map(r=>[r.reading,r.ordinal]));
 for(const row of canonicalLinks){
  if(row.ordinal!==null&&receipts.get(row.reading)!==row.ordinal)fail("CONFLICTING_LINK");
 }
 const physicalHistory=canonicalLinks.filter(r=>r.legacy).map(r=>r.reading).sort();
 if(JSON.stringify(physicalHistory)!==JSON.stringify(core.expected))fail("INCOMPLETE_SOURCE_INVENTORY");
 const updates=[];
 for(const row of core.imported){
  if(!byReading.has(row.reading))fail("MISSING_TARGET_ROW");
  if(byReading.get(row.reading)===null)updates.push(row);
  else if(byReading.get(row.reading)!==row.ordinal)fail("CONFLICTING_LINK");
 }
 const payload={format:"ordinary-targeted-certificate-history/1",target:actualTarget,allocator:actualAllocator,sourceLabel,core,links:canonicalLinks,updates,activationAuthorized:false};
 return {...payload,digest:hash(payload)};
}
export function approveTargetedImport(manifest,snapshot,approval){
 const plan=planTargetedImport(manifest,snapshot);
 if(typeof approval!=="string"||approval!==plan.digest)fail("PLAN_CHANGED");
 return plan;
}
export function targetedFixtureSql(plan){
 const {digest,...payload}=plan;
 if(typeof digest!=="string"||hash(payload)!==digest)fail("PLAN_CHANGED");
 const {target,core,links,updates,allocator}=payload;
 allocatorOf(allocator);
 const checked=targetOf(target);
 const linkState=JSON.stringify(linksOf(links).map(r=>[r.reading,r.ordinal,r.legacy,r.admitted,r.visible,r.retired]));
 const existing=JSON.stringify(core.existing.map(r=>[r.ordinal,r.reading]));
 for(const r of [...core.existing,...core.insert,...updates])if(!uuid(r.reading)||!ordinal(r.ordinal))fail("BAD_PLAN_ROW");
 const current=BigInt(core.allocatedHighWater),high=BigInt(core.highWater);
 if(current<0n||high<current||high>=9223372036854775807n)fail("BAD_PLAN_WATER");
 return [
  "BEGIN",
  "SET LOCAL lock_timeout='150ms'",
  // The product deployment transaction lock namespace is owned by
  // aip-migrate/src/lib.rs and used by the service shared writer fence.
  "SELECT pg_advisory_xact_lock(1095323725,hashtext('${S}'))",
  "LOCK TABLE ${S}.certificate,${S}.specimen IN SHARE ROW EXCLUSIVE MODE",
  "DO $$ BEGIN IF current_database()<>'"+checked.database+"' OR '${S}'<>'"+checked.schema+"' OR (SELECT facts_digest FROM ${S}.aip_migrate_meta WHERE singleton=true) IS DISTINCT FROM '"+checked.definitionDigest+"' OR (SELECT structure_digest FROM ${S}.aip_migrate_meta WHERE singleton=true) IS DISTINCT FROM '"+checked.structureDigest+"' THEN RAISE EXCEPTION 'IMPORT_TARGET_CHANGED'; END IF; IF (SELECT COALESCE(jsonb_agg(jsonb_build_array(id::text,specimen_id::text) ORDER BY id),'[]'::jsonb) FROM ${S}.certificate) IS DISTINCT FROM '"+existing+"'::jsonb OR (SELECT COALESCE(jsonb_agg(jsonb_build_array(id::text,certificate_id::text,legacy,admitted,visible,retired) ORDER BY id),'[]'::jsonb) FROM ${S}.specimen) IS DISTINCT FROM '"+linkState+"'::jsonb OR (SELECT CASE WHEN is_called THEN last_value ELSE last_value-1 END FROM ${S}.certificate_id_seq)<>"+current.toString()+" THEN RAISE EXCEPTION 'IMPORT_SNAPSHOT_CHANGED'; END IF; IF NOT EXISTS (SELECT 1 FROM pg_sequence WHERE seqrelid='${S}.certificate_id_seq'::regclass AND seqincrement=1 AND seqcache=1 AND NOT seqcycle AND seqmax=9223372036854775807) THEN RAISE EXCEPTION 'IMPORT_ALLOCATOR_UNSUPPORTED'; END IF; END $$",
  core.insert.length?"INSERT INTO ${S}.certificate(id,specimen_id) VALUES "+core.insert.map(r=>"("+r.ordinal+",'"+r.reading+"')").join(","):null,
  ...updates.map(r=>"UPDATE ${S}.specimen SET certificate_id="+r.ordinal+" WHERE id='"+r.reading+"' AND certificate_id IS NULL"),
  high>current?"ALTER SEQUENCE ${S}.certificate_id_seq RESTART WITH "+(high+1n).toString():null,
  "COMMIT",
 ].filter(Boolean).join(";")+";";
}
