// Trusted L4 adapter. Actual app-owned source helpers; no SQL or native algorithm claim.
import fs from 'node:fs';
import assert from 'node:assert/strict';
import {catalog} from './original/src/catalog/index.ts';
import {generateUniverse,scoreVisit,layoutVisits,PLACEMENT_VERSION,CALC_VERSION} from './original/src/domain/universe.ts';
import {giftScore,rarityFor,contributionCounts} from './original/src/domain/gifts.ts';
import {availableOrnaments} from './original/vendor/merrivoo-design-system/engine/index.mjs';
const OWNER={eve:'village','i-call':'go','i-weekend':'trip',relic:'cocoa','i-group':'joke','i-comfort':'listen','i-need':'people',look:'plain'};
const seeds={'10':'fixtureseed0001','20':'fixtureseed0002'};
const lows={'g-call':'home','g-comfort':'fix','g-trip':'oversleep','g-need':'rest'};
const highs={'g-call':'go','g-comfort':'listen','g-trip':'wander','g-need':'people'};
const variants={'first-A':{answers:lows,roll:.7,counts:{isOwner:false,guestAlreadyCounted:false,ipAllowed:true,flagged:false},messagePrivate:false,createdAt:'2026-01-01T00:00:00.000Z',offset:0},
 'second-A':{answers:highs,roll:.98,counts:{isOwner:false,guestAlreadyCounted:true,ipAllowed:true,flagged:false},messagePrivate:true,createdAt:'2026-01-01T00:00:01.000Z',offset:1},
 'alternate-A':{answers:{...highs,'g-trip':'stay'},roll:.91,counts:{isOwner:false,guestAlreadyCounted:false,ipAllowed:true,flagged:false},messagePrivate:false,createdAt:'2026-01-01T00:00:02.000Z',offset:2},
 'first-B':{answers:highs,roll:.01,counts:{isOwner:false,guestAlreadyCounted:false,ipAllowed:true,flagged:false},messagePrivate:true,createdAt:'2026-01-01T00:00:00.000Z',offset:0}};
const n=JSON.parse(fs.readFileSync(0,'utf8'));
const look=generateUniverse(catalog,OWNER,seeds[n.id]);const owner={traits:look.traits,answers:OWNER,calcVersion:CALC_VERSION,name:'FixtureOwner'};
if(n.mode==='universe'){console.log(JSON.stringify({id:n.id,worldId:look.worldId,treeId:look.treeId,look}));process.exit(0)}
const u=n.universe;assert.equal(String(u.id),n.id);assert.equal(u.worldId,look.worldId);assert.equal(u.treeId,look.treeId);assert.equal(u.visitCount,n.existing.length);
assert.ok(u.revision===0||u.revision===1);
const spec=variants[n.sourceKey];assert.ok(spec);
const world=catalog.worlds.find(x=>x.id===look.worldId),tree=catalog.trees.find(x=>x.id===look.treeId);
const pool=availableOrnaments(catalog,world,tree).filter(x=>x.id!=='star');
const orn=pool[spec.offset];const result=scoreVisit(catalog,look,owner,{answers:spec.answers,scoreKey:n.sourceKey});
const rarity=rarityFor(spec.roll),counted=contributionCounts(spec.counts);
const item={id:n.sourceKey,ornamentId:orn.id,score:result.score,createdAt:spec.createdAt,status:spec.counts.flagged?'HIDDEN':'VISIBLE'};
const existing=n.existing.map(r=>({id:r.sourceKey,ornamentId:r.ornamentId,score:r.score,createdAt:r.createdAt,status:r.status}));
const inputs=[...existing,item].filter(r=>r.status==='VISIBLE');
const layout=layoutVisits(catalog,look,inputs);
function encode(p){
 if(!p)return {zone:'NONE',u:0,v:0,w:0,rotate:0,z:0,anchorX:0,anchorY:0};
 const quant=(x,f)=>{const v=Math.round(x*f);assert.ok(Math.abs(v/f-x)<1e-9);return v};
 return {zone:p.zone.toUpperCase(),u:quant(p.u,10000),v:quant(p.v,10000),w:quant(p.w,10000),rotate:quant(p.rotate,1000),z:p.z,anchorX:quant(p.anchor.x,10000),anchorY:quant(p.anchor.y,10000)};
}
const revision=u.revision+1;
const values={universe:n.id,baseRevision:u.revision,targetRevision:revision,stage:'PENDING',version:0,sourceKey:n.sourceKey,ornamentId:orn.id,score:result.score,giftScore:giftScore(orn,rarity),rarity:rarity.toUpperCase(),counted,status:item.status,messagePrivate:spec.messagePrivate,resultLine:result.resultLine,createdAt:spec.createdAt,...encode(layout.get(item.id))};
const expected={...values,placementVersion:PLACEMENT_VERSION,layoutRevision:revision};
for(const k of ['baseRevision','targetRevision','stage','version'])delete expected[k];
let priorExpected=null;
if(n.existing.length){
 const old=n.existing[0],p=encode(layout.get(old.sourceKey));
 values.priorVisit=old.id;
 for(const [k,v] of Object.entries(p))values['old'+k[0].toUpperCase()+k.slice(1)]=v;
 priorExpected={...old,...p,placementVersion:PLACEMENT_VERSION,layoutRevision:revision};
}
const all=(priorExpected?[priorExpected,expected]:[expected]),vis=all.filter(r=>r.status==='VISIBLE');
console.log(JSON.stringify({plan:u.revision===0?'FirstPlan':'NextPlan',values,expected,priorExpected,look:{worldId:look.worldId,treeId:look.treeId,seed:look.seed},source:{score:result.score,reasons:result.reasons,resultLine:result.resultLine,giftScore:values.giftScore,rarity,counted,layout:[...layout.entries()]},aggregate:{visitCount:all.length,giftCount:vis.length,giftTotal:vis.reduce((s,r)=>s+(r.counted?r.giftScore:0),0),revision}}));
