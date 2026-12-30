// Sync the embedded schema from the single public declaration contract.
import { readFileSync, writeFileSync } from "node:fs";
const root=new URL("../",import.meta.url);
const schema=JSON.parse(readFileSync(new URL("spec/public-declarations.schema.json",root),"utf8"));
const known=new Set(["$schema","$id","$defs","$ref","title","description","type","required","properties","additionalProperties","minProperties","items","minItems","maxItems","uniqueItems","enum","const","pattern","minimum","maximum","not","anyOf","allOf","if","then","else"]);
function check(rule) {
  if (!rule || typeof rule!=="object" || Array.isArray(rule)) throw Error("Unsupported schema rule");
  for(const key of Object.keys(rule)) if(!known.has(key)) throw Error("Unsupported schema keyword: "+key);
  if(rule.$ref!==undefined&&(!/^#\/\$defs\/[A-Za-z0-9_]+$/.test(rule.$ref)||!Object.hasOwn(schema.$defs,rule.$ref.split("/").at(-1)))) throw Error("Unsupported schema reference");
  if(rule.uniqueItems===true&&rule.items?.type!=="string") throw Error("uniqueItems supported only for string arrays");
  for(const key of ["const","enum"]) if(Object.hasOwn(rule,key)){
    const values=key==="enum"?rule[key]:[rule[key]];
    if(!Array.isArray(values)||values.some(value=>typeof value!=="string")) throw Error("Only string constants/enums supported");
  }
  if(rule.type!==undefined){const types=Array.isArray(rule.type)?rule.type:[rule.type];if(types.some(t=>!["object","array","string","number","integer","boolean","null"].includes(t)))throw Error("Unsupported schema type");}
  for(const key of ["properties","$defs"]) if(rule[key]) for(const child of Object.values(rule[key]))check(child);
  for(const key of ["items","not","if","then","else"]) if(rule[key]!==undefined)check(rule[key]);
  for(const key of ["anyOf","allOf"]) if(rule[key])for(const child of rule[key])check(child);
  if(rule.additionalProperties&&typeof rule.additionalProperties==="object")check(rule.additionalProperties);
}
check(schema);
const compact=JSON.stringify(schema);
const targets=[
 ["product/sdk/transport/declarations.ts","//","const PUBLIC_DECLARATION_SCHEMA = "+compact+";"],
 ["product/python/aip_sdk/__init__.py","#","_PUBLIC_DECLARATION_SCHEMA = json.loads("+JSON.stringify(compact)+")"],
];
const flags=process.argv.slice(2);
if(flags.length>1||(flags.length===1&&flags[0]!=="--write"))throw Error("Usage: node tools/sync-public-declaration-schema.mjs [--write]");
for(const [path,prefix,body] of targets){
 const url=new URL(path,root),source=readFileSync(url,"utf8");
 const begin=prefix+" BEGIN GENERATED PUBLIC DECLARATION SCHEMA",end=prefix+" END GENERATED PUBLIC DECLARATION SCHEMA";
 const a=source.indexOf(begin),b=source.indexOf(end);
 if(a<0||b<a||source.indexOf(begin,a+begin.length)!==-1||source.indexOf(end,b+end.length)!==-1)throw Error("Invalid generation markers: "+path);
 const next=source.slice(0,a)+begin+"\n"+body+"\n"+end+source.slice(b+end.length);
 if(next!==source){if(flags[0]==="--write")writeFileSync(url,next);else throw Error("Schema drift: "+path+"; run with --write");}
}
console.log("Embedded public declaration schemas match spec.");
