import {ident,textValue,integer,require} from "../draft-core.mjs";
export const domain={
 fields:{
  join:["channel_id","member_id","label"],append:["channel_id","member_id","message_id","body"],
  messages:["channel_id","member_id","cursor"],pin:["channel_id","member_id","message_id"],
  pins:["channel_id","member_id"],archive_member:["channel_id","member_id","archived_label"]
 },
 status:{JOINED:201,APPENDED:201,READ:200,PINNED:200,ARCHIVED:200,REPLAYED:200,NOT_FOUND:404,CONFLICT:409,UNSUPPORTED:405},
 validate(field,value){if(["label","body","archived_label"].includes(field))textValue(value);else if(field==="cursor")integer(value);else ident(value);},
 create(phase){
  const channels=new Map();
  const out=(code,data=null)=>({code,data});
  const view=(channel,m)=>({...m,label:channel.members.get(m.member_id).label});
  const memberView=(channel,id)=>({...channel.members.get(id),member_id:id});
  return op=>{
   const {kind,channel_id,member_id,message_id,body,label,archived_label,cursor}=op;
   if((kind==="pin"||kind==="pins")&&phase==="initial"||kind==="archive_member"&&phase!=="change2")return out("UNSUPPORTED");
   if(kind==="join"){
    if(!channels.has(channel_id))channels.set(channel_id,{members:new Map(),messages:[],byId:new Map(),pins:new Set()});
    const channel=channels.get(channel_id);
    if(channel.members.has(member_id)){
     const member=channel.members.get(member_id);
     return member.original_label===label&&!member.archived?out("REPLAYED",memberView(channel,member_id)):out("CONFLICT");
    }
    channel.members.set(member_id,{label,original_label:label,archived:false});
    return out("JOINED",memberView(channel,member_id));
   }
   const channel=channels.get(channel_id);
   if(!channel||!channel.members.has(member_id))return out("NOT_FOUND");
   const member=channel.members.get(member_id);
   if(kind==="archive_member"){
    if(member.archived)return member.label===archived_label?out("REPLAYED",memberView(channel,member_id)):out("CONFLICT");
    member.label=archived_label;member.archived=true;return out("ARCHIVED",memberView(channel,member_id));
   }
   if(member.archived)return out("CONFLICT");
   if(kind==="append"){
    if(channel.byId.has(message_id)){
     const prior=channel.byId.get(message_id);
     return prior.member_id===member_id&&prior.body===body?out("REPLAYED",view(channel,prior)):out("CONFLICT");
    }
    const msg={message_id,member_id,body,sequence:channel.messages.length+1};
    channel.messages.push(msg);channel.byId.set(message_id,msg);return out("APPENDED",view(channel,msg));
   }
   if(kind==="messages"){
    if(cursor>channel.messages.length)return out("CONFLICT");
    return out("READ",{messages:channel.messages.slice(cursor).map(m=>view(channel,m)),next_cursor:channel.messages.length});
   }
   if(kind==="pin"){
    if(!channel.byId.has(message_id))return out("NOT_FOUND");
    const msg=channel.byId.get(message_id);
    if(channel.pins.has(message_id))return out("REPLAYED",view(channel,msg));
    channel.pins.add(message_id);return out("PINNED",view(channel,msg));
   }
   if(kind==="pins")return out("READ",channel.messages.filter(m=>channel.pins.has(m.message_id)).map(m=>view(channel,m)));
   throw Error("unreachable");
  };
 }
};
