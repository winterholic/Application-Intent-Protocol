// Shared comparison negative controls, exercised against each real draft trace.
import {comparePinned} from "./compare-public-draft.mjs";
import {require} from "./draft-core.mjs";
export function comparisonControls(trace,status,digest){
 const expected=JSON.stringify(trace), pin=digest(expected);
 let checks=0;
 const eq=(ok)=>{require(ok,"comparison control failed");checks++};
 const copy=x=>JSON.parse(JSON.stringify(x));
 for(const item of trace.cases){
  const options={phase:item.phase,mode:item.mode,status,pin,digest};
  const pack={schema_version:1,cases:[item]};
  const evaluate=p=>comparePinned(expected,JSON.stringify(p),options);
  const result=evaluate(pack);
  eq(result.passed&&result.expected_observations===item.observations.length);
  eq(!evaluate({schema_version:1,cases:[]}).passed);
  const extra=copy(pack);extra.cases.push({...copy(item),case_id:"extra"});eq(!evaluate(extra).passed);
  const wrong=copy(pack);wrong.cases[0].observations.reverse();eq(!evaluate(wrong).passed);
  const missing=copy(pack);missing.cases[0].observations.pop();eq(!evaluate(missing).passed);
  const duplicate=copy(pack);duplicate.cases[0].observations.push(copy(item.observations[0]));eq(!evaluate(duplicate).passed);
  const altered=copy(pack);altered.cases[0].observations[0].data={unexpected:true};eq(!evaluate(altered).passed);
  const statusChanged=copy(pack);statusChanged.cases[0].observations[0].http_status=999;eq(!evaluate(statusChanged).passed);
  const shape=copy(pack);shape.cases[0].observations[0].unexpected="bad";eq(!evaluate(shape).passed);
  const raw=JSON.stringify(pack).replace('"schema_version":1','"schema_version":1,"schema_version":1');
  eq(!comparePinned(expected,raw,options).passed);
  eq(!comparePinned(expected,"",options).passed);
  let rejected=false;try{comparePinned(expected+" ",JSON.stringify(pack),options)}catch{rejected=true}eq(rejected);
  const reordered=copy(pack);reordered.cases[0].observations[0]=Object.fromEntries(Object.entries(reordered.cases[0].observations[0]).reverse());eq(evaluate(reordered).passed);
 }
 return checks;
}
