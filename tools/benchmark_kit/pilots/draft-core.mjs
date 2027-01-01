// Public deterministic benchmark draft helper; not a real product or sealed oracle.
export const PHASES=["initial","change1","change2"], MODES=["native","integration"];
export function require(ok, message){if(!ok)throw new Error(message);}
export function exact(value, fields){require(value!==null && typeof value==="object" && !Array.isArray(value) && fields.every(f=>Object.hasOwn(value,f)) && Object.keys(value).length===fields.length,"invalid fields");}
export function ident(value){require(typeof value==="string" && /^[A-Za-z0-9_-]+$/.test(value),"invalid identifier");}
export function textValue(value){require(typeof value==="string"&&value.trim().length>0,"invalid text");}
export function integer(value){require(Number.isSafeInteger(value)&&value>=0,"invalid integer");}
export function clone(value){return JSON.parse(JSON.stringify(value));}
export function sorted(values){return [...values].sort();}
export function run(pack, domain, modes=MODES){
  exact(pack,["schema_version","cases"]);
  require(pack.schema_version===1&&Array.isArray(pack.cases)&&pack.cases.length>0,"invalid pack");
  require(Array.isArray(modes)&&modes.length>0&&new Set(modes).size===modes.length&&modes.every(m=>MODES.includes(m)),"invalid modes");
  const cases=[], seen=new Set();
  for(const item of pack.cases){
    exact(item,["case_id","phase","operations"]);ident(item.case_id);
    require(PHASES.includes(item.phase)&&Array.isArray(item.operations)&&item.operations.length>0,"invalid case");
    const key=item.phase+":"+item.case_id;
    require(!seen.has(key),"duplicate case");seen.add(key);
    const ids=new Set();
    for(const op of item.operations){
      require(op&&typeof op.kind==="string"&&Object.hasOwn(domain.fields,op.kind),"invalid action");
      exact(op,["request_id","kind",...domain.fields[op.kind]]);
      ident(op.request_id);require(!ids.has(op.request_id),"duplicate request");ids.add(op.request_id);
      for(const f of domain.fields[op.kind])domain.validate(f,op[f]);
    }
    for(const mode of modes){
      const state=domain.create(item.phase);
      const observations=item.operations.map(op=>{
        const result=state(op);
        require(Object.hasOwn(domain.status,result.code),"unknown result");
        return {request_id:op.request_id,code:result.code,data:clone(result.data??null),http_status:mode==="integration"?domain.status[result.code]:null};
      });
      cases.push({case_id:item.case_id,phase:item.phase,mode,observations});
    }
  }
  return {schema_version:1,cases};
}
