import assert from 'node:assert/strict';
import {test} from 'node:test';
import {createHash, generateKeyPairSync, sign, randomUUID} from 'node:crypto';
import {mkdtempSync, readFileSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join, resolve} from 'node:path';
import {once} from 'node:events';
import {createInterface} from 'node:readline';
import {pathToFileURL} from 'node:url';
import {spawn, spawnSync} from 'node:child_process';
import {assertNativeMetadataDsnPair} from './native-delete-metadata-dsn.mjs';
import {stopOwnedProcess} from './mail-fixture.mjs';
import {connect} from '../../../product/sdk/index.ts';
import {GROUPS_SQL, USERS_SQL, binary, dbUrl, definition, root, seedNativePostOrders} from './harness.mjs';

const topicId = '00000000-0000-4000-8000-000000000101';
const firstPostId = '00000000-0000-4000-8000-000000000201';
const replyPostId = '00000000-0000-4000-8000-000000000202';

const databaseDsn = process.env.AIP_TEST_DATABASE_URL;
const flaskbbDsn = process.env.AIP_FLASKBB_TEST_DATABASE_URL;
const adminDsn = process.env.AIP_TEST_ADMIN_URL;
assertNativeMetadataDsnPair({databaseDsn, flaskbbDsn, adminDsn});

const b64 = value => Buffer.from(JSON.stringify(value)).toString('base64url');

async function startNativeFixture() {
  const temp = mkdtempSync(join(tmpdir(), 'aip-flaskbb-native-delete-metadata-'));
  const schema = `aip_flaskbb_${randomUUID().replaceAll('-', '').slice(0, 10)}`;
  const env = {...process.env, AIP_FLASKBB_DATABASE: dbUrl};
  const run = (command, args, options = {}) => {
    const result = spawnSync(command, args, {cwd: root, env, encoding: 'utf8', timeout: 30000, maxBuffer: 4 << 20, ...options});
    if (result.status !== 0) throw new Error(`${command} ${args.join(' ')}\n${result.stdout}\n${result.stderr}`);
    return result.stdout.trim();
  };
  const sql = statement => run('psql', ['-X','-v','ON_ERROR_STOP=1','-At','-d',dbUrl,'-c',statement]);
  const config = join(temp,'service.json');
  const jwksPath = join(temp,'jwks.json');
  const bindingPath = join(temp,'binding.ts');
  let server;
  const stop = async () => {
    const processStop = await stopOwnedProcess(server);
    const infra = `aip_infra_${createHash('sha256').update(schema).digest('hex').slice(0,52)}`;
    try { sql(`DROP SCHEMA IF EXISTS "${schema}" CASCADE; DROP SCHEMA IF EXISTS "${infra}" CASCADE;`); }
    finally { rmSync(temp,{recursive:true,force:true}); }
    return {pid:server?.pid ?? null,processStop:processStop ?? null,exited:!server || server.exitCode!==null || server.signalCode!==null,tempRemoved:true};
  };
  try {
    const {publicKey,privateKey}=generateKeyPairSync('rsa',{modulusLength:2048});
    const jwk={...publicKey.export({format:'jwk'}),kid:'flaskbb-fixture',alg:'RS256',use:'sig',key_ops:['verify']};
    writeFileSync(jwksPath,JSON.stringify({keys:[jwk]}));
    writeFileSync(config,JSON.stringify({
      schema,database_url_env:'AIP_FLASKBB_DATABASE',migrate_database_url_env:'AIP_FLASKBB_DATABASE',
      listen:'127.0.0.1:0',wire:'decimal',allowed_origins:['http://127.0.0.1:58080'],
      auth:{issuer:'https://flaskbb.test',audience:'aip-flaskbb',jwks:{kind:'file',path:jwksPath}},
    }));
    const init=JSON.parse(run(binary,['service','init',definition,'--config',config]));
    if(!init.ok) throw new Error(`service init: ${JSON.stringify(init)}`);
    const q=`"${schema}"`;
    sql(GROUPS_SQL(schema));
    sql(USERS_SQL(schema));
    sql(`INSERT INTO ${q}.category(id,title,description,position) VALUES(1,'General','fixture',1);
      INSERT INTO ${q}.forum(id,category_id,title,description,position,locked,show_moderators) VALUES(1,1,'Forum','fixture',1,false,false);
      INSERT INTO ${q}.forum_group_access(id,forum_id,group_id) VALUES(1,1,2),(2,1,3);
      INSERT INTO ${q}.topic(id,forum_id,title,user_id,username,date_created,last_updated,locked,important,views,published,deleted,hidden)
        VALUES('${topicId}',1,'Metadata topic',2,'member-alice','2025-01-01T12:00:00Z','2025-01-02T12:00:00Z',false,false,0,true,false,false);
      INSERT INTO ${q}.post(id,topic_id,forum_id,user_id,username,content,date_created,hidden,published,version,deleted)
        VALUES('${firstPostId}','${topicId}',1,2,'member-alice','first','2025-01-01T12:00:00Z',false,true,0,false),
          ('${replyPostId}','${topicId}',1,2,'member-alice','reply','2025-01-02T12:00:00Z',false,true,0,false);
      INSERT INTO ${q}.topic_first_post(topic_id,post_id) VALUES('${topicId}','${firstPostId}');
      UPDATE ${q}.topic SET last_post_id='${replyPostId}' WHERE id='${topicId}';
      UPDATE ${q}.forum SET last_post_id='${replyPostId}',last_post_user_id=2,last_post_title='Metadata topic',
        last_post_username='member-alice',last_post_created='2025-01-02T12:00:00Z' WHERE id=1;`);
    seedNativePostOrders(sql,q,[firstPostId,replyPostId]);
    for(const [subject,actor] of Object.entries({alice:2,carol:6})) run(binary,['service','principal','--config',config,'bind','--subject',subject,'--actor',String(actor)]);
    run(binary,['service','gen',definition,'--out',bindingPath]);
    const bindingSource=readFileSync(bindingPath,'utf8');
    const section=name=>JSON.parse(bindingSource.match(new RegExp(`export const ${name} = (.*) as const;`))[1]);
    const idWireMetadata = bindingSource.match(/export const idWire = "([^"]+)";/)?.[1];
    if (idWireMetadata !== undefined) assert.equal(idWireMetadata, 'decimal-string-v13');
    const contract={
      fingerprint:bindingSource.match(/export const contractFingerprint = "([0-9a-f]+)"/)[1],
      idWire:idWireMetadata ?? 'decimal-string-v13',
      identityKinds:JSON.parse(bindingSource.match(/identityKinds: (.*), fingerprint:/)[1]),
      extensions:section('extensionDescriptors'),
      readDescriptors:section('readDescriptors'),
      operations:section('operationDescriptors'),
    };
    server=spawn(binary,['service','serve',definition,'--config',config],{cwd:temp,env,stdio:['ignore','pipe','pipe']});
    server.unref();
    let stderr='';
    server.stderr.on('data',data=>{stderr+=data;});
    const lines=createInterface({input:server.stdout});
    const started=await Promise.race([
      once(lines,'line').then(([line])=>JSON.parse(line)),
      once(server,'exit').then(([code])=>{throw new Error(`serve exit ${code}: ${stderr}`);}),
      new Promise((_,reject)=>setTimeout(()=>reject(new Error(`serve timeout: ${stderr}`)),20000).unref()),
    ]);
    if(!started.ok) throw new Error(`serve: ${JSON.stringify(started)}`);
    lines.close();
    server.stdout.destroy();
    server.stderr.destroy();
    const token=subject=>{
      const now=Math.floor(Date.now()/1000);
      const unsigned=`${b64({alg:'RS256',typ:'at+jwt',kid:jwk.kid})}.${b64({iss:'https://flaskbb.test',aud:'aip-flaskbb',sub:subject,iat:now,nbf:now,exp:now+600})}`;
      return `${unsigned}.${sign('RSA-SHA256',Buffer.from(unsigned),privateKey).toString('base64url')}`;
    };
    const client=subject=>connect(`http://${started.address}`,token(subject),contract);
    return {schema,q,sql,run,client,contract,idWireMetadata,config,temp,stop,address:started.address};
  } catch(error) {
    await stop();
    throw error;
  }
}

test('official deletePostTarget operation returns exact metadata, denies without change, then bundle delete recomputes projections', {timeout:90000}, async () => {
  const fx = await startNativeFixture();
  const {q, sql} = fx;
  const audit = target => JSON.parse(fx.run(binary, ['service','audit','--config',fx.config,'list','--resource','Post','--target-id',target]));
  const snapshot = () => sql(`SELECT jsonb_build_object(
    'posts',(SELECT jsonb_agg(to_jsonb(p) ORDER BY p.id) FROM ${q}.post p),
    'post_order',(SELECT jsonb_agg(to_jsonb(o) ORDER BY o.id) FROM ${q}.post_order o),
    'first_post',(SELECT jsonb_agg(to_jsonb(f) ORDER BY f.id) FROM ${q}.topic_first_post f),
    'topic',(SELECT to_jsonb(t) FROM ${q}.topic t WHERE t.id='${topicId}'),
    'forum',(SELECT jsonb_build_array(f.last_post_id,f.last_post_user_id,f.last_post_title,f.last_post_username,f.last_post_created) FROM ${q}.forum f WHERE f.id=1))::text`);
  const topicProjection = () => sql(`SELECT jsonb_build_array(last_post_id,last_updated)::text FROM ${q}.topic WHERE id='${topicId}'`);
  const forumProjection = () => sql(`SELECT jsonb_build_array(last_post_id,last_post_user_id,last_post_title,last_post_username,last_post_created)::text FROM ${q}.forum WHERE id=1`);

  try {
    const contract = fx.contract;
    const descriptor = contract.operations.deletePostTarget;
    assert.deepEqual(descriptor.input.postId, {type:'Uuid', nullable:false});
    assert.deepEqual(descriptor.output.topicId, {type:'Uuid', nullable:false});
    assert.deepEqual(descriptor.output.firstPost, {type:'Bool', nullable:false});
    assert.deepEqual(descriptor.output.forumId, {type:'Id', nullable:true});

    const alice = fx.client('alice');
    const firstMetadata = await alice.operation('deletePostTarget', {postId:firstPostId});
    assert.deepEqual(firstMetadata, {topicId, firstPost:true, forumId:'1'});
    const replyMetadata = await alice.operation('deletePostTarget', {postId:replyPostId});
    assert.deepEqual(replyMetadata, {topicId, firstPost:false, forumId:null});

    const carol = fx.client('carol');
    const deniedState = snapshot();
    const deniedAudit = audit(replyPostId);
    const deniedError = await carol.operation('deletePostTarget', {postId:replyPostId}).then(
      () => assert.fail('unauthorized deletePostTarget unexpectedly succeeded'), error => error,
    );
    assert.equal(deniedError.code, 'WIRE.ACCESS_DENIED');
    const deniedRowsAndProjectionUnchanged = snapshot() === deniedState;
    const deniedAuditUnchanged = JSON.stringify(audit(replyPostId)) === JSON.stringify(deniedAudit);
    assert.equal(deniedRowsAndProjectionUnchanged, true, 'ACCESS_DENIED must preserve every seeded row and projection');
    assert.deepEqual(audit(replyPostId), deniedAudit, 'ACCESS_DENIED must not change the audit snapshot');

    const result = await alice.bundle({atomic:[{apply:'Post.delete',target:{ids:[replyPostId]}}]}, {key:'native-delete-metadata-reply'});
    assert.equal(result.ok, true, JSON.stringify(result));
    assert.equal(sql(`SELECT count(*) FROM ${q}.post WHERE id='${replyPostId}'`), '0');
    assert.equal(sql(`SELECT count(*) FROM ${q}.post_order WHERE post_id='${replyPostId}'`), '0');
    assert.equal(sql(`SELECT post_id::text FROM ${q}.post_order WHERE post_id='${firstPostId}'`), firstPostId);
    assert.deepEqual(JSON.parse(topicProjection()), [firstPostId, '2025-01-01T12:00:00+00:00']);
    assert.deepEqual(JSON.parse(forumProjection()), [firstPostId,2,'Metadata topic','member-alice','2025-01-01T12:00:00+00:00']);
    const deletionAudit = audit(replyPostId);
    assert.deepEqual([deletionAudit.audit[0].transition, deletionAudit.audit[0].after], ['delete', null]);
    console.log('NATIVE_DELETE_METADATA_ASSERTIONS '+JSON.stringify({
      sdkDescriptor:{generatedIdWireMetadata:fx.idWireMetadata ?? null,postId:descriptor.input.postId,topicId:descriptor.output.topicId,forumId:descriptor.output.forumId},
      firstPost:firstMetadata,
      reply:replyMetadata,
      denied:{code:deniedError.code,rowProjectionSnapshotUnchanged:deniedRowsAndProjectionUnchanged,auditSnapshotUnchanged:deniedAuditUnchanged},
      delete:{bundleOk:result.ok,replyRows:sql(`SELECT count(*) FROM ${q}.post WHERE id='${replyPostId}'`),deletedPostOrderRows:sql(`SELECT count(*) FROM ${q}.post_order WHERE post_id='${replyPostId}'`),remainingPostOrderRows:sql(`SELECT count(*) FROM ${q}.post_order WHERE post_id='${firstPostId}'`),topic:JSON.parse(topicProjection()),forum:JSON.parse(forumProjection()),audit:[deletionAudit.audit[0].transition,deletionAudit.audit[0].after]},
    }));
  } finally {
    console.log('NATIVE_DELETE_METADATA_CLEANUP '+JSON.stringify(await fx.stop()));
  }
});
