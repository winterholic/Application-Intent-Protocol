// Neutral protocol experiment: a station calibration recording, unrelated to
// historical application models. No server is inferred from the receipt script.
import assert from "node:assert/strict";
import {connect} from "../sdk/transport/transport.ts";

export const fingerprint="b".repeat(64);
export const correlation="req_89abcdef0123456789abcdef";
export const inspection={apply:"Gauge.certify",target:{ids:["73"]}};
export const dashboard={read:"Gauge",select:["id"]};
export const receipt={ok:true,changed:["73"],unchanged:[],tags:["Gauge"],replayed:true};
export const visible=(value:unknown="73")=>({ok:true,rows:[value],deps:["Gauge"],maxAgeMs:60000});
export const principal=(actorId:unknown="41",remainingMs:unknown=60000)=>({ok:true,principal:{actorId},remainingMs});
export const json=(value:unknown)=>new Response(JSON.stringify(value),{headers:{"content-type":"application/json"}});
export function barrier(){
 let enter!:()=>void,release!:()=>void;
 const entered=new Promise<void>(r=>{enter=r});
 const unlocked=new Promise<void>(r=>{release=r});
 return {entered,release,async hold(){enter();await unlocked}};
}
export type Call={path:string,token:string|null,body:any};
export type Exchange=(call:Call)=>Response|Promise<Response>;
export function timeline(effect:Exchange,options:{token?:string|null;session?:Exchange;settings?:Parameters<typeof connect>[3]}={}){
 const calls:Call[]=[];
 const token=options.token===undefined?"initial":options.token;
 const client=connect("http://calibration.invalid",token,async(url,init)=>{
  const call={path:new URL(String(url)).pathname,token:new Headers(init?.headers).get("authorization"),body:JSON.parse(String(init?.body))};
  calls.push(call);
  if(call.path==="/session"){
   if(options.session)return options.session(call);
   return json(call.token==="Bearer denied"?{ok:false,code:"WIRE.UNAUTHENTICATED"}:call.token===null?principal(null,null):principal(call.token==="Bearer foreign"?"42":"41"));
  }
  return effect(call);
 },options.settings);
 return {client,calls,traffic:()=>calls.filter(c=>c.path!=="/session")};
}
export function sameBody(calls:Call[],request:unknown,key:string){
 assert.ok(calls.length>0);
 for(const call of calls){assert.equal(call.path,"/apply");assert.deepEqual(call.body,{request,key})}
}
