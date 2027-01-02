// Reviewed source-profile registry for the local formal build-source projection.
// An inventory hash authenticates the path partition, NOT source bytes. The
// original official SOURCE_SHA256SUMS still needs its own independent pin.
import {createHash} from "node:crypto";
import {lstatSync,readFileSync} from "node:fs";

const digest=bytes=>createHash("sha256").update(bytes).digest("hex");
const hex=/^[a-f0-9]{64}$/u;
const categories=["required","optionalAuthor","historical"];
const MAX_PROFILE_BYTES=256*1024,MAX_PATHS=10000;
export const LEGACY_PROFILE_ID="legacy-v1";
export const CURRENT_PROFILE_ID="formal-2027-01-02";
const registry=new Map([
 [LEGACY_PROFILE_ID,{file:new URL("./formal-source-profiles/legacy-v1.json",import.meta.url),sha256:"991dd7fc903eb678a3f7c852eba20fc5baa6ad9629fd8f7e3a8a6806e211606c"}],
 [CURRENT_PROFILE_ID,{file:new URL("./formal-source-profiles/formal-2027-01-02.json",import.meta.url),sha256:"b47491a9282832c0b4d4a995602890cb7460934f9b1e6838fa38c8c6c5b003ff"}],
]);

function known(id){
 const entry=registry.get(id);
 if(!entry)throw new Error("unknown formal source inventory profile: "+String(id));
 return entry;
}
function exactKeys(value,keys){
 return value!==null&&typeof value==="object"&&!Array.isArray(value)&&
  Object.keys(value).length===keys.length&&keys.every(key=>Object.hasOwn(value,key));
}
export function safeName(name){
 return typeof name==="string"&&name.length<=512&&/^[A-Za-z0-9._/-]+$/u.test(name)&&
  name.split("/").every(part=>part&&![".","..",".git","target","node_modules","__pycache__"].includes(part));
}
function admittedCategory(name,category){
 // Explicit registry paths remain the only allowlist; this is an additional
 // barrier against accidentally promoting a historical or private path.
 if(!safeName(name)||name.split("/").some(part=>part.startsWith(".")))return false;
 if(category==="historical")return /^spikes\/spike-v(?:1-fixture|2-read|3-write|4-worker|5-sdk|6-transport|11-dev-checks)\//u.test(name);
 if(category==="optionalAuthor")return name==="product/tools/author-kit.mjs"||
  name==="product/examples/calibration-authoring/app.aip"||name.startsWith("product/examples/author-kit/");
 return ["Cargo.toml","Cargo.lock","LICENSE","rust-toolchain.toml"].includes(name)||
  /^(?:crates|engine|product)\//u.test(name);
}
function validateLists(groups,sorted=false){
 if(!exactKeys(groups,categories))throw new Error("invalid source inventory categories");
 const seen=new Set();
 for(const kind of categories){
  const list=groups[kind];
  if(!Array.isArray(list))throw new Error("invalid source inventory category");
  let previous="";
  for(const name of list){
   if(!admittedCategory(name,kind)||seen.has(name)||(sorted&&name<=previous))throw new Error("unsafe, duplicate or unsorted source inventory path");
   seen.add(name);previous=name;
   if(seen.size>MAX_PATHS)throw new Error("source inventory profile exceeds bounded path count");
  }
 }
}
function categorySeal(paths){
 return {count:paths.length,sha256:digest([...paths].sort().join("\n")+"\n")};
}
function validateSeals(actual,expected){
 if(!exactKeys(expected,categories))throw new Error("invalid source inventory category seals");
 for(const kind of categories){
  const seal=expected[kind],got=categorySeal(actual[kind]);
  if(!exactKeys(seal,["count","sha256"])||!Number.isSafeInteger(seal.count)||!hex.test(seal.sha256)||
     seal.count!==got.count||seal.sha256!==got.sha256)throw new Error("source inventory category seal mismatch: "+kind);
 }
}
function applyDelta(base,document){
 validateSeals(base.categories,document.baseSeals);
 validateLists(document.add,true);validateLists(document.remove,true);
 const original=new Map(categories.flatMap(kind=>base.categories[kind].map(name=>[name,kind])));
 const removed=new Set(Object.values(document.remove).flat());
 const out={};
 for(const kind of categories){
  for(const path of document.remove[kind])if(original.get(path)!==kind)throw new Error("unknown source inventory removal");
  for(const path of document.add[kind])if(original.has(path)||removed.has(path))throw new Error("source inventory delta overlaps base");
  const drop=new Set(document.remove[kind]);
  out[kind]=[...base.categories[kind].filter(path=>!drop.has(path)),...document.add[kind]].sort();
 }
 validateLists(out);
 return out;
}
function frozenProfile(id,sha256,groups,seals,base){
 const lists=Object.fromEntries(categories.map(kind=>[kind,Object.freeze([...groups[kind]])]));
 const pins=Object.fromEntries(categories.map(kind=>[kind,Object.freeze({...seals[kind]})]));
 return Object.freeze({id,sha256,categories:Object.freeze(lists),seals:Object.freeze(pins),...(base?{base}:{} )});
}

// This exported verifier can check a supplied byte sequence, but never
// changes the trusted registry, expected digest, or staging path policy.
export function verifyRegisteredProfileBytes(id,bytes){
 const entry=known(id);
 if(bytes.byteLength>MAX_PROFILE_BYTES||digest(bytes)!==entry.sha256)throw new Error("source inventory profile digest mismatch: "+id);
 const text=new TextDecoder("utf-8",{fatal:true,ignoreBOM:true}).decode(bytes);
 const doc=JSON.parse(text);
 if(doc?.id!==id)throw new Error("source inventory profile identity mismatch");
 let groups,base;
 if(doc.format==="aip-build-source-profile/1"){
  if(id!==LEGACY_PROFILE_ID||!exactKeys(doc,["format","id","categories","seals"]))throw new Error("invalid base source inventory profile");
  groups=doc.categories;
  validateLists(groups);
 }else if(doc.format==="aip-build-source-profile-delta/1"){
  if(id===LEGACY_PROFILE_ID||doc.base!==LEGACY_PROFILE_ID||!exactKeys(doc,["format","id","base","baseSeals","add","remove","seals","verifiedExample"]))
   throw new Error("invalid delta source inventory profile");
  const example=doc.verifiedExample;
  if(!exactKeys(example,["sourceCommit","sourceTree","manifestSha256","fullRows"])||
   !/^[a-f0-9]{40}$/u.test(example.sourceCommit)||!/^[a-f0-9]{40}$/u.test(example.sourceTree)||
   !hex.test(example.manifestSha256)||!Number.isSafeInteger(example.fullRows))throw new Error("invalid source inventory example pin");
  const previous=loadSourceProfile(doc.base);
  base=Object.freeze({id:previous.id,sha256:previous.sha256});
  groups=applyDelta(previous,doc);
  if(example.fullRows!==Object.values(groups).flat().length)throw new Error("source inventory example count mismatch");
 }else throw new Error("unknown source inventory profile format");
 validateSeals(groups,doc.seals);
 return frozenProfile(id,entry.sha256,groups,doc.seals,base);
}
export function loadSourceProfile(id=LEGACY_PROFILE_ID){
 const entry=known(id),stat=lstatSync(entry.file);
 if(!stat.isFile()||stat.isSymbolicLink()||stat.size>MAX_PROFILE_BYTES)throw new Error("source inventory profile must be a bounded normal file");
 return verifyRegisteredProfileBytes(id,readFileSync(entry.file));
}
