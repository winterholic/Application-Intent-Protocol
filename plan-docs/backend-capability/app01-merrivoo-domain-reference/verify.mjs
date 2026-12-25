import assert from 'node:assert/strict';
import fs from 'node:fs';
import crypto from 'node:crypto';
import path from 'node:path';
import {fileURLToPath} from 'node:url';
import {execFileSync} from 'node:child_process';
import {stripTypeScriptTypes} from 'node:module';
import {catalog} from './original/src/catalog/index.ts';
import {generateUniverse,lookFor,scoreVisit,planVisit,layoutVisits,compatOrder,sceneState,placementTreePx,CALC_VERSION,PLACEMENT_VERSION,LAYOUT_CANDIDATES} from './original/src/domain/universe.ts';
import {compatFor,scoreCompatIdentity,scoreCompat} from './original/src/domain/compat.ts';
import {traitsFromAnswers} from './original/src/domain/profile.ts';
import {identityFromAnswers,hasIdentity} from './original/src/domain/persona.ts';
import {giftScore,ornamentPoints,rarityFor,contributionCounts,isRarity} from './original/src/domain/gifts.ts';
import {OWNER_QUESTIONS,GUEST_QUESTIONS} from './original/src/domain/questions.ts';
import {MESSAGE_PREVIEW} from './original/src/types/api.ts';
import {availableOrnaments,treeCompat} from './original/vendor/merrivoo-design-system/engine/index.mjs';
const here=path.dirname(fileURLToPath(import.meta.url));
const checks=[],cases={};
function ok(label,condition,detail){assert.ok(condition,label);checks.push(label);if(detail!==undefined)cases[label]=detail;console.log('PASS',label);}
function eq(label,a,b){assert.deepEqual(a,b,label);checks.push(label);console.log('PASS',label);}
const stable=m=>[...m.entries()].sort((a,b)=>a[0].localeCompare(b[0]));
const hash=x=>crypto.createHash('sha256').update(JSON.stringify(x)).digest('hex');
const byTree=id=>catalog.trees.find(x=>x.id===id), byWorld=id=>catalog.worlds.find(x=>x.id===id), byOrn=id=>catalog.ornaments.find(x=>x.id===id);
const pins=fs.readFileSync(path.join(here,'original-pins.txt'),'utf8').trim().split('\n');
for(const line of pins){const [want,p]=line.split(' ');assert.equal(execFileSync('git',['hash-object',path.join(here,'original',p)],{encoding:'utf8'}).trim(),want)}
eq('all original Git blob pins reverified',pins.length,27);
eq('catalog exact counts', [catalog.version,catalog.worlds.length,catalog.trees.length,catalog.ornaments.length],['2.0.0',10,18,127]);
eq('versions', [CALC_VERSION,PLACEMENT_VERSION,LAYOUT_CANDIDATES],[3,4,120]);

// Independent literal identity vectors, [social,plan,heart,play], copied
// from the historical questionnaire contract, not derived from runtime functions.
const V={
 call:{go:[2,-1,0,0],ask:[0,2,0,0],home:[-2,0,0,0],who:[-1,0,0,-1]},
 weekend:{sleep:[-1,0,0,-1],trip:[0,-2,0,0],todo:[0,2,0,0],call:[2,0,0,0]},
 group:{joke:[1,0,0,2],leader:[0,2,-1,0],react:[0,0,2,0],lurk:[-1,-1,0,-1]},
 comfort:{listen:[0,0,2,-1],fix:[0,1,-2,0],food:[1,0,-1,0],meme:[0,0,0,2]},
 need:{rest:[-2,0,0,-1],bonus:[0,0,-1,1],people:[2,0,1,0],adventure:[0,-2,0,0]},
 trip:{oversleep:[0,2,0,1],wander:[1,-2,0,0],bicker:[0,0,-1,2],stay:[-2,0,1,0]}
};
const dot=(a,b)=>a.reduce((sum,n,i)=>sum+n*b[i],0),norm=x=>Math.sqrt(dot(x,x));
const OW=[
 {eve:'village','i-call':'go','i-weekend':'trip',relic:'cocoa','i-group':'joke','i-comfort':'listen','i-need':'people',look:'plain'},
 {eve:'forest','i-call':'home','i-weekend':'sleep',relic:'old-book','i-group':'react','i-comfort':'fix','i-need':'rest',look:'lux'},
 {eve:'office','i-call':'ask','i-weekend':'todo',relic:'future-gift','i-group':'leader','i-comfort':'food','i-need':'bonus',look:'funny'}
];
const identity=a=>['call','weekend','group','comfort','need'].map(k=>V[k][a['i-'+k]]).reduce((acc,x)=>acc.map((n,i)=>n+x[i]),[0,0,0,0]);
function identityOracle(o,g){
 const id=identity(o);let sum=22,exact=0,matches=0;
 for(const [k,points] of [['call',[20,10,3]],['comfort',[16,9,4]],['need',[20,10,3]]]){
  const ov=o['i-'+k],gv=g['g-'+k];
  if(ov===gv){sum+=points[0];exact++;matches++;}
  else if(dot(V[k][ov],V[k][gv])>0){sum+=points[1];matches++;}
  else sum+=points[2];
 }
 const travel=V.trip[g['g-trip']],cos=dot(travel,id)/(norm(travel)*norm(id)||1);
 if(cos>=.35){sum+=16;matches++;if(cos>=.7)exact++;}
 else if(cos>-.2){sum+=10;matches++;}
 else sum+=5;
 if(exact===4)sum+=5;
 return {score:Math.min(99,sum),tones:[...Array(matches).fill('match'),...Array(4-matches).fill('diff')]};
}
let corpus=0,min=100,max=0;const sampled=[];
for(const o of OW){
 eq('identity vector '+o['i-call'],Object.values(identityFromAnswers(o)),identity(o));
 ok('complete identity '+o['i-call'],hasIdentity(o));
 for(const call of Object.keys(V.call))for(const comfort of Object.keys(V.comfort))for(const trip of Object.keys(V.trip))for(const need of Object.keys(V.need)){
  const g={'g-call':call,'g-comfort':comfort,'g-trip':trip,'g-need':need};
  const expected=identityOracle(o,g),actual=scoreCompatIdentity(o,g,'FixtureOwner');
  assert.equal(actual.score,expected.score);assert.deepEqual(actual.reasons.map(x=>x.tone),expected.tones);
  assert.equal(actual.reasons.length,4);assert.equal(actual.version,'identity');
  corpus++;min=Math.min(min,actual.score);max=Math.max(max,actual.score);
  if(corpus%127===0)sampled.push({o:o['i-call'],g,score:actual.score,tones:expected.tones});
 }
}
ok('768 literal scoring oracle cases exact points and reason tones',corpus===768,{min,max,sampled});
const perfect={'g-call':'go','g-comfort':'listen','g-trip':'wander','g-need':'people'};
const opposite={'g-call':'home','g-comfort':'fix','g-trip':'oversleep','g-need':'rest'};
eq('literal perfect identity score',scoreCompatIdentity(OW[0],perfect,'FixtureOwner').score,99);
eq('literal minimum identity score',scoreCompatIdentity(OW[0],opposite,'FixtureOwner').score,37);
const near={'g-call':'who','g-comfort':'food','g-trip':'stay','g-need':'rest'};
eq('near identity independent score',scoreCompatIdentity(OW[1],near,'FixtureOwner').score,identityOracle(OW[1],near).score);
let legacy={...OW[0]};delete legacy['i-group'];
ok('incomplete identity falls back',!hasIdentity(legacy));
// Independent legacy oracle with literal trait input, BigInt FNV-1a, numeric cosine.
const keys=['cozy','grand','cosmic','magic','urban','absurd','nature','deep'];
const ot={cozy:5,grand:2,cosmic:1,magic:2,urban:4,absurd:2,nature:3,deep:4};
const gLegacy={'g-call':'go','g-comfort':'listen','g-trip':'wander','g-need':'people'};
// go + listen + wander + people: cozy1 grand1 cosmic1 magic1 urban2 absurd1 nature3 deep2
const gt=[1,1,1,1,2,1,3,2],otv=keys.map(k=>ot[k]);
const fnv=s=>{let x=2166136261n;for(let i=0;i<s.length;i++)x=((x^BigInt(s.charCodeAt(i)))*16777619n)&0xffffffffn;return Number(x)};
function legacyOracle(ver,k){
 const count={1:7,2:10,3:8}[ver]??7,sim=dot(otv,gt)/(norm(otv)*norm(gt));
 const shared=otv.filter((n,i)=>n*7/count>=4&&gt[i]>=2).length*2;
 return Math.round(Math.min(99,Math.max(8,30+62*Math.pow(Math.max(0,sim),.85)+fnv(k+':score')%13-6+shared)));
}
let legacyCases=0;
for(const ver of [1,2,3,999])for(const key of ['fixture-key-1','fixture-key-2','fixture-key-3']){
 const expected=legacyOracle(ver,key);
 assert.equal(scoreCompat(ot,gLegacy,key,legacy,ver),expected);
 const o=compatFor({traits:ot,answers:legacy,calcVersion:ver,name:'FixtureOwner'},gLegacy,key);
 assert.equal(o.score,expected);assert.equal(o.version,'legacy');assert.equal(o.reasons.length,1);legacyCases++;
}
ok('legacy cosine version normalization and fixed jitter 12 independent cases',legacyCases===12);
const current={traits:ot,answers:OW[0],calcVersion:1,name:'FixtureOwner'};
eq('complete identity overrides old version',compatFor(current,perfect,'fixture-key').version,'identity');
eq('identity score independent of seed/key',compatFor(current,perfect,'first').score,compatFor(current,perfect,'other').score);

// Pure gift rule separate from compatibility. Literal points and contribution truth table.
let giftCases=0;
for(const orn of catalog.ornaments){
 const expected=orn.tags?.includes('rare')?3:orn.tier==='world'?2:1;
 assert.equal(ornamentPoints(orn),expected);
 for(const [rarity,bonus] of Object.entries({common:0,special:5,rare:15,legendary:40})){
  assert.equal(giftScore(orn,rarity),10+expected+bonus);giftCases++;
 }
}
ok('508 exact gift arithmetic cases',giftCases===508);
eq('pure rarity fixed roll boundaries, no HMAC', [0,.699999,.7,.899999,.9,.979999,.98,.999999].map(rarityFor),['common','common','special','special','rare','rare','legendary','legendary']);
let counted=0;
for(let mask=0;mask<16;mask++){
 const x={isOwner:!!(mask&1),guestAlreadyCounted:!!(mask&2),ipAllowed:!!(mask&4),flagged:!!(mask&8)};
 const c=contributionCounts(x);assert.equal(c,mask===4);if(c)counted++;
}
eq('all 16 contribution gate combinations only valid case counts',counted,1);

// App-owned generator, fixed seeds and original catalog. Visibility remains caller concern.
let genCases=0;
function expectedCompat(w,t){
 const a=w.compat?.trees?.[t.id],b=t.compat?.worlds?.[w.id];
 return a==='forbidden'||b==='forbidden'?'forbidden':a==='native'||b==='native'?'native':a==='allowed'||b==='allowed'?'allowed':'forbidden';
}
for(const o of OW)for(const seed of ['fixtureseed0001','fixtureseed0002','fixtureseed0003']){
 const a=generateUniverse(catalog,o,seed),b=generateUniverse(catalog,{...o},seed);
 assert.deepEqual(a,b);
 const t=byTree(a.treeId),w=byWorld(a.worldId);
 assert.notEqual(expectedCompat(w,t),'forbidden');assert.equal(a.ownerStar.zone,'topper');
 assert.deepEqual(a.effectIds,w.effects??[]);
 assert.ok(w.backgrounds?.some(x=>x.id===a.bgVariant)||a.bgVariant==='a');
 assert.equal(a.ownerStar.z,9999);genCases++;
}
ok('nine deterministic catalog generator cases',genCases===9);
const look=lookFor(catalog,'snow-village','classic-fir','layoutfixture0001');
const computed=scoreVisit(catalog,look,current,{answers:perfect,scoreKey:'fixture-score'});
eq('scoreVisit score exact identity',computed.score,99);
eq('scoreVisit reasons exact source score',computed.reasons,scoreCompatIdentity(OW[0],perfect,'FixtureOwner').reasons);
ok('scoreVisit deterministic copy',computed.resultLine===scoreVisit(catalog,look,current,{answers:perfect,scoreKey:'fixture-score'}).resultLine);
assert.throws(()=>lookFor(catalog,catalog.worlds.find(w=>catalog.trees.some(t=>expectedCompat(w,t)==='forbidden')).id,catalog.trees.find(t=>expectedCompat(catalog.worlds.find(w=>catalog.trees.some(t=>expectedCompat(w,t)==='forbidden')),t)==='forbidden').id,'fixtureseed'),/호환/);
checks.push('forbidden tree-world combination rejected');console.log('PASS forbidden tree-world combination rejected');

// Independent normalized geometry checks; neither engine footprint nor diagnose used.
function ownFoot(o,t,p){
 const height=p.w/o.aspect/(t.height/t.width),x=p.u-p.anchor.x*p.w,y=p.v-p.anchor.y*height;
 return [x,y,x+p.w,y+height];
}
function ownInside(t,box){
 const [x,y,x1,y1]=box;let hit=0;
 for(let i=0;i<7;i++)for(let j=0;j<7;j++){
  const u=x+(x1-x)*(i+.5)/7,v=y+(y1-y)*(j+.5)/7;
  if(u>=0&&u<1&&v>=0&&v<1&&t.mask.data[Math.floor(v*t.mask.rows)][Math.floor(u*t.mask.cols)]==='1')hit++;
 }
 return hit/49;
}
function overlap(a,b){
 const area=q=>(q[2]-q[0])*(q[3]-q[1]);
 return Math.max(0,Math.min(a[2],b[2])-Math.max(a[0],b[0]))*Math.max(0,Math.min(a[3],b[3])-Math.max(a[1],b[1]))/Math.min(area(a),area(b));
}
function geo(t,l,rows,m){
 const ids=new Map(rows.map(r=>[r.id,r]));
 const placed=[...m].filter(([,p])=>p!==null);
 const boxes=[ownFoot(byOrn('star'),t,l.ownerStar)];let minSide=Infinity,worst=1,maxOverlap=0;
 for(const [id,p] of placed){
  const o=byOrn(ids.get(id).ornamentId),box=ownFoot(o,t,p);
  assert.ok(Number.isFinite(p.u)&&Number.isFinite(p.v)&&p.w>0);
  assert.ok(['hang','ground'].includes(p.zone),'guest must not use topper');
  if(p.zone==='hang'){
   const f=ownInside(t,box);worst=Math.min(worst,f);
   assert.ok(f>=.62-1e-9,'mask sampled inside');
   assert.ok(box[0]>=-.06-1e-9&&box[2]<=1.06+1e-9);
   minSide=Math.min(minSide,p.w*Math.min(300,Math.round(375*t.aspect))*Math.max(1,1/o.aspect));
  }
  for(const q of boxes)maxOverlap=Math.max(maxOverlap,overlap(q,box));
  boxes.push(box);
 }
 return {placed:placed.length,overflow:m.size-placed.length,minSide,worst,maxOverlap};
}
const buildRows=(pool,n)=>Array.from({length:n},(_,i)=>({id:'v'+String(i).padStart(3,'0'),ornamentId:pool[i%pool.length].id,score:Math.max(37,99-Math.floor(i/3)),createdAt:1700000000000+i}));
const labs=[['snow-village','classic-fir'],['surreal-void','twig'],['deep-sea-city','coral']];
let narrow;
for(const [wid,tid] of labs){
 const t=byTree(tid),w=byWorld(wid),l=lookFor(catalog,wid,tid,'layoutfixture0001');
 const pool=availableOrnaments(catalog,w,t).filter(o=>o.id!=='star');
 const rows=buildRows(pool,tid==='twig'?500:130);
 const m=layoutVisits(catalog,l,rows),sorted=stable(m);
 eq(tid+' layout deterministic independent input order',sorted,stable(layoutVisits(catalog,l,[...rows].reverse())));
 eq(tid+' map covers all IDs',m.size,rows.length);
 ok(tid+' candidate cap outside first 120 is overflow',rows.slice(120).every(x=>m.get(x.id)===null));
 const g=geo(t,l,rows,m);
 ok(tid+' independent geometry overlap <=25%',g.maxOverlap<=.25,g);
 ok(tid+' independent long-side minimum observed >=17.5px',g.minSide>=17.5,g);
 ok(tid+' actual finite placement plus overflow',g.placed>0&&g.overflow>0,g);
 cases[tid+' layout hash']=hash(sorted);
 if(tid==='twig')narrow={t,l,rows,m,pool};
}
const ties=[{id:'z',ornamentId:'star',score:80,createdAt:2},{id:'b',ornamentId:'star',score:80,createdAt:1},{id:'a',ornamentId:'star',score:80,createdAt:1},{id:'low',ornamentId:'star',score:79,createdAt:0},{id:'high',ornamentId:'star',score:99,createdAt:9}];
eq('layout rank ties by score then time then ID',compatOrder(ties).map(x=>x.id),['high','a','b','z','low']);
const withUnknown=layoutVisits(catalog,look,[{id:'unknown',ornamentId:'fixture-unknown',score:99,createdAt:1}]);
eq('unknown stored ornament represented as null',withUnknown.get('unknown'),null);
const dups=layoutVisits(catalog,look,[{id:'dup',ornamentId:'star',score:99,createdAt:1},{id:'dup',ornamentId:'star',score:80,createdAt:2}]);
eq('duplicate ID collapses in Map, source requires unique DB ID',dups.size,1);

// Exact source caller pattern of visible-only refresh, not SQL execution.
// Private-message flag does not change placement, gift count includes visible,
// gift total excludes hidden and uncounted. Removed row is absent; hidden row
// maps back to null via source layout.get(id) ?? null.
const {t,l,rows,m,pool}=narrow;
const placedIds=[...m].filter(([,p])=>p).map(([id])=>id);
const hideId=placedIds[0];const hideRows=rows.map(r=>({...r,status:r.id===hideId?'hidden':'visible',messagePrivate:r.id===placedIds[1]}));
const visible=hideRows.filter(r=>r.status==='visible');
const hideLayout=layoutVisits(catalog,l,visible);
eq('hidden row removed from layout inputs map',hideLayout.has(hideId),false);
eq('hidden stored placement clears via source lookup',hideLayout.get(hideId)??null,null);
ok('private visible message still participates in layout',hideLayout.has(placedIds[1]));
const newly=[...hideLayout].filter(([id,p])=>p&&!m.get(id)).map(([id])=>id);
ok('hide frees slot for previously overflowed visible ornament',newly.length>0,{count:newly.length,ids:newly.slice(0,10)});
const restored=layoutVisits(catalog,l,hideRows.map(r=>({...r,status:'visible'})));
eq('restore reproduces exact original layout',stable(restored),stable(m));
const deleted=layoutVisits(catalog,l,rows.filter(r=>r.id!==hideId));
eq('delete removes map entry',deleted.has(hideId),false);
eq('delete and hidden identical visible input yields exact layout',stable(deleted),stable(hideLayout));
const accounting=[
 {status:'visible',counted:true,gift_score:11,messagePrivate:false},
 {status:'visible',counted:false,gift_score:52,messagePrivate:true},
 {status:'hidden',counted:true,gift_score:17,messagePrivate:false},
 {status:'visible',counted:true,gift_score:28,messagePrivate:true}
];
function expectedRefresh(rows){const v=rows.filter(x=>x.status==='visible');return [v.length,v.reduce((s,x)=>s+(x.counted?x.gift_score:0),0)]}
eq('source visible count and counted gift sum model',expectedRefresh(accounting),[3,39]);
eq('source hide and recompute gift model',expectedRefresh(accounting.map((r,i)=>i===0?{...r,status:'hidden'}:r)),[2,28]);
eq('source delete and recompute gift model',expectedRefresh(accounting.filter((r,i)=>i!==3)),[2,11]);
const scene=sceneState(catalog,l,rows.map(r=>({...r,placement:m.get(r.id)})));
eq('scene includes star and exactly placed subset',scene.placed.length,1+placedIds.length);
eq('scene first fixed reserved star',scene.placed[0].id,'owner-star');
const existing=rows.filter(r=>m.get(r.id)).slice(0,4).map(r=>({...r,placement:m.get(r.id)}));
const before=JSON.stringify(existing);const one=planVisit(catalog,l,current,existing,{id:'new-fixture',ornamentId:pool[0].id,answers:perfect,scoreKey:'fixture-score'});
eq('incremental planning score matches scoreVisit',one.score,99);
eq('incremental planning does not mutate fixed previous placements',JSON.stringify(existing),before);
eq('incremental planning deterministic',one,planVisit(catalog,l,current,existing,{id:'new-fixture',ornamentId:pool[0].id,answers:perfect,scoreKey:'fixture-score'}));

// Execute exact lexical pure projection body from repo.ts without loading server/DB.
// Original source lines 21-22 and 34-42; original source unchanged; wrapper only
// injects the pinned already-imported isRarity/MESSAGE_PREVIEW dependencies.
const src=fs.readFileSync(path.join(here,'original/src/server/repo.ts'),'utf8').split('\n');
const lexical=src.slice(20,22).join('\n')+'\n'+src.slice(33,42).join('\n');
assert.ok(lexical.includes('const publicVisit ='));assert.ok(lexical.includes('const iso ='));
const js=stripTypeScriptTypes(lexical,{mode:'strip'});
const publicVisit=new Function('isRarity','MESSAGE_PREVIEW',js+'\nreturn publicVisit;')(isRarity,MESSAGE_PREVIEW);
const text='🧊'.repeat(90)+'fixture-private-suffix';
const v={id:'fixture-v',guest_name:'FixtureGuest',ornament_id:'star',score:99,message:text,message_private:true,result_line:'FixtureResult',placement:null,created_at:'2026-01-01T00:00:00Z',gift_score:17,rarity:'rare',guest_hash:'fixture-secret-hash',ticket_nonce:'fixture-secret-nonce',answers:{private:'fixture-secret-answer'},reasons:[{text:'fixture-secret-reason'}]};
const pub=publicVisit(v,false,false),self=publicVisit(v,true,true),preview=publicVisit({...v,message_private:false},false,false);
eq('private message blank and zero length publicly',[pub.message,pub.messageLength,pub.messagePrivate],['',0,true]);
eq('owner self private message full and Unicode length',[self.message,self.messageLength],[text,[...text].length]);
eq('public preview 80 Unicode code points',[preview.message,preview.messageLength],['🧊'.repeat(80),[...text].length]);
eq('exact public projection excludes source secret fields',Object.keys(pub).sort(),['id','guestName','ornamentId','score','message','messageLength','messagePrivate','resultLine','placement','createdAt','giftScore','rarity'].sort());
ok('projected public row has no secret markers',!JSON.stringify(pub).includes('fixture-secret'));
eq('unknown historical rarity fallback',publicVisit({...v,rarity:'fixture-invalid'},true,false).rarity,'common');
cases['public projection exact lexical slice SHA256']=crypto.createHash('sha256').update(lexical).digest('hex');
fs.writeFileSync(path.join(here,'checks.json'),JSON.stringify({count:checks.length,checks,cases,identityOracleCases:corpus,legacyOracleCases:legacyCases,giftOracleCases:giftCases},null,2));
console.log('SUMMARY',checks.length+'/'+checks.length,'assertion groups; 768 identity + 12 legacy + 508 gift + 16 contribution vectors separately enumerated');
