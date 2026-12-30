/** Unexposed pure test-only trusted external boundary; no native capability or product route. */
import {createHmac,timingSafeEqual} from 'node:crypto';
const h=(secret,p,v)=>createHmac('sha256',secret).update(p+'\0'+v).digest('hex');
export function admit({token,secret,slug,guestId,now,verifiedAccount=null}){
 if(typeof token!=='string'||token.length>600||typeof guestId!=='string'||!/^[A-Za-z0-9_-]{16,64}$/.test(guestId))return {ok:false,code:'ticket'};
 const parts=token.split('.');if(parts.length!==2)return {ok:false,code:'ticket'};
 const [body,sig]=parts,want=h(secret,'ticket',body);
 if(Buffer.byteLength(sig)!==Buffer.byteLength(want)||!timingSafeEqual(Buffer.from(sig),Buffer.from(want)))return {ok:false,code:'ticket'};
 let t;try{t=JSON.parse(Buffer.from(body,'base64url').toString())}catch{return {ok:false,code:'ticket'}}
 if(typeof t?.s!=='string'||typeof t.n!=='string'||typeof t.g!=='string'||!Number.isSafeInteger(t.iat)||!Number.isSafeInteger(t.exp)||t.exp<=now||t.s!==slug||t.g!==h(secret,'guest',guestId))return {ok:false,code:'ticket'};
 if(now-t.iat<2500)return {ok:false,code:'too-fast'};
 return {ok:true,nonce:t.n,guestHash:t.g,viewerUserId:verifiedAccount,rarityRoll:parseInt(h(secret,'rarity',t.n).slice(0,8),16)/2**32};
}
export class ModeledPreboundReceipt{#used=new Set();#keys=new Map();redeem(a,k){if(!a.ok)return a;if(this.#keys.has(k)){let old=this.#keys.get(k);if(old.fingerprint!==JSON.stringify([a.nonce,a.guestHash,a.viewerUserId,a.rarityRoll]))return {ok:false,code:'reference-key-conflict'};return {...old.receipt,replayed:true};}if(this.#used.has(a.nonce))return {ok:false,code:'WIRE.INVALID_STATE'};this.#used.add(a.nonce);let r={ok:true,nonce:a.nonce};this.#keys.set(k,{fingerprint:JSON.stringify([a.nonce,a.guestHash,a.viewerUserId,a.rarityRoll]),receipt:r});return r;}}
