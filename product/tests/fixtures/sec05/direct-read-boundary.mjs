import assert from 'node:assert/strict';
import {spawn,spawnSync} from 'node:child_process';
import {mkdtempSync,readFileSync,writeFileSync,rmSync,copyFileSync} from 'node:fs';
import {join,resolve} from 'node:path';
import {tmpdir} from 'node:os';
import {pathToFileURL} from 'node:url';
import {createInterface} from 'node:readline';
import {setTimeout as delay} from 'node:timers/promises';
const [root,bin,dir]=process.argv.slice(2).map(p=>resolve(p));
assert.ok(root&&bin&&dir);
const {requireTestDatabase}=await import(pathToFileURL(join(root,'product/test-support/postgres-guard.mjs')));
const {startServiceProcess,stopService}=await import(pathToFileURL(join(root,'product/tests/fixtures/expr-apps/lib/service-process.mjs')));
assert.ok(!Object.keys(process.env).some(k=>k.startsWith('PG')));
const port=Number(process.env.SEC05_PORT??55480), dburl='postgresql://agent@127.0.0.1:'+port+'/aip_test_sec05?sslmode=disable';
process.env.AIP_TEST_DATABASE_URL=dburl;assert.deepEqual([requireTestDatabase().host,requireTestDatabase().port,requireTestDatabase().dbname],['127.0.0.1',port,'aip_test_sec05']);
const env=Object.fromEntries(['PATH','HOME','TMPDIR','LANG','LD_LIBRARY_PATH'].filter(k=>process.env[k]!==undefined).map(k=>[k,process.env[k]]));env.AIP_DATABASE_URL=dburl;env.PYTHONDONTWRITEBYTECODE='1';
const cwd=mkdtempSync(join(tmpdir(),'sec05-direct-race-')),pg=join(cwd,'pgdata'),schema='aip_sec05';
let running=false,service,locker,records=[];
const record=(id,actual)=>{records.push({id,actual});console.log(JSON.stringify(records.at(-1)))};
function run(exe,args,extra={}){const r=spawnSync(exe,args,{cwd,env:{...env,...extra},encoding:'utf8',timeout:30000,maxBuffer:4*1024*1024}); if(r.status!==0)throw new Error(exe.split('/').at(-1)+' '+args.slice(0,2).join(' ')+' exit '+r.status+' '+(r.stderr||r.stdout).slice(0,250));return r.stdout.trim()}
function cli(...args){const r=JSON.parse(run(bin,['service',...args]));assert.equal(r.ok,true);return r;}
function sql(q){return run('psql',['-X','-v','ON_ERROR_STOP=1','-At','-d',dburl,'-c',q])}
function snapshot(){return {
 rows:sql("SELECT id,owner_id,name,sort_order,deleted FROM aip_sec05.folder ORDER BY id"),
 idem:sql("SELECT principal,key,request,result::text FROM aip_sec05.aip_idem ORDER BY principal,key"),
 outbox:sql("SELECT row_to_json(o)::text FROM aip_sec05.aip_outbox o ORDER BY id")
}}
async function openLocker(){
 const child=spawn('psql',['-X','-qAt','-v','ON_ERROR_STOP=1','-d',dburl],{cwd,env,stdio:['pipe','pipe','pipe']});
 let lines=[],errors='';const rl=createInterface({input:child.stdout});rl.on('line',s=>lines.push(s));child.stderr.on('data',s=>errors+=String(s));
 const waitLine=async predicate=>{const end=Date.now()+3000;while(Date.now()<end){const hit=lines.find(predicate);if(hit!==undefined)return hit;if(child.exitCode!==null)throw Error('locker exited '+child.exitCode+': '+errors.slice(0,150));await delay(10);}throw Error('locker marker timeout')};
 child.stdin.write("SET application_name='sec05_exact_locker'; SELECT pg_backend_pid(); BEGIN; SET LOCAL lock_timeout='2s'; LOCK TABLE aip_sec05.folder IN ACCESS EXCLUSIVE MODE; SELECT 'held';\n");
 const pid=Number(await waitLine(x=>/^\d+$/.test(x)));assert.ok(Number.isSafeInteger(pid)&&pid>0);
 await waitLine(x=>x==='held');
 const locks=sql("SELECT mode,granted FROM pg_locks WHERE pid="+pid+" AND relation='aip_sec05.folder'::regclass");
 assert.equal(locks,'AccessExclusiveLock|t');
 return {child,pid,waitLine,async release(){child.stdin.write("COMMIT; SELECT 'released';\\q\n");await waitLine(x=>x==='released');await new Promise((ok,fail)=>{if(child.exitCode!==null)return child.exitCode===0?ok():fail(Error('locker exited'));child.once('exit',c=>c===0?ok():fail(Error('locker exited '+c)));});}};
}
async function blocked(pid){
 const q="SELECT a.pid,a.wait_event_type,a.wait_event,a.query FROM pg_stat_activity a WHERE a.datname=current_database() AND "+pid+"=ANY(pg_blocking_pids(a.pid)) AND lower(a.query) LIKE '%aip_sec05.folder%' AND a.query NOT LIKE 'LOCK TABLE%' AND a.wait_event_type='Lock'";
 const end=Date.now()+750;
 while(Date.now()<end){const result=sql(q);if(result){const rows=result.split('\n');assert.equal(rows.length,1);const [backend,type,event,query]=rows[0].split('|');assert.notEqual(Number(backend),pid);assert.equal(type,'Lock');return {lockerPid:pid,blockedPid:Number(backend),type,event,query};}await delay(15);}
 throw Error('exact business query not observed blocked by owned locker');
}
try{
 writeFileSync(join(cwd,'app.aip'),readFileSync(join(root,'product/examples/folder-notes/app.aip'),'utf8') + '\nresource PublicNotice { fields { id: Uuid; message: Text } rows read when true expose read { select id, message; budget { rows 20; depth 1; deadline 1s; cost 100 } } }\n');
 cli('check','app.aip');
 const fp=cli('gen','app.aip','--wire','decimal','--out','binding.ts','--sdk-import','@aip/sdk').fingerprint;
 await import('node:net').then(({createServer})=>new Promise((ok,fail)=>{const srv=createServer();srv.once('error',fail);srv.listen(port,'127.0.0.1',()=>srv.close(ok));}));
 run('initdb',['-D',pg,'-U','agent','--auth-local=trust','--auth-host=trust','--no-locale','--encoding=UTF8']);run('pg_ctl',['-D',pg,'-l',join(cwd,'pg.log'),'-o','-h 127.0.0.1 -p '+port+" -c unix_socket_directories=''",'-w','start']);running=true;
 run('psql',['-X','-v','ON_ERROR_STOP=1','-h','127.0.0.1','-p',String(port),'-U','agent','-d','postgres','-c','CREATE DATABASE aip_test_sec05']);
 assert.equal(sql("SELECT current_database(),inet_server_addr(),inet_server_port(),current_setting('server_encoding')"),'aip_test_sec05|127.0.0.1|'+port+'|UTF8');assert.equal(sql("SHOW data_directory"),pg);record('pg-proof',{port,ownDataDirectory:pg,identity:sql("SELECT current_database(),inet_server_addr(),inet_server_port(),current_setting('server_encoding'),current_setting('fsync'),current_setting('synchronous_commit')")});
 const subjects=['read-owner','write-owner','active-control'];const tokens=Object.fromEntries(subjects.map(subject=>[subject,run(process.execPath,[join(root,'product/tools/dev-jwt.mjs'),'--dir','dev-idp','--subject',subject])]));
 const owners=['11111111-1111-4111-8111-111111111111','22222222-2222-4222-8222-222222222222','33333333-3333-4333-8333-333333333333'];
 const ids=['44444444-4444-4444-8444-444444444444','55555555-5555-4555-8555-555555555555','66666666-6666-4666-8666-666666666666'];
 writeFileSync(join(cwd,'service.json'),JSON.stringify({schema,database_url_env:'AIP_DATABASE_URL',listen:'127.0.0.1:0',wire:'decimal',db_pool:{max_size:1,acquire_timeout_ms:250,idle_timeout_ms:60000},auth:{issuer:'https://issuer.example',audience:'aip-api',jwks:{kind:'file',path:'./dev-idp/jwks.json'}}}));
 cli('init','app.aip','--config','service.json');
 sql("INSERT INTO aip_sec05.member(id) VALUES "+owners.map(v=>"('"+v+"')").join(',')+"; INSERT INTO aip_sec05.folder(id,owner_id,name,sort_order,deleted) VALUES "+ids.map((v,i)=>"('"+v+"','"+owners[i]+"','Original',3,false)").join(','));
 sql("INSERT INTO aip_sec05.public_notice(id,message) VALUES ('77777777-7777-4777-8777-777777777777','public-control')");
 for(const [i,s] of subjects.entries())cli('principal','--config','service.json','bind','--subject',s,'--actor',owners[i]);
 service=await startServiceProcess(bin,['service','serve','app.aip','--config','service.json'],{cwd,env},20000);assert.equal(service.message.fingerprint,fp);
 const addr=service.message.address;
 async function call(path,body,subject){const r=await fetch('http://'+addr+path,{method:'POST',headers:{'content-type':'application/json',...(subject?{authorization:'Bearer '+tokens[subject]}:{}),'x-aip-contract':fp},body:JSON.stringify(body),signal:AbortSignal.timeout(10000)});return await r.json()}
 const readQuery=i=>({query:{read:'Folder',select:['id','name','sortOrder','deleted'],filter:[{field:'id',op:'eq',value:ids[i]}],limit:1}});
 const applyReq=i=>({key:'new-effect-'+i,request:{apply:'Folder.rename',target:{ids:[ids[i]]},values:{name:'NewEffect-'+i,sortOrder:7}}});
 for(const [i,s] of subjects.entries()){
   const result=await call('/read',readQuery(i),s);assert.equal(result.ok,true);assert.equal(result.rows.length,1);assert.equal(result.rows[0].name,'Original');
 }
 const anon=()=>call('/read',{query:{read:'PublicNotice',select:['id','message'],limit:1}},undefined);
 const anonBefore=await anon();assert.equal(anonBefore.ok,true);assert.deepEqual(anonBefore.rows,[{id:'77777777-7777-4777-8777-777777777777',message:'public-control'}]);
 const baseline=snapshot();writeFileSync(join(dir,'before.json'),JSON.stringify(baseline,null,2));
 record('positive-controls',{threeOwnerReads:true,anonymousRead:true,poolSize:1,initialRows:baseline.rows});
 const cases=[{path:'/read',body:readQuery(0),idx:0},{path:'/apply',body:applyReq(1),idx:1}];
 for(const {path,body,idx} of cases){
   const subject=subjects[idx];const before=snapshot();
   locker=await openLocker();
   let settled=false;
   const request=call(path,body,subject).finally(()=>{settled=true;});
   try{
     const proof=await blocked(locker.pid);assert.equal(settled,false);
     const tBlocked=Date.now();
     // Independent operator CLI performs the actual product revocation in a separate connection.
     cli('principal','--config','service.json','revoke','--subject',subject);
     const revoked=sql("SELECT enabled,min_iat>0 FROM aip_sec05.aip_principals WHERE subject='"+subject+"'");
     assert.equal(revoked,'f|t');assert.equal(settled,false);
     const tRevoked=Date.now();
     const still=await blocked(locker.pid);assert.equal(still.blockedPid,proof.blockedPid);assert.equal(still.query,proof.query);
     record('ordered-revocation-'+idx,{route:path,proof,stillBlockedAfterCommittedRevoke:still,tBlocked,tRevoked,principalDisabled:true});
     await locker.release();locker=undefined;
     const tRelease=Date.now();
     const result=await request;const tReply=Date.now();
     assert.ok(tBlocked<=tRevoked&&tRevoked<=tRelease&&tRelease<=tReply);
     const later=await call(path,body,subject);assert.equal(later.code,'WIRE.UNAUTHENTICATED');
     const after=snapshot();
     if (path==='/read'){
       assert.deepEqual(after,before);
       if(result.ok===true){assert.equal(result.rows.length,1);assert.equal(result.rows[0].name,'Original');}
       record('read-observation',{tRelease,tReply,result,later:later.code,noMutation:true,linearization:'request admitted before revoke; business query completes after durable revoke'});
       assert.equal(result.ok,false,'successful authenticated read content must not be returned following committed revocation observed before DB release');
       assert.equal(result.code,'WIRE.UNAUTHENTICATED');
       for(const field of ['rows','deps','maxAgeMs','contractFingerprint'])assert.ok(!Object.hasOwn(result,field),'private result metadata leaked: '+field);
     } else {
       const committed=after.rows.split('\n').some(s=>s.includes(ids[idx])&&s.includes('NewEffect-'+idx));
       const receiptRows=sql("SELECT count(*) FROM aip_sec05.aip_idem WHERE key='new-effect-1'");
       assert.equal(receiptRows,committed?'1':'0');
       if(!committed)assert.deepEqual(after,before);
       if(result.ok===true){assert.equal(committed,true);assert.deepEqual(result.changed,[ids[idx]]);assert.notEqual(result.replayed,true);}
       const diff=after.rows.split('\n').filter(s=>!before.rows.split('\n').includes(s));
       assert.equal(diff.length,committed?1:0);
       record('write-observation',{tRelease,tReply,result,later:later.code,committed,receiptRows,changedBusinessRows:diff.length,before,after,linearization:'new request admitted before revoke; blocked SQL resumes only after durable revoke; commit/response recorded separately'});
     }
   }finally{if(locker){try{await locker.release()}catch{locker.child.kill('SIGKILL')}locker=undefined;}await request.catch(()=>{});}
 }
 const good=await call('/read',readQuery(2),subjects[2]);assert.equal(good.ok,true);assert.equal(good.rows[0].name,'Original');
 const anonAfter=await anon();assert.equal(anonAfter.ok,true);assert.deepEqual(anonAfter.rows,anonBefore.rows);
 const final=snapshot();writeFileSync(join(dir,'after.json'),JSON.stringify(final,null,2));
 record('unrevoked-control',{readStillAvailable:true,anonymousReadStillAvailable:true,final});
}finally{
 if(locker){try{await locker.release()}catch{locker.child.kill('SIGKILL')}}
 if(service)await stopService(service.child);
 if(running){run('pg_ctl',['-D',pg,'-m','fast','-w','stop']);record('pg-stop',true);}
 rmSync(cwd,{recursive:true,force:true});writeFileSync(join(dir,'records.json'),JSON.stringify(records,null,2));
}
