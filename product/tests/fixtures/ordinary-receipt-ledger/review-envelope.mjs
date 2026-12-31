import {createHash} from "node:crypto";
import {planReceiptImport} from "./manifest.mjs";

// Fixture envelope around the independently implemented receipt planner.
// Source declaration, eligibility inventory, reverse links and observed
// generator state are separately reviewed rather than inferred from UUID order.
const refuse=code=>{throw new Error(code)};
const shape=(v,keys)=>{if(!v||typeof v!=="object"||Array.isArray(v)||Object.keys(v).length!==keys.length||!keys.every(k=>Object.hasOwn(v,k)))refuse("BAD_REVIEW_SHAPE")};
const uuid=v=>typeof v==="string"&&/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/u.test(v);
const max=9223372036854775807n;
function ordinal(value,allowZero=false){
 if(typeof value!=="string"||!(/^(0|[1-9][0-9]*)$/u.test(value)))refuse("BAD_REVIEW_ORDINAL");
 const n=BigInt(value);if(n<(allowZero?0n:1n)||n>=max)refuse("BAD_REVIEW_ORDINAL");return n;
}
function declaration(v){
 shape(v,["collection","edition","highWater"]);
 if(typeof v.collection!=="string"||!(/^[a-z][a-z0-9-]{2,39}$/u.test(v.collection))||typeof v.edition!=="string"||!(/^[a-z][a-z0-9-]{2,39}$/u.test(v.edition)))refuse("SOURCE_DECLARATION_INVALID");
 ordinal(v.highWater,true);
 return {collection:v.collection,edition:v.edition,highWater:v.highWater};
}
const order=(a,b)=>a.reading<b.reading?-1:a.reading>b.reading?1:0;
export function reviewSourceReceipts(source,observed){
 shape(source,["declaration","receipts"]);shape(observed,["declaration","inventory","existingReceipts","generator"]);
 const origin=declaration(source.declaration),inventoryOrigin=declaration(observed.declaration);
 if(JSON.stringify(origin)!==JSON.stringify(inventoryOrigin))refuse("SOURCE_DECLARATION_CHANGED");
 shape(observed.generator,["last","consumed"]);
 const observedLast=ordinal(observed.generator.last);
 if(typeof observed.generator.consumed!=="boolean")refuse("GENERATOR_METADATA_INVALID");
 if(!Array.isArray(observed.inventory)||!Array.isArray(observed.existingReceipts)||!Array.isArray(source.receipts))refuse("BAD_REVIEW_ROWS");
 const inventory=new Map();
 for(const row of observed.inventory){
  shape(row,["reading","eligible","linked"]);
  if(!uuid(row.reading)||typeof row.eligible!=="boolean")refuse("INVENTORY_METADATA_INVALID");
  if(row.linked!==null)ordinal(row.linked);
  if(inventory.has(row.reading))refuse("DUPLICATE_INVENTORY");
  inventory.set(row.reading,{reading:row.reading,eligible:row.eligible,linked:row.linked});
 }
 const receiptByReading=new Map(),receiptByOrdinal=new Map();
 for(const row of observed.existingReceipts){
  shape(row,["reading","ordinal"]);if(!uuid(row.reading))refuse("BAD_READING");ordinal(row.ordinal);
  if(receiptByReading.has(row.reading)||receiptByOrdinal.has(row.ordinal))refuse("DUPLICATE_EXISTING_MAPPING");
  if(inventory.get(row.reading)?.eligible!==true)refuse("UNCLAIMED_MAPPING");
  receiptByReading.set(row.reading,row.ordinal);receiptByOrdinal.set(row.ordinal,row.reading);
 }
 for(const row of inventory.values()){
  if(row.linked!==null&&(!row.eligible||receiptByReading.get(row.reading)!==row.linked))refuse("REVERSE_LINK_MISMATCH");
 }
 const eligible=[...inventory.values()].filter(r=>r.eligible).map(r=>r.reading).sort();
 const core=eligible.length?planReceiptImport({revision:origin.edition,sourceHighWater:origin.highWater,receipts:source.receipts},{revision:origin.edition,expectedReadings:eligible,existingReceipts:observed.existingReceipts,allocatedHighWater:observed.generator.last}):null;
 if(!core&&(source.receipts.length||observed.existingReceipts.length))refuse("INCOMPLETE_SOURCE_INVENTORY");
 const high=core?BigInt(core.highWater):[observedLast,BigInt(origin.highWater)].reduce((a,b)=>a>b?a:b);
 const reverseLinks=(core?.imported??[]).filter(r=>inventory.get(r.reading).linked===null);
 for(const row of core?.imported??[]){const link=inventory.get(row.reading).linked;if(link!==null&&link!==row.ordinal)refuse("REVERSE_LINK_MISMATCH")}
 const report={format:"calibration-receipt-source-review/1",declaration:origin,inventory:[...inventory.values()].sort(order),generator:{last:observed.generator.last,consumed:observed.generator.consumed},core,reverseLinks,conservativeFloor:high.toString(),nextMinimum:(high+1n).toString(),activationAuthorized:false,allocationAuthorized:false};
 return {...report,digest:createHash("sha256").update(JSON.stringify(report)).digest("hex")};
}
