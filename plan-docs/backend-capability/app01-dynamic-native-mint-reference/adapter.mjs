/** Synthetic trusted app-owned adapter; not production or public support. */
import './loader.mjs';import http from 'node:http';const {hmac,randomToken,signTicket,verifyTicket}=await import('./crypto.ts');import {admit} from './plan-docs/backend-capability/app01-guest-reference.mjs';
const secret=process.env.MERRIVOO_SECRET,ttl=Number(process.env.FIXTURE_TTL_MS||7200000);
if(![7200000,2800].includes(ttl))throw Error('fixture TTL unsupported');
async function native(path,body,bearer=null){
 const response=await fetch('http://'+process.env.APP_NATIVE+path,{method:'POST',headers:{'content-type':'application/json','x-aip-contract':process.env.APP_FP,authorization:bearer||'Bearer '+process.env.APP_GATEWAY},body:JSON.stringify(body)});
 const result=await response.json();console.error(JSON.stringify({path,body,status:response.status,result,caller:!!bearer}));return {status:response.status,result};
}
async function row(resource,field,value,select,bearer=null){let r=await native('/read',{query:{read:resource,select,filter:[{field,op:'eq',value}],limit:1}},bearer);return r.result.ok&&r.result.rows?.length===1?r.result.rows[0]:null;}
function reply(res,status,body){res.writeHead(status,{'content-type':'application/json'});res.end(JSON.stringify(body));}
const app=http.createServer(async(req,res)=>{
 try{
  let raw='';for await(const part of req){raw+=part;if(raw.length>4096)return reply(res,400,{code:'BAD_BODY'})}
  let b=JSON.parse(raw);let guest=(req.headers.cookie||'').match(/(?:^|;\s*)mv_gid=([A-Za-z0-9_-]{16,64})(?:;|$)/)?.[1],bearer=req.headers.authorization;
  if(!guest||!bearer?.startsWith('Bearer '))return reply(res,403,{code:'GUEST_AUTH_REQUIRED'});
  const gh=hmac('guest',guest),actor=await row('Member','guestHash',gh,['id','role','guestHash'],bearer);
  if(!actor||actor.role!=='GUEST'||actor.guestHash!==gh)return reply(res,403,{code:'GUEST_IDENTITY_MISMATCH'});
  if(req.url==='/issue'){
   if(!b||Object.keys(b).join(',')!=='slug'||typeof b.slug!=='string'||!/^[A-Za-z0-9]{10,24}$/.test(b.slug))return reply(res,400,{code:'ISSUE_ONLY_SLUG'});
   const u=await row('Universe','slug',b.slug,['id','slug','sharing']);if(!u||!u.sharing)return reply(res,404,{code:'SHARING_UNAVAILABLE'});
   const iat=Date.now(),n=randomToken(18),exp=iat+ttl,t={s:u.slug,n,iat,exp,g:gh},token=signTicket(t);
   const vals={universe:u.id,guest:actor.id,slug:u.slug,guestHash:gh,nonce:n,issuedAt:new Date(iat).toISOString(),readyAt:new Date(iat+2500).toISOString(),expiresAt:new Date(exp).toISOString(),consumed:false};
   const x=await native('/apply',{key:'mint-'+n,request:{atomic:[{create:'Ticket',values:vals}]}});
   if(!x.result.ok)return reply(res,x.status,{code:'NATIVE_MINT_REFUSED',result:x.result});
   return reply(res,201,{code:'ISSUED',token});
  }
  if(req.url!=='/redeem')return reply(res,404,{code:'NO_ROUTE'});
  if(!b||Object.keys(b).sort().join(',')!=='slug,token')return reply(res,400,{code:'REDEEM_ONLY_SLUG_TOKEN'});
  const t=verifyTicket(b.token),a=admit({token:b.token,secret,slug:b.slug,guestId:guest,now:Date.now()});
  if(!t||!a.ok)return reply(res,403,{code:a.code||'ticket'});
  const bound=await row('Ticket','nonce',t.n,['id','guest','slug','guestHash','nonce','issuedAt','readyAt','expiresAt','consumed']);
  if(!bound||bound.guest!==actor.id||bound.slug!==t.s||bound.guestHash!==t.g||Date.parse(bound.issuedAt)!==t.iat||Date.parse(bound.readyAt)!==t.iat+2500||Date.parse(bound.expiresAt)!==t.exp)return reply(res,403,{code:'BOUND_MISMATCH'});
  const x=await native('/apply',{key:'redeem-'+t.n,request:{apply:'Ticket.redeem',target:{ids:[bound.id]}}});
  return reply(res,x.status,{code:'NATIVE',result:x.result});
 }catch(e){console.error(JSON.stringify({error:String(e)}));return reply(res,500,{code:'FIXTURE_ERROR'});}
});
app.listen(0,'127.0.0.1',()=>console.log('127.0.0.1:'+app.address().port));
