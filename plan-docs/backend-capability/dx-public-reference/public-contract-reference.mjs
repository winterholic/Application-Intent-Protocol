// Deliberately offline, opt-in internal author reference. No entrypoint, route, default
// flag, or runtime discovery wiring. Input MUST be trusted service catalog JSON (v1).
// Never accept a client supplied catalog as authorization or as a source of secrets.
import {createHash} from "node:crypto";
const VERSION="aip-offline-public-direct-reference/1";
const fail=()=>{throw new TypeError("Invalid or unsupported local definition catalog for direct reference");};
const own=(o,k)=>Object.hasOwn(o,k);
const obj=x=>x!==null&&typeof x==="object"&&!Array.isArray(x)&&[Object.prototype,null].includes(Object.getPrototypeOf(x));
const name=x=>typeof x==="string"&&/^[A-Za-z_][A-Za-z0-9_]{0,127}$/.test(x)&&!["__proto__","constructor","prototype"].includes(x);
const qualified=x=>typeof x==="string"&&x.split(".").length===2&&x.split(".").every(name);
const n=x=>Number.isSafeInteger(x)&&x>=0;
function requireIt(ok){if(!ok)fail();}
function dataOnly(root){
 let nodes=0;const stack=new Set();
 function walk(x,depth){
  if(++nodes>100000||depth>32)fail();
  if(x===null||typeof x==="boolean"||typeof x==="string"){if(typeof x==="string"&&x.length>65536)fail();return;}
  if(typeof x==="number"){requireIt(Number.isFinite(x)&&(!Number.isInteger(x)||Number.isSafeInteger(x)));return;}
  requireIt(obj(x)||Array.isArray(x));requireIt(!stack.has(x));stack.add(x);
  const desc=Object.getOwnPropertyDescriptors(x);
  for(const k of Reflect.ownKeys(desc)){
   if(Array.isArray(x)&&k==="length")continue;
   requireIt(typeof k==="string"&&desc[k].enumerable&&own(desc[k],"value"));
   walk(desc[k].value,depth+1);
  }
  if(Array.isArray(x))requireIt(Object.keys(desc).length===x.length+1&&Object.keys(x).every((k,i)=>k===String(i)));
  stack.delete(x);
 }
 walk(root,0);
}
const keys=o=>{requireIt(obj(o));return Object.keys(o).sort();};
const map=(o,project,validate=name)=>Object.fromEntries(keys(o).map(k=>{requireIt(validate(k));return [k,project(o[k],k)];}));
function names(list,validate=name){requireIt(Array.isArray(list)&&list.every(validate)&&new Set(list).size===list.length);return [...list].sort();}
function same(a,b){return a.length===b.length&&a.every((x,i)=>x===b[i]);}
function hasExactNames(list,o,validate=name){const a=names(list,validate),b=keys(o);requireIt(b.every(validate)&&same(a,b));return a;}
const scalars=new Set(["Bool","Text","Email","Url","Time","Date","Int","Int64","Float","Uuid","Id","Ref","Enum"]);
function shapeType(raw,nullable){
 requireIt(typeof raw==="string"&&typeof nullable==="boolean");
 if(scalars.has(raw))return {type:raw,nullable};
 const dec=/^Decimal<([1-9][0-9]?),([0-9]{1,2})>$/.exec(raw);
 if(dec){const precision=Number(dec[1]),scale=Number(dec[2]);requireIt(scale<=precision);return {type:"Decimal",nullable,precision,scale};}
 const nominal=/^(Id|Ref|Enum)<([A-Za-z_][A-Za-z0-9_]{0,127})>$/.exec(raw);
 if(nominal){requireIt(name(nominal[2]));return {type:nominal[1],nullable};} // no nominal target/alias
 fail(); // no raw unknown type strings, paths or freeform type expressions
}
function range(raw){if(raw===null||raw===undefined)return undefined;requireIt(Array.isArray(raw)&&raw.length===2&&raw.every(Number.isSafeInteger)&&raw[0]<=raw[1]);return [raw[0],raw[1]];}
function scalar(d){
 requireIt(obj(d)&&typeof d.nullable==="boolean");
 let out;
 if(d.type==="Record"){out={type:"Record",nullable:d.nullable,fields:map(d.fields,scalar)};}
 else {
  out=shapeType(d.type,d.nullable);
  if(d.type==="Enum"){out.values=names(d.values);}
 }
 if(own(d,"optional")){requireIt(d.optional===true);out.optional=true;}
 return out; // canonical read/aggregate scalar descriptors do not carry apply input ranges
}
function typed(d,includeRange=false){
 requireIt(obj(d)&&typeof d.ty==="string");let t=d.ty,nullable=t.endsWith("?");if(nullable)t=t.slice(0,-1);
 const out=shapeType(t,nullable);if(includeRange){requireIt(own(d,"range"));const r=range(d.range);if(r)out.range=r;}return out;
}
function idOutput(raw,resource){requireIt(raw==="null"||raw===`Id<"${resource}">`);return raw==="null"?"none":"id";}
function createDescriptor(d,resource){requireIt(obj(d));const fields=map(d.fields,x=>typed(x)),optional=names(d.optional);requireIt(optional.every(k=>own(fields,k)&&fields[k].nullable));return {idOutput:idOutput(d.idOutput,resource),fields,optional};}
function canonical(x){if(Array.isArray(x))return x.map(canonical);if(obj(x))return Object.fromEntries(keys(x).map(k=>[k,canonical(x[k])]));return x;}
const FILTER_OPS=new Set(["eq","neq","lt","lte","gt","gte","prefix","in","isNull","contains"]);
/**
 * Bounded partial projection of the five direct declared families. Never include
 * execution/contract digests, raw predicates, report definition, compose source
 * paths, constant/default values, dependency/access/availability or implementation
 * metadata. Does not deliberately expose any live catalog or author private aliases.
 * Unknown descriptor types or malformed expected shape fail closed with fixed error.
 * Public read fields themselves are author-declared; input authenticity is a caller
 * obligation, not a new authorization mechanism.
 */
function project(catalog){
 dataOnly(catalog);
 requireIt(obj(catalog)&&catalog.ok===true&&catalog.catalogVersion==="aip-definition-catalog/1"&&catalog.scope==="local-definition"&&catalog.availabilityScope==="declared-only"&&catalog.authorization==="checked-at-runtime"&&catalog.deploymentChecked===false&&catalog.adapterChecked===false&&catalog.dependenciesChecked===false);
 requireIt(["decimal-string-v13","safe-number-v13"].includes(catalog.idWire));
 const readNames=hasExactNames(keys(catalog.read),catalog.readDescriptors);
 const applyNames=names(catalog.apply,qualified);
 requireIt(keys(catalog.applyInputDescriptors).every(k=>qualified(k)&&applyNames.includes(k)));
 const createNames=hasExactNames(catalog.create,catalog.createContractDescriptors);
 const aggregateNames=hasExactNames(catalog.aggregate,catalog.aggregateContractDescriptors,qualified);
 const composeNames=hasExactNames(catalog.compose,catalog.composeContractDescriptors);
 const readFields=Object.fromEntries(readNames.map(k=>{requireIt(obj(catalog.readDescriptors[k]));return [k,map(catalog.readDescriptors[k].fields,scalar)];}));
 const read=Object.fromEntries(readNames.map(k=>{
  const a=catalog.read[k],d=catalog.readDescriptors[k];requireIt(obj(a)&&obj(d)&&typeof a.root==="boolean"&&d.root===a.root&&obj(a.budget));
  const fields=readFields[k],visible=keys(fields);
  requireIt(same(names(a.select),visible)&&n(d.maxRows)&&d.maxRows===a.budget.rows);
  const budget={};for(const key of ["rows","depth","deadlineMs","cost"]){requireIt(n(a.budget[key]));budget[key]=a.budget[key];}
  // Only simple selected-field filter/sort forms. Nested/private selector paths and
  // report definitions are intentionally omitted, even if in the author catalog.
  const filter=names(a.filter,x=>typeof x==="string"&&x.length<=256).filter(x=>{const p=x.split(".");return p.length===2&&visible.includes(p[0])&&FILTER_OPS.has(p[1]);});
  const sort=names(a.sort,x=>typeof x==="string"&&x.length<=256).filter(x=>visible.includes(x));
  function relations(entries,declared,many){
   const list=names(declared),desc=keys(entries);
   requireIt(same(list,desc));
   const rows={};
   for(const rel of list){
    const x=entries[rel];requireIt(obj(x)&&name(x.target));
    if(!readNames.includes(x.target)||!visible.includes(rel))continue;
    const selected=names(x.select);if(!selected.every(f=>own(readFields[x.target],f)))continue;
    if(many)requireIt(n(x.maxLimit));
    rows[rel]={target:x.target,select:selected,...(many?{maxLimit:x.maxLimit}:{})};
   }
   return rows;
  }
  const traverse=relations(d.traverse,a.traverse,false);
  const traverseMany=relations(d.traverseMany??{},a.traverseMany,true);
  return [k,{root:a.root,fields,filter,sort,budget,traverse,traverseMany}];
 }));
 const apply=Object.fromEntries(applyNames.map(k=>{
  const d=own(catalog.applyInputDescriptors,k)?catalog.applyInputDescriptors[k]:{};requireIt(obj(d));const out={};
  for(const field of ["input","patch","expect"])if(own(d,field))out[field]=map(d[field],x=>typed(x,true));
  return [k,out];
 }));
 const create=Object.fromEntries(createNames.map(k=>[k,createDescriptor(catalog.createContractDescriptors[k],k)]));
 const aggregate=Object.fromEntries(aggregateNames.map(k=>{
  const d=catalog.aggregateContractDescriptors[k];requireIt(obj(d));return [k,{output:scalar(d.output)}];
 }));
 const compose=Object.fromEntries(composeNames.map(k=>{
  const d=catalog.composeContractDescriptors[k];requireIt(obj(d)&&n(d.maxRows)&&typeof d.self==="boolean");
  requireIt(d.idInput===`Id<"${k}">`&&idOutput(d.idOutput,k)==="id");
  const transitions=names(d.transitions).filter(x=>applyNames.includes(k+"."+x));
  const creates={};
  for(const target of keys(d.creates)){
   requireIt(name(target));if(!createNames.includes(target))continue;
   const c=createDescriptor(d.creates[target],target);requireIt(JSON.stringify(canonical(c))===JSON.stringify(canonical(create[target])));
   creates[target]=c; // no sources/constants/implementation paths copied
  }
  return [k,{idInput:"id",idOutput:"id",maxRows:d.maxRows,transitions,self:d.self,creates}];
 }));
 const reference=canonical({referenceVersion:VERSION,scope:"offline-declared-direct-subset",idWire:catalog.idWire,
  authorization:"not-evaluated",availability:"not-evaluated",families:{read,apply,create,aggregate,compose}});
 const semanticDigest=createHash("sha256").update(JSON.stringify(reference)).digest("hex");
 return {...reference,semanticDigest}; // explicitly NOT AIP contractFingerprint or executionDigest
}

/** Only invoke on trusted parsed JSON from the local author catalog. */
export function projectPublicDirectReference(catalog){try{return project(catalog);}catch{fail();}}
