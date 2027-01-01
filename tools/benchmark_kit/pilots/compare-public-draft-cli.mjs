import {readFileSync} from "node:fs";
import {createHash} from "node:crypto";
import {comparePinned} from "./compare-public-draft.mjs";
import {domain as s03} from "./s03/reference.mjs";
import {domain as s05} from "./s05/reference.mjs";
import {domain as s09} from "./s09/reference.mjs";
import {domain as s10} from "./s10/reference.mjs";
const domains={s03,s05,s09,s10};
try {
 const args=process.argv.slice(2), flags={};
 const names=["--domain","--phase","--mode","--expected","--expected-sha256","--actual"];
 if(args.length!==names.length*2)throw Error("invalid options");
 for(let i=0;i<args.length;i+=2){const [k,v]=args.slice(i,i+2);if(!names.includes(k)||Object.hasOwn(flags,k)||!v||v.startsWith("--"))throw Error("invalid options");flags[k]=v;}
 if(!Object.hasOwn(domains,flags["--domain"]))throw Error("invalid domain");
 const bytes=readFileSync(flags["--expected"]), pin=flags["--expected-sha256"];
 if(!/^[a-f0-9]{64}$/.test(pin)||createHash("sha256").update(bytes).digest("hex")!==pin)throw Error("expected pin mismatch");
 const expected=new TextDecoder("utf-8",{fatal:true,ignoreBOM:true}).decode(bytes);
 let actual="";try{actual=new TextDecoder("utf-8",{fatal:true,ignoreBOM:true}).decode(readFileSync(flags["--actual"]));}catch{}
 const result=comparePinned(expected,actual,{phase:flags["--phase"],mode:flags["--mode"],status:domains[flags["--domain"]].status,pin,digest:text=>createHash("sha256").update(text,"utf8").digest("hex")});
 console.log(JSON.stringify(result,null,2));process.exitCode=result.passed?0:1;
}catch{console.log(JSON.stringify({passed:false,kind:"invalid_expected_or_options"}));process.exitCode=1;}
