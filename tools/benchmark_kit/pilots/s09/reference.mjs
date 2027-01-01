import {ident,textValue,integer,require} from "../draft-core.mjs";
const outputs={concise:["Museum"," recording"," summary"," complete"],detailed:["Detailed"," museum"," recording"," transcript"," draft"]};
export const domain={
 fields:{configure:["model"],create:["draft_id","prompt","budget"],advance:["draft_id","steps"],events:["draft_id"],read:["draft_id"],cancel:["draft_id"]},
 status:{CONFIGURED:null,CREATED:201,REPLAYED:200,ADVANCED:null,READ:200,CANCELLED:200,NOT_FOUND:404,CONFLICT:409,UNSUPPORTED:405},
 validate(field,value){if(field==="model")require(Object.hasOwn(outputs,value),"invalid model");else if(field==="prompt")textValue(value);else if(field==="budget"){integer(value);require(value>=1&&value<=16,"invalid budget");}else if(field==="steps"){integer(value);require(value<=16,"invalid steps");}else ident(value);},
 create(phase){
  let model="concise";const drafts=new Map();
  const out=(code,data=null)=>({code,data});
  const view=d=>({draft_id:d.draft_id,model:d.model,budget:d.budget,state:d.state,usage:{unit:"fixture_chunk",input_units:1,output_units:d.events.length},text:d.events.map(e=>e.text).join("")});
  return op=>{
   const {kind,draft_id,prompt,budget,steps}=op;
   if(kind==="configure"){
    if(phase==="initial")return out("UNSUPPORTED");
    model=op.model;return out("CONFIGURED",{model});
   }
   if(kind==="cancel"&&phase!=="change2")return out("UNSUPPORTED");
   if(kind==="create"){
    if(phase!=="change2"&&budget!==4)return out("UNSUPPORTED");
    if(drafts.has(draft_id)){
     const d=drafts.get(draft_id);
     return d.prompt===prompt&&d.budget===budget?out("REPLAYED",view(d)):out("CONFLICT");
    }
    const d={draft_id,prompt,budget,model,state:"RUNNING",events:[]};
    drafts.set(draft_id,d);return out("CREATED",view(d));
   }
   const d=drafts.get(draft_id);
   if(!d)return out("NOT_FOUND");
   if(kind==="read")return out("READ",view(d));
   if(kind==="events")return out("READ",{events:d.events,receipt:view(d)});
   if(kind==="cancel"){
    if(d.state==="CANCELLED")return out("REPLAYED",view(d));
    if(d.state!=="RUNNING")return out("CONFLICT");
    d.state="CANCELLED";return out("CANCELLED",view(d));
   }
   if(kind==="advance"){
    if(d.state!=="RUNNING")return out("ADVANCED",view(d));
    const tokens=outputs[d.model],limit=Math.min(tokens.length,d.budget);
    const count=Math.min(steps,limit-d.events.length);
    for(let i=0;i<count;i++){const index=d.events.length;d.events.push({sequence:index+1,text:tokens[index]});}
    if(d.events.length===limit)d.state=limit===tokens.length?"COMPLETED":"BUDGET_EXHAUSTED";
    return out("ADVANCED",view(d));
   }
   throw Error("unreachable");
  };
 }
};
