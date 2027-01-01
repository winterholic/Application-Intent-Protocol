// Public draft trace generation only. No real app calls or benchmark acceptance.
import {readFileSync} from "node:fs";
import {run,MODES,require} from "./draft-core.mjs";
import {domain as s03} from "./s03/reference.mjs";
import {domain as s05} from "./s05/reference.mjs";
import {domain as s09} from "./s09/reference.mjs";
import {domain as s10} from "./s10/reference.mjs";

const domains={s03,s05,s09,s10};
export function options(args){
  const flags={};
  for(let i=0;i<args.length;i+=2){
    const key=args[i], value=args[i+1];
    require(["--domain","--input","--mode"].includes(key)&&typeof value==="string"&&value.length>0&&!value.startsWith("--")&&!Object.hasOwn(flags,key),"invalid or duplicate option");
    flags[key]=value;
  }
  require(Object.hasOwn(domains,flags["--domain"])&&Object.hasOwn(flags,"--input"),"domain and input required");
  const mode=flags["--mode"]??"both";
  require(["both",...MODES].includes(mode),"invalid mode");
  return {id:flags["--domain"],path:flags["--input"],modes:mode==="both"?MODES:[mode]};
}
export function execute(args,read=path=>readFileSync(path,"utf8")){
  const selected=options(args);
  return run(JSON.parse(read(selected.path)),domains[selected.id],selected.modes);
}
