// S08 reviewer-only trace comparator. Never executes an application.
import { readFileSync } from 'node:fs';
import { createHash } from 'node:crypto';
import { TextDecoder } from 'node:util';
function strictParse(source){
  let i=0;const ws=()=>{while(i<source.length&&/[ \t\r\n]/.test(source[i]))i++;};const bad=()=>{throw Error("invalid or duplicate-key JSON");};
  function value(depth){if(depth>128)bad();ws();const ch=source[i];if(ch==="{"){i++;const obj=Object.create(null);ws();if(source[i]==="}"){i++;return obj;}for(;;){ws();if(source[i]!=='"')bad();const k=string();if(Object.prototype.hasOwnProperty.call(obj,k))bad();ws();if(source[i++]!==":")bad();obj[k]=value(depth+1);ws();const x=source[i++];if(x==="}")return obj;if(x!==",")bad();}}if(ch==="["){i++;const arr=[];ws();if(source[i]==="]"){i++;return arr;}for(;;){arr.push(value(depth+1));ws();const x=source[i++];if(x==="]")return arr;if(x!==",")bad();}}if(ch==='"')return string();const m=source.slice(i).match(/^(?:true|false|null|-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?)/);if(!m)bad();i+=m[0].length;const v=JSON.parse(m[0]);if(typeof v==="number"&&!Number.isFinite(v))bad();return v;}
  function string(){const start=i++;while(i<source.length){const c=source[i++];if(c==="\\"){if(i>=source.length)bad();i++;}else if(c==='"')return JSON.parse(source.slice(start,i));}bad();}
  const result=value(0);ws();if(i!==source.length)bad();return result;
}
function compare(expected,actual,phase,mode,req){
  const assert=(cond,msg)=>{if(!cond)throw Error(msg);};
  const keys=(x,w)=>x&&typeof x==="object"&&!Array.isArray(x)&&Object.keys(x).sort().join("\0")===w.slice().sort().join("\0");
  const id=x=>typeof x==="string"&&/^[A-Za-z0-9_-]+$/.test(x);
  const number=(x,min,max)=>Number.isSafeInteger(x)&&x>=min&&x<=max;
  assert(Object.hasOwn(req.phases,phase)&&Object.hasOwn(req.modes,mode),"unknown phase/mode");
  function validate(pack,isExpected){
    assert(keys(pack,["schema_version","cases"])&&pack.schema_version===1&&Array.isArray(pack.cases)&&pack.cases.length>0,"invalid or empty pack");
    const found=new Map();
    for(const c of pack.cases){
      assert(keys(c,["case_id","phase","mode","observations"])&&id(c.case_id)&&Object.hasOwn(req.phases,c.phase)&&Object.hasOwn(req.modes,c.mode),"case identity");
      const k=c.phase+"/"+c.mode+"/"+c.case_id;
      assert(!found.has(k)&&Array.isArray(c.observations)&&c.observations.length>0,"duplicate case or empty trace");
      const seen=new Set();
      for(const o of c.observations){
        assert(keys(o,req.observation.fields)&&id(o.request_id)&&!seen.has(o.request_id)&&typeof o.code==="string"&&Object.hasOwn(req.codes,o.code),"observation identity");
        seen.add(o.request_id);
        if(c.mode==="native"||o.code==="CLOCK_ADVANCED")assert(o.http_status===null,"unexpected HTTP status");else{assert(number(o.http_status,100,599),"missing HTTP status");if(isExpected)assert(o.http_status===req.codes[o.code],"invalid expected HTTP status");}
        if(o.code==="READ"){
          assert(Array.isArray(o.groups),"missing groups");let prev="";
          for(const group of o.groups){assert(keys(group,req.observation.group_fields)&&id(group.station)&&group.station>prev&&number(group.count,1,1000000000)&&number(group.weight_grams,0,1000000000),"invalid or unsorted group");prev=group.station;}
        }else assert(o.groups===null,"nonread groups");
      }
      found.set(k,c.observations);
    }
    return found;
  }
  const selected=new Map([...validate(expected,true)].filter(([k])=>k.startsWith(phase+"/"+mode+"/")));
  assert(selected.size>0,"no expected selected cases");
  const result={phase,mode,expected_cases:selected.size,expected_observations:[...selected.values()].reduce((s,x)=>s+x.length,0),actual_cases:0,matched_cases:0,matched_observations:0,passed:false,mismatches:[]};
  let got;try{got=validate(actual,false);}catch{result.mismatches.push({kind:"malformed_actual_pack"});return result;}
  result.actual_cases=got.size;
  const equal=(x,y)=>{if(x===y)return true;if(x===null||y===null||typeof x!=="object"||typeof y!=="object"||Array.isArray(x)!==Array.isArray(y))return false;const a=Object.keys(x).sort(),b=Object.keys(y).sort();return a.length===b.length&&a.every((k,i)=>k===b[i]&&equal(x[k],y[k]));};
  for(const [k,want] of selected){
    if(!got.has(k)){result.mismatches.push({kind:"missing_case",case_id:k.split("/")[2]});continue;}
    const have=got.get(k);let matched=0;if(want.length!==have.length)result.mismatches.push({kind:"observation_count",case_id:k.split("/")[2]});
    for(let i=0;i<Math.min(want.length,have.length);i++){if(equal(want[i],have[i]))matched++;else result.mismatches.push({kind:"observation_mismatch",case_id:k.split("/")[2],index:i,fields:req.observation.fields.filter(f=>!equal(want[i][f],have[i][f]))});}
    result.matched_observations+=matched;if(matched===want.length&&matched===have.length)result.matched_cases++;
  }
  for(const k of got.keys())if(!selected.has(k))result.mismatches.push({kind:"unexpected_case",case_id:k.split("/")[2]});
  result.passed=!result.mismatches.length&&result.matched_cases===result.expected_cases&&result.matched_observations===result.expected_observations;return result;
}
function controls(req,out){
  const clone=x=>JSON.parse(JSON.stringify(x));let passed=0;const test=(x,m)=>{if(!x)throw Error("control failed: "+m);passed++;};
  const get=(phase,mode)=>({schema_version:1,cases:clone(out.cases.filter(c=>c.phase===phase&&c.mode===mode))});
  for(const phase of Object.keys(req.phases))for(const mode of Object.keys(req.modes))test(compare(out,get(phase,mode),phase,mode,req).passed,"exact "+phase+"/"+mode);
  const reject=(name,mutate)=>{const x=get("change2","integration");mutate(x);const result=compare(out,x,"change2","integration",req);test(!result.passed&&result.expected_observations===14,name);};
  reject("wrong total",x=>x.cases[0].observations[8].groups[0].weight_grams++);
  reject("early refresh",x=>x.cases[0].observations[6].groups[0].weight_grams=70);
  reject("late refresh",x=>x.cases[0].observations[8].groups[0].weight_grams=100);
  reject("adjustment counted as record",x=>x.cases[0].observations[8].groups[0].count++);
  reject("unrelated group mutation",x=>x.cases[0].observations[8].groups[1].weight_grams--);
  reject("wrong HTTP status",x=>x.cases[0].observations[0].http_status=200);
  reject("missing HTTP status",x=>x.cases[0].observations[0].http_status=null);
  reject("extra field",x=>x.cases[0].observations[0].unexpected=1);
  reject("duplicate request",x=>x.cases[0].observations.push(clone(x.cases[0].observations[0])));
  reject("missing request",x=>x.cases[0].observations.pop());
  reject("extra request",x=>x.cases[0].observations.push({request_id:"extra",code:"REFRESHED",groups:null,http_status:200}));
  reject("extra case",x=>x.cases.push({...clone(x.cases[0]),case_id:"extra"}));
  reject("empty cases",x=>x.cases=[]);
  reject("unsorted groups",x=>x.cases[0].observations[8].groups.reverse());
  reject("negative total",x=>x.cases[0].observations[8].groups[0].weight_grams=-1);
  const zone=get("change1","native");zone.cases[0].observations[3].groups=[];test(!compare(out,zone,"change1","native",req).passed,"wrong timezone boundary");
  for(const s of ['{"a":1,"a":2}','{"a":1,"\\u0061":2}','[1,]','{"x":1e999}','{} garbage']){let failed=false;try{strictParse(s);}catch{failed=true;}test(failed,"strict JSON");}
  test(JSON.stringify(strictParse(JSON.stringify(out)))===JSON.stringify(out),"valid strict parse");
  return passed;
}
const read=(p)=>strictParse(new TextDecoder('utf-8',{fatal:true}).decode(readFileSync(p)));
const req=read(new URL('requirements.json',import.meta.url));
try{
  const argv=process.argv.slice(2);
  if(argv.length===1&&argv[0]==='--self-test'){console.log(JSON.stringify({passed:controls(req,read(new URL('public_example_output.json',import.meta.url)))}));}
  else{
    const opts={};for(let i=0;i<argv.length;i+=2){if(!['--expected','--expected-sha256','--actual','--phase','--mode'].includes(argv[i])||!argv[i+1]||Object.hasOwn(opts,argv[i]))throw Error('invalid arguments');opts[argv[i]]=argv[i+1];}
    if(Object.keys(opts).length!==5)throw Error('missing arguments');
    const expectedBytes=readFileSync(opts['--expected']);const pin=createHash('sha256').update(expectedBytes).digest('hex');if(pin!==opts['--expected-sha256'])throw Error('pin mismatch');
    const expected=strictParse(new TextDecoder('utf-8',{fatal:true}).decode(expectedBytes));let actual=null;try{actual=read(opts['--actual']);}catch{}
    const result=compare(expected,actual,opts['--phase'],opts['--mode'],req);console.log(JSON.stringify({...result,expected_sha256:pin},null,2));process.exitCode=result.passed?0:1;
  }
}catch{console.log(JSON.stringify({passed:false,kind:'input_or_expected_pin_invalid'}));process.exitCode=1;}
