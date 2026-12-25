// Explicit synthetic dependencies: no external auth, actual cookie store or DB.
export const c={browser:new Map(),sets:[],account:null,error:false,authCalls:0,share:true,calls:[],receipts:new Map(),sequence:0};
export async function cookies(){return {get:n=>c.browser.has(n)?{name:n,value:c.browser.get(n)}:undefined,getAll:()=>[...c.browser].map(([name,value])=>({name,value})),set:(name,value,options)=>{c.browser.set(name,value);c.sets.push({name,value,options})}};}
export const NextResponse={json:(data,init)=>Response.json(data,init)};
export function createServerClient(){return {auth:{getUser:async()=>{c.authCalls++;return {data:{user:c.account?{id:c.account}:null},error:c.error?new Error('synthetic rejection'):null}}}};}
export async function hit(){return true;}
export async function getPublicUniverse(slug){return c.share?{slug}:null;}
// Source-compatible mock of pinned repo.ts replay-before-sharing order, not actual DB/scoring/locking.
export async function addVisit(slug,input){const key=slug+'|'+input.nonce;c.calls.push({slug,...Object.fromEntries(Object.entries(input).filter(([k,v])=>typeof v!=='function'))});if(c.receipts.has(key))return {kind:'replayed',result:c.receipts.get(key)};if(!c.share)return {kind:'not-found'};const result={id:'fixture-visit-'+(++c.sequence)};c.receipts.set(key,result);return {kind:'ok',result};}
