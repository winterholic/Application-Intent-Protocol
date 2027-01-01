import {ident,integer,require,exact} from "../draft-core.mjs";
export const domain={
 fields:{configure:["provider"],submit:["update_id","payload"],deliver:["update_id","outcome"],read:["update_id"],stock:["resource_id"]},
 status:{CONFIGURED:null,CREATED:201,READ:200,REPLAYED:200,DELAYED:null,DELIVERED:null,NOT_FOUND:404,CONFLICT:409,UNSUPPORTED:405},
 validate(field,value){
  if(field==="provider")require(["north","south"].includes(value),"invalid provider");
  else if(field==="outcome")require(["success","temporary_unavailable"].includes(value),"invalid provider outcome");
  else if(field==="payload"){
   require(value&&typeof value==="object"&&!Array.isArray(value),"invalid payload");
   if(Object.hasOwn(value,"resource_id")){exact(value,["resource_id","quantity"]);ident(value.resource_id);integer(value.quantity);}
   else{exact(value,["seed_code","available_units"]);ident(value.seed_code);integer(value.available_units);}
  }else ident(value);
 },
 create(phase){
  let provider="north";const updates=new Map(),stocks=new Map();
  const out=(code,data=null)=>({code,data});
  const view=u=>({...u,attempts:u.attempts.map(a=>({...a}))});
  return op=>{
   const {kind,update_id,payload,resource_id,outcome}=op;
   if(kind==="configure"){
    if(phase!=="change2")return out("UNSUPPORTED");
    provider=op.provider;return out("CONFIGURED",{provider});
   }
   if(kind==="stock")return stocks.has(resource_id)?out("READ",{resource_id,...stocks.get(resource_id)}):out("NOT_FOUND");
   if(kind==="submit"){
    const old=Object.hasOwn(payload,"resource_id");
    if(old!==(phase==="initial"))return out("CONFLICT");
    const id=old?payload.resource_id:payload.seed_code,qty=old?payload.quantity:payload.available_units;
    if(updates.has(update_id)){
     const prior=updates.get(update_id);
     return prior.resource_id===id&&prior.quantity===qty?out("REPLAYED",view(prior)):out("CONFLICT");
    }
    const u={update_id,resource_id:id,quantity:qty,provider,state:"PENDING",attempts:[],receipt_id:null};
    updates.set(update_id,u);stocks.set(id,{quantity:qty,applied_count:(stocks.get(id)?.applied_count??0)+1});
    return out("CREATED",view(u));
   }
   const u=updates.get(update_id);
   if(!u)return out("NOT_FOUND");
   if(kind==="read")return out("READ",view(u));
   if(kind==="deliver"){
    if(u.state==="DELIVERED")return out("REPLAYED",view(u));
    if(outcome==="temporary_unavailable"&&phase!=="change2")return out("UNSUPPORTED");
    const index=u.attempts.length+1;
    u.attempts.push({attempt:index,provider:u.provider,outcome});
    if(outcome==="temporary_unavailable"){u.state="DELAYED";return out("DELAYED",view(u));}
    u.state="DELIVERED";u.receipt_id=u.provider+"-"+u.update_id;return out("DELIVERED",view(u));
   }
   throw Error("unreachable");
  };
 }
};
