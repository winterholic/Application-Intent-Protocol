import {ident,textValue,require,sorted} from "../draft-core.mjs";
export const domain={
 fields:{
  create_org:["org_id","label"],add_member:["org_id","member_id","person_id","role","team_id"],
  create_department:["org_id","department_id"],create_team:["org_id","department_id","team_id"],
  roster:["org_id","person_id"],delegate:["org_id","member_id","role"],
  move_team:["org_id","team_id","department_id"],teams:["org_id","department_id","person_id"]
 },
 status:{CREATED:201,READ:200,DELEGATED:200,MOVED:200,REPLAYED:200,NOT_FOUND:404,CONFLICT:409,UNSUPPORTED:405},
 validate(field,value){if(field==="label")textValue(value);else if(field==="role")require(["member","planner","organizer"].includes(value),"invalid role");else ident(value);},
 create(phase){
  const orgs=new Map(), members=new Map(), departments=new Map(), teams=new Map();
  const out=(code,data=null)=>({code,data});
  const memberView=m=>({...m,department_id:teams.get(m.team_id).department_id});
  const inOrg=(map,id,org)=>map.get(id)?.org_id===org;
  const memberInOrg=(person,org)=>[...members.values()].some(m=>m.person_id===person&&m.org_id===org);
  const put=(map,id,value)=>{
    if(map.has(id))return out(JSON.stringify(map.get(id))===JSON.stringify(value)?"REPLAYED":"CONFLICT",JSON.stringify(map.get(id))===JSON.stringify(value)?map.get(id):null);
    map.set(id,value);return out("CREATED",value);
  };
  return op=>{
   const {kind,org_id,member_id,person_id,team_id,department_id,role,label}=op;
   if(kind==="delegate"&&phase==="initial"||kind==="move_team"&&phase!=="change2")return out("UNSUPPORTED");
   if(kind==="create_org")return put(orgs,org_id,{org_id,label});
   if(!orgs.has(org_id))return out("NOT_FOUND");
   if(kind==="create_department")return put(departments,department_id,{org_id,department_id});
   if(kind==="create_team"){
    if(!inOrg(departments,department_id,org_id))return out("NOT_FOUND");
    return put(teams,team_id,{org_id,team_id,department_id});
   }
   if(kind==="add_member"){
    if(!inOrg(teams,team_id,org_id))return out("NOT_FOUND");
    if(!members.has(member_id)&&memberInOrg(person_id,org_id))return out("CONFLICT");
    const result=put(members,member_id,{org_id,member_id,person_id,role,team_id});
    return out(result.code,result.data?memberView(result.data):null);
   }
   if(kind==="roster"||kind==="teams"){
    if(!memberInOrg(person_id,org_id))return out("NOT_FOUND");
    if(kind==="roster")return out("READ",sorted([...members.keys()]).filter(id=>inOrg(members,id,org_id)).map(id=>memberView(members.get(id))));
    if(!inOrg(departments,department_id,org_id))return out("NOT_FOUND");
    return out("READ",sorted([...teams.keys()]).filter(id=>inOrg(teams,id,org_id)&&teams.get(id).department_id===department_id).map(id=>teams.get(id)));
   }
   if(kind==="delegate"){
    if(!inOrg(members,member_id,org_id))return out("NOT_FOUND");
    const member=members.get(member_id);
    if(role!=="planner")return out("CONFLICT");
    if(member.role==="planner")return out("REPLAYED",memberView(member));
    if(member.role!=="member")return out("CONFLICT");
    member.role=role;return out("DELEGATED",memberView(member));
   }
   if(kind==="move_team"){
    if(!inOrg(teams,team_id,org_id)||!inOrg(departments,department_id,org_id))return out("NOT_FOUND");
    const team=teams.get(team_id);
    if(team.department_id===department_id)return out("REPLAYED",team);
    team.department_id=department_id;return out("MOVED",team);
   }
   throw Error("unreachable");
  };
 }
};
