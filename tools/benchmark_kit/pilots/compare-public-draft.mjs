// Reviewer-side comparison only: no actual trace can supply its own expected trace.
import {PHASES,MODES,require,exact,ident} from "./draft-core.mjs";

export function decodeTrace(text){
  require(typeof text==="string","invalid JSON input");
  const value=JSON.parse(text), stack=[];
  // JSON.parse checks grammar; the second pass checks decoded duplicate keys.
  for(let i=0;i<text.length;i++){
    const ch=text[i];
    if(ch==="{")stack.push(new Set());
    else if(ch==="[")stack.push(null);
    else if(ch==="}"||ch==="]")stack.pop();
    else if(ch==='"'){
      const start=i;
      for(i++;i<text.length;i++){if(text[i]==="\\")i++;else if(text[i]==='"')break;}
      let next=i+1;while(next<text.length&&" \r\n\t".includes(text[next]))next++;
      if(text[next]===":"){
        const key=JSON.parse(text.slice(start,i+1)), keys=stack.at(-1);
        require(keys&&!keys.has(key),"duplicate JSON member");
        keys.add(key);
      }
    }
  }
  const pending=[value];
  while(pending.length){
    const item=pending.pop();
    if(typeof item==="number")require(Number.isSafeInteger(item),"invalid fixture integer");
    else if(typeof item==="string")require(!/[\uD800-\uDFFF]/u.test(item),"invalid Unicode scalar");
    else if(item!==null&&typeof item==="object"){
      for(const [key,child] of Object.entries(item)){
        require(!/[\uD800-\uDFFF]/u.test(key),"invalid Unicode key");
        pending.push(child);
      }
    }
  }
  return value;
}

const FIELDS=["request_id","code","data","http_status"];
function validate(pack,status){
  exact(pack,["schema_version","cases"]);
  require(pack.schema_version===1&&Array.isArray(pack.cases),"invalid pack");
  const result=new Map();
  for(const item of pack.cases){
    exact(item,["case_id","phase","mode","observations"]);
    ident(item.case_id);
    require(PHASES.includes(item.phase)&&MODES.includes(item.mode)&&Array.isArray(item.observations),"invalid case");
    const key=[item.phase,item.mode,item.case_id].join(":");
    require(!result.has(key),"duplicate case");
    const ids=new Set();
    for(const row of item.observations){
      exact(row,FIELDS);ident(row.request_id);
      require(!ids.has(row.request_id),"duplicate request");ids.add(row.request_id);
      require(typeof row.code==="string"&&Object.hasOwn(status,row.code),"unknown code");
      require(row.http_status===(item.mode==="native"?null:status[row.code]),"invalid status");
    }
    result.set(key,item);
  }
  return result;
}

// Object key order is immaterial, arrays are ordered; types never coerce.
function same(a,b){
  const pending=[[a,b]];
  while(pending.length){
    const [x,y]=pending.pop();
    if(x===y)continue;
    if(x===null||y===null||typeof x!=="object"||typeof y!=="object"||Array.isArray(x)!==Array.isArray(y))return false;
    const k=Object.keys(x);
    if(k.length!==Object.keys(y).length||k.some(key=>!Object.hasOwn(y,key)))return false;
    for(const key of k)pending.push([x[key],y[key]]);
  }
  return true;
}

export function comparePinned(expectedText,actualText,{phase,mode,status,pin,digest}){
  require(PHASES.includes(phase)&&MODES.includes(mode),"invalid phase or mode");
  require(typeof pin==="string"&&/^[a-f0-9]{64}$/.test(pin)&&digest(expectedText)===pin,"expected pin mismatch");
  const expected=new Map([...validate(decodeTrace(expectedText),status)].filter(([,c])=>c.phase===phase&&c.mode===mode));
  require(expected.size>0&&[...expected.values()].every(c=>c.observations.length>0),"empty denominator");
  const report={passed:false,expected_cases:expected.size,expected_observations:[...expected.values()].reduce((n,c)=>n+c.observations.length,0),matched_cases:0,matched_observations:0,mismatches:[]};
  let actual;
  try{actual=validate(decodeTrace(actualText),status);}catch{report.mismatches.push({kind:"malformed_actual"});return report;}
  for(const [key,item] of expected){
    const got=actual.get(key);
    if(!got){report.mismatches.push({kind:"missing_case",case_id:item.case_id});continue;}
    const want=item.observations, rows=got.observations;
    if(want.length!==rows.length)report.mismatches.push({kind:"observation_count",case_id:item.case_id});
    let matched=0;
    for(let i=0;i<Math.min(want.length,rows.length);i++){
      const fields=FIELDS.filter(f=>!same(want[i][f],rows[i][f]));
      if(fields.length)report.mismatches.push({kind:"observation_mismatch",case_id:item.case_id,index:i,fields});
      else matched++;
    }
    report.matched_observations+=matched;
    if(matched===want.length&&matched===rows.length)report.matched_cases++;
  }
  for(const [key,item] of actual)if(!expected.has(key))report.mismatches.push({kind:"unexpected_case",case_id:item.case_id});
  report.passed=!report.mismatches.length&&report.matched_cases===report.expected_cases&&report.matched_observations===report.expected_observations;
  return report;
}
