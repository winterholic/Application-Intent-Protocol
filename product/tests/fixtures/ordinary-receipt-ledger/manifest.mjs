import {createHash} from "node:crypto";

// Independent test-fixture planner. This is not an AIP product import API.
const object=(v,keys)=>v!==null&&typeof v==="object"&&!Array.isArray(v)&&
  Object.keys(v).length===keys.length&&keys.every(k=>Object.hasOwn(v,k));
const fail=(code)=>{throw new Error(code);};
const uuid=v=>typeof v==="string"&&/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/u.test(v);
const ordinal=(v,allowZero=false)=>{
  if(typeof v!=="string"||!(/^(0|[1-9][0-9]*)$/u.test(v)))fail("BAD_ORDINAL");
  const n=BigInt(v);
  if(n<(allowZero?0n:1n)||n>=9223372036854775807n)fail("BAD_ORDINAL");
  return n;
};
const max=(a,b)=>a>b?a:b;
const normalizeRows=(records)=>{
  if(!Array.isArray(records))fail("BAD_ROWS");
  const reading=new Set(),order=new Set();
  const rows=records.map(r=>{
    if(!object(r,["reading","ordinal"])||!uuid(r.reading))fail("BAD_READING");
    ordinal(r.ordinal);
    if(reading.has(r.reading))fail("DUPLICATE_READING");
    if(order.has(r.ordinal))fail("DUPLICATE_ORDINAL");
    reading.add(r.reading);order.add(r.ordinal);
    return {reading:r.reading,ordinal:r.ordinal};
  });
  return rows.sort((a,b)=>ordinal(a.ordinal)<ordinal(b.ordinal)?-1:1);
};
const canonicalInventory=(values)=>{
  if(!Array.isArray(values)||!values.length||values.some(v=>!uuid(v)))fail("BAD_SOURCE_INVENTORY");
  if(new Set(values).size!==values.length)fail("DUPLICATE_INVENTORY");
  return [...values].sort();
};
const revision=v=>typeof v==="string"&&/^[a-z][a-z0-9-]{2,39}$/u.test(v);
const digest=v=>createHash("sha256").update(JSON.stringify(v)).digest("hex");

export function planReceiptImport(manifest,snapshot) {
  if(!object(manifest,["revision","sourceHighWater","receipts"])||
     !object(snapshot,["revision","expectedReadings","existingReceipts","allocatedHighWater"]))fail("BAD_SHAPE");
  if(!revision(manifest.revision)||!revision(snapshot.revision)||manifest.revision!==snapshot.revision)fail("SOURCE_REVISION_MISMATCH");
  const expected=canonicalInventory(snapshot.expectedReadings);
  const imported=normalizeRows(manifest.receipts);
  if(imported.length!==expected.length||imported.map(r=>r.reading).sort().some((r,i)=>r!==expected[i]))fail("INCOMPLETE_SOURCE_INVENTORY");
  const sourceHighWater=ordinal(manifest.sourceHighWater,true);
  if(imported.some(r=>ordinal(r.ordinal)>sourceHighWater))fail("SOURCE_HIGH_WATER_TOO_LOW");
  const existing=normalizeRows(snapshot.existingReceipts);
  const byReading=new Map(existing.map(r=>[r.reading,r.ordinal]));
  const byOrdinal=new Map(existing.map(r=>[r.ordinal,r.reading]));
  const insert=[];
  for(const r of imported){
    if(byReading.has(r.reading)&&byReading.get(r.reading)!==r.ordinal)fail("CONFLICTING_READING");
    if(byOrdinal.has(r.ordinal)&&byOrdinal.get(r.ordinal)!==r.reading)fail("CONFLICTING_ORDINAL");
    if(!byReading.has(r.reading))insert.push(r);
  }
  const allocated=ordinal(snapshot.allocatedHighWater,true);
  const highWater=existing.reduce((n,r)=>max(n,ordinal(r.ordinal)),max(sourceHighWater,allocated));
  const normalized={format:"field-laboratory-receipt-import/1",revision:manifest.revision,expected,sourceHighWater:sourceHighWater.toString(),imported,existing,allocatedHighWater:allocated.toString(),insert,highWater:highWater.toString()};
  return {...normalized,digest:digest(normalized)};
}

export function approveReceiptImport(manifest,snapshot,approvedDigest) {
  const plan=planReceiptImport(manifest,snapshot);
  if(typeof approvedDigest!=="string"||approvedDigest!==plan.digest)fail("PLAN_CHANGED");
  return plan;
}

// Test-owned schema only. Compare the observed ledger and sequence again while
// holding a lock that excludes normal inserts. ALTER SEQUENCE RESTART (rather
// than setval) is transactional; if no advance is needed, leave it untouched.
export function fixtureImportSql(plan) {
  const {digest:approved,...payload}=plan;
  if(typeof approved!=="string"||digest(payload)!==approved)fail("PLAN_CHANGED");
  const expected=JSON.stringify(normalizeRows(plan.existing).map(r=>[r.ordinal,r.reading]));
  const expectedWater=ordinal(plan.allocatedHighWater,true).toString();
  const insert=normalizeRows(plan.insert);
  const high=ordinal(plan.highWater,true);
  if(high<BigInt(expectedWater))fail("BAD_PLAN_WATER");
  const values=insert.map(r=>"("+r.ordinal+",'"+r.reading+"','2026-06-01T00:00:00Z')").join(",");
  return [
    "BEGIN",
    "LOCK TABLE ${S}.receipt IN SHARE ROW EXCLUSIVE MODE",
    "DO $$ BEGIN IF (SELECT COALESCE(jsonb_agg(jsonb_build_array(id::text,reading_id::text) ORDER BY id),'[]'::jsonb) FROM ${S}.receipt) IS DISTINCT FROM '"+expected+"'::jsonb OR (SELECT CASE WHEN is_called THEN last_value ELSE last_value-1 END FROM ${S}.receipt_id_seq)<>"+expectedWater+" THEN RAISE EXCEPTION 'IMPORT_SNAPSHOT_CHANGED'; END IF; END $$",
    values?"INSERT INTO ${S}.receipt(id,reading_id,registered_at) VALUES "+values:null,
    high>BigInt(expectedWater)?"ALTER SEQUENCE ${S}.receipt_id_seq RESTART WITH "+(high+1n).toString():null,
    "COMMIT",
  ].filter(Boolean).join(";")+";";
}
