import {createHash} from "node:crypto";

// Fixture-only reconciliation of calibration series and explicitly selected
// reference specimens. Independent source inventory, identity translation,
// physical current observations, and designation records have separate roles.
const reject=code=>{throw new Error(code)};
const exact=(v,keys)=>v&&typeof v==="object"&&!Array.isArray(v)&&Object.keys(v).length===keys.length&&keys.every(k=>Object.hasOwn(v,k));
const uuid=v=>typeof v==="string"&&/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/u.test(v);
const hash=v=>typeof v==="string"&&/^[0-9a-f]{64}$/u.test(v);
const max=9223372036854775807n;
const id=v=>{if(typeof v!=="string"||!(/^[1-9][0-9]*$/u.test(v))||BigInt(v)>max)reject("BAD_SOURCE_ID");return v};
const water=v=>{if(v==="0")return 0n;return BigInt(id(v))};
const canonical=v=>Array.isArray(v)?v.map(canonical):v&&typeof v==="object"?Object.fromEntries(Object.keys(v).sort().map(k=>[k,canonical(v[k])])):v;
const sorted=rows=>rows.map(canonical).sort((a,b)=>JSON.stringify(a)<JSON.stringify(b)?-1:JSON.stringify(a)>JSON.stringify(b)?1:0);
const map=(rows,key,check,code)=>{
 if(!Array.isArray(rows))reject("BAD_ROWS");
 const out=new Map();
 for(const row of rows){check(row);const k=row[key];if(out.has(k))reject(code);out.set(k,row)}
 return out;
};
const coverage=(a,b,code)=>{if(a.size!==b.size||[...a.keys()].some(k=>!b.has(k)))reject(code)};
const digest=v=>createHash("sha256").update(JSON.stringify(canonical(v))).digest("hex");
const requireShape=(row,keys)=>{if(!exact(row,keys))reject("BAD_SHAPE")};
const requireUuid=v=>{if(!uuid(v))reject("BAD_PHYSICAL_UUID")};
const sourceTag=v=>typeof v==="string"&&/^[a-z][a-z0-9-]{2,39}$/u.test(v);

export function planReferenceDesignations(source,identity,designations,current,target) {
 requireShape(source,["edition","sampleHighWater","census","series","samples"]);
 requireShape(identity,["edition","series","samples"]);
 requireShape(designations,["edition","references"]);
 requireShape(current,["series","samples","receipts","references","allocator"]);
 requireShape(target,["installation","database","schema","definition","structure"]);
 if(!sourceTag(source.edition)||source.edition!==identity.edition||source.edition!==designations.edition)reject("EDITION_MISMATCH");
 if(!sourceTag(target.installation)||typeof target.database!=="string"||!/^aip_test_[a-z0-9_]+$/u.test(target.database)||typeof target.schema!=="string"||!/^aip_sem_[0-9a-f]{24}$/u.test(target.schema)||!hash(target.definition)||!hash(target.structure))reject("BAD_INSTALLATION");
 requireShape(source.census,["series","specimens"]);
 if(!Number.isSafeInteger(source.census.series)||source.census.series<0||!Number.isSafeInteger(source.census.specimens)||source.census.specimens<0)reject("SOURCE_CENSUS_INVALID");
 const importedHigh=water(source.sampleHighWater);
 const sourceSeries=map(source.series,"number",r=>{requireShape(r,["number"]);id(r.number)},"DUPLICATE_SERIES");
 const sourceSamples=map(source.samples,"number",r=>{
  requireShape(r,["number","series","retained","calibrated"]);
  if(BigInt(id(r.number))>importedHigh||!sourceSeries.has(id(r.series))||(typeof r.retained!=="boolean"||typeof r.calibrated!=="boolean"))reject("SOURCE_MEMBERSHIP");
 },"DUPLICATE_SAMPLE");
 if(sourceSeries.size!==source.census.series||sourceSamples.size!==source.census.specimens)reject("SOURCE_CENSUS_MISMATCH");
 const seriesMap=map(identity.series,"number",r=>{requireShape(r,["number","entity"]);id(r.number);requireUuid(r.entity)},"DUPLICATE_SERIES_TRANSLATION");
 const sampleMap=map(identity.samples,"number",r=>{requireShape(r,["number","entity"]);id(r.number);requireUuid(r.entity)},"DUPLICATE_SAMPLE_TRANSLATION");
 coverage(sourceSeries,seriesMap,"INCOMPLETE_SERIES_TRANSLATION");coverage(sourceSamples,sampleMap,"INCOMPLETE_SAMPLE_TRANSLATION");
 const invert=(m,code)=>map([...m.values()],"entity",()=>{},code);
 const seriesIds=invert(seriesMap,"DUPLICATE_PHYSICAL_SERIES"),sampleIds=invert(sampleMap,"DUPLICATE_PHYSICAL_SAMPLE");
 const sourceReferences=map(designations.references,"series",r=>{requireShape(r,["series","specimen"]);id(r.series);id(r.specimen)},"DUPLICATE_DESIGNATION");
 coverage(sourceSeries,sourceReferences,"INCOMPLETE_DESIGNATION");
 const physicalSeries=map(current.series,"entity",r=>{requireShape(r,["entity"]);requireUuid(r.entity)},"DUPLICATE_PHYSICAL_SERIES");
 const physicalSamples=map(current.samples,"entity",r=>{requireShape(r,["entity","series","retained","calibrated"]);requireUuid(r.entity);requireUuid(r.series);if(typeof r.retained!=="boolean"||typeof r.calibrated!=="boolean"||!physicalSeries.has(r.series))reject("ORPHAN_SAMPLE")},"DUPLICATE_PHYSICAL_SAMPLE");
 const receipts=map(current.receipts,"entity",r=>{requireShape(r,["entity","sequence"]);requireUuid(r.entity);id(r.sequence);if(!physicalSamples.has(r.entity))reject("ORPHAN_RECEIPT")},"DUPLICATE_RECEIPT");
 map(current.receipts,"sequence",()=>{},"DUPLICATE_SEQUENCE");
 const currentReferences=map(current.references,"series",r=>{requireShape(r,["series","specimen"]);requireUuid(r.series);requireUuid(r.specimen);if(physicalSamples.get(r.specimen)?.series!==r.series)reject("REFERENCE_MEMBERSHIP")},"DUPLICATE_REFERENCE");
 requireShape(current.allocator,["last","consumed"]);
 const last=BigInt(id(current.allocator.last));
 if(typeof current.allocator.consumed!=="boolean")reject("ALLOCATOR_METADATA_INVALID");
 const next=last+(current.allocator.consumed?1n:0n);
 if(next>max)reject("ALLOCATOR_EXHAUSTED");
 if(next<=importedHigh||[...receipts.values()].some(r=>BigInt(r.sequence)>=next))reject("ALLOCATOR_NOT_AHEAD");
 for(const [entity,row] of seriesIds)if(!physicalSeries.has(entity))reject("MISSING_PHYSICAL_SERIES");
 for(const [entity,row] of sampleIds){
  const src=sourceSamples.get(row.number),expectedSeries=seriesMap.get(src.series).entity;
  if(physicalSamples.get(entity)?.series!==expectedSeries||physicalSamples.get(entity)?.retained!==src.retained||physicalSamples.get(entity)?.calibrated!==src.calibrated)reject("TRANSLATED_MEMBERSHIP");
  const observed=receipts.get(entity);
  if(observed&&observed.sequence!==src.number)reject("TRANSLATED_SEQUENCE");
 }
 for(const [entity,r] of physicalSamples){
  if(!sampleIds.has(entity)){
   const observed=receipts.get(entity);
   if(!observed||BigInt(observed.sequence)<=importedHigh)reject("NATIVE_ALLOCATION_PROOF_REQUIRED");
  }
 }
 for(const [entity,r] of physicalSeries){
  if(!seriesIds.has(entity)&&!currentReferences.has(entity))reject("NATIVE_REFERENCE_REQUIRED");
 }
 const missing=[];
 for(const [series,ref] of sourceReferences){
  const specimen=sourceSamples.get(ref.specimen);
  if(specimen?.series!==series)reject("SOURCE_DESIGNATION_MEMBERSHIP");
  const translated={series:seriesMap.get(series).entity,specimen:sampleMap.get(ref.specimen).entity};
  const observed=currentReferences.get(translated.series);
  if(observed&&observed.specimen!==translated.specimen)reject("DESIGNATION_CONFLICT");
  if(!observed)missing.push(translated);
 }
 const normalized={format:"calibration-reference-review/1",edition:source.edition,sampleHighWater:source.sampleHighWater,census:{...source.census},target:{...target},sourceSeries:sorted(source.series),sourceSamples:sorted(source.samples),translatedSeries:sorted(identity.series),translatedSamples:sorted(identity.samples),designations:sorted(designations.references),physicalSeries:sorted(current.series),physicalSamples:current.samples.map(canonical).sort((a,b)=>a.entity<b.entity?-1:a.entity>b.entity?1:0),receipts:sorted(current.receipts),physicalReferences:sorted(current.references),allocator:{last:current.allocator.last,consumed:current.allocator.consumed},allocatorNext:next.toString(),missing:sorted(missing),activationAuthorized:false,sourceProvenanceVerified:false};
 return {...normalized,digest:digest(normalized)};
}
export function approveReferenceDesignations(source,identity,designations,current,target,approved){
 const plan=planReferenceDesignations(source,identity,designations,current,target);
 if(!hash(approved)||approved!==plan.digest)reject("PLAN_CHANGED");
 return plan;
}

 // Only fixture-owned PostgreSQL relations. The reviewed designation installation
 // does not write samples, receipts, or the allocator.
export function designationFixtureSql(plan) {
 const {digest:approved,...reviewed}=plan;
 if(!hash(approved)||digest(reviewed)!==approved||!/^aip_sem_[0-9a-f]{24}$/u.test(plan.target.schema)||!/^aip_test_[a-z0-9_]+$/u.test(plan.target.database)||!hash(plan.target.definition)||!hash(plan.target.structure))reject("PLAN_CHANGED");
 const quote=x=>"'"+JSON.stringify(x).replaceAll("'","''")+"'::jsonb";
 const observations=[
  ["physicalSeries","SELECT COALESCE(jsonb_agg(jsonb_build_object('entity',id::text) ORDER BY id),'[]'::jsonb) FROM ${S}.calibration_series"],
  ["physicalSamples","SELECT COALESCE(jsonb_agg(jsonb_build_object('entity',id::text,'series',series_id::text,'retained',retained,'calibrated',calibrated) ORDER BY id),'[]'::jsonb) FROM ${S}.calibration_sample"],
  ["receipts","SELECT COALESCE(jsonb_agg(jsonb_build_object('entity',sample_id::text,'sequence',id::text) ORDER BY sample_id),'[]'::jsonb) FROM ${S}.measurement_receipt"],
  ["physicalReferences","SELECT COALESCE(jsonb_agg(jsonb_build_object('series',id::text,'specimen',reference_id::text) ORDER BY id),'[]'::jsonb) FROM ${S}.calibration_series WHERE reference_id IS NOT NULL"],
 ];
 const conditions=observations.map(([key,query])=>"("+query+") IS DISTINCT FROM "+quote(plan[key]));
 if(typeof plan.allocator.consumed!=="boolean")reject("PLAN_CHANGED");
 conditions.push("(SELECT last_value::text FROM ${S}.measurement_receipt_id_seq) <> '"+id(plan.allocator.last)+"' OR (SELECT is_called FROM ${S}.measurement_receipt_id_seq) IS DISTINCT FROM "+String(plan.allocator.consumed).toUpperCase());
 const updates=plan.missing.map(r=>{
  requireUuid(r.series);requireUuid(r.specimen);
  return "UPDATE ${S}.calibration_series SET reference_id = '"+r.specimen+"'::uuid WHERE id = '"+r.series+"'::uuid AND reference_id IS NULL";
 });
 return [
  "BEGIN",
  "SET LOCAL lock_timeout='150ms'",
  "SELECT pg_advisory_xact_lock(1095323725,hashtext('${S}'))",
  "LOCK TABLE ${S}.aip_migrate_meta, ${S}.calibration_series, ${S}.calibration_sample, ${S}.measurement_receipt IN ACCESS EXCLUSIVE MODE",
  "DO $$ BEGIN IF current_database() <> '"+plan.target.database+"' OR '${S}' <> '"+plan.target.schema+"' OR NOT EXISTS(SELECT 1 FROM ${S}.aip_migrate_meta WHERE singleton=true AND facts_digest='"+plan.target.definition+"' AND structure_digest='"+plan.target.structure+"') THEN RAISE EXCEPTION 'REFERENCE_TARGET_CHANGED'; END IF; IF "+conditions.join(" OR ")+" THEN RAISE EXCEPTION 'REFERENCE_SNAPSHOT_CHANGED'; END IF; END $$",
  ...updates,
  "COMMIT"
 ].join(";")+";";
}
