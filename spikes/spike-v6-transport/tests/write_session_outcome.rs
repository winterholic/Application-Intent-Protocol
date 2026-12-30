use serde_json::json;
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{connect_owned_with_url, id_wire::IdWire, sqlgen};
use spike_v5_sdk::contract_module_with_all_extensions;
use spike_v6_transport::{
    idempotency_ddl,
    server::{listen_with_prototype_launch, ReadExtensions, ServerOptions, WorkerIsolation, WorkerLang, WorkerLaunchConfig},
};
use std::{
    fs,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[tokio::test]
async fn session_expiry_before_commit_rolls_back_but_confirmed_commit_outcome_survives_expiry() {
    let unique = format!("{}_{}", std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos());
    let path = std::env::temp_dir().join(format!("aip-write-session-{unique}"));
    fs::create_dir(&path).unwrap();
    fs::write(path.join("package.json"), "{\"type\":\"module\",\"private\":true}").unwrap();
    let mut facts = load_str(include_str!("fixtures/write-extension.aip"), Form::A).unwrap().execution;
    facts["resources"]["Event"]["extensions"]["run"]["deadlineMs"] = json!(4500);
    let schema = format!("aip_write_session_{unique}");
    sqlgen::set_schema(&schema);
    let db = connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    let ddl = sqlgen::create_ddl(&facts).unwrap();
    db.batch_execute(&ddl[0]).await.expect("fresh owned schema");
    let mut failures = vec![];
    let result: Result<(), tokio_postgres::Error> = async {
        for statement in &ddl[1..] {
            db.batch_execute(statement).await?;
        }
        db.batch_execute(&idempotency_ddl()).await?;
        db.batch_execute(&format!(
            "INSERT INTO {schema}.member(id) VALUES(1);
             INSERT INTO {schema}.event(id,member_id,checked) VALUES(11,1,false);
             CREATE TABLE {schema}.session_gate(release_at timestamptz NOT NULL);
             INSERT INTO {schema}.session_gate VALUES (clock_timestamp());
             CREATE FUNCTION {schema}.delay_commit() RETURNS trigger LANGUAGE plpgsql AS $$
             BEGIN
                 PERFORM pg_sleep_until((SELECT release_at FROM {schema}.session_gate));
                 RETURN NEW;
             END $$;
             CREATE CONSTRAINT TRIGGER delay_commit AFTER UPDATE ON {schema}.event
             DEFERRABLE INITIALLY DEFERRED FOR EACH ROW WHEN (NEW.checked)
             EXECUTE FUNCTION {schema}.delay_commit()"
        )).await?;
        let sdk = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../prototype/sdk/index.ts").canonicalize().unwrap();
        for expires_before_commit in [true, false] {
            // For the first case, expire inside the worker before final authorization.
            // For the second, only the deferred database constraint delays COMMIT.
            let node_wait = if expires_before_commit { "await new Promise(r=>setTimeout(r,2100));" } else { "" };
            let python_wait = if expires_before_commit { " await asyncio.sleep(2.1)\n" } else { "" };
            fs::write(path.join("write.mjs"), format!(
                "export async function run(input,ctx){{const r=await ctx.data.apply('Event','mark',[input.id]);{node_wait}return {{id:r.changed[0],count:1}};}}\n"
            )).unwrap();
            fs::write(path.join("write.py"), format!(
                "import asyncio\nasync def run(input,ctx):\n r=await ctx.data.apply('Event','mark',[input['id']])\n{python_wait} return {{'id':r['changed'][0],'count':1}}\n"
            )).unwrap();
            for lang in [WorkerLang::Node, WorkerLang::Python] {
                for wire in [IdWire::SafeNumber, IdWire::DecimalString] {
                    db.batch_execute(&format!("UPDATE {schema}.event SET checked=false;TRUNCATE {schema}.aip_idem")).await?;
                    // The session outcome is independent of sandbox availability.
                    let server = listen_with_prototype_launch(
                        facts.clone(), wire, "127.0.0.1:0".parse().unwrap(),
                        aip_test_support::test_database_url!().into(),
                        Some(ReadExtensions { lang, dir: path.clone() }), ServerOptions::default(), true,
                        WorkerLaunchConfig { isolation: WorkerIsolation::None, ..Default::default() },
                    ).await.unwrap();
                    fs::write(path.join("contract.ts"), contract_module_with_all_extensions(&facts, sdk.to_str().unwrap(), wire)).unwrap();
                    let import = serde_json::to_string(sdk.to_str().unwrap()).unwrap();
                    let id = spike_v2_read::id_wire::emit_id(11, wire).unwrap().to_string();
                    fs::write(path.join("call.mts"), format!(r#"import assert from 'node:assert/strict';
import {{connect}} from {import};import {{contract}} from './contract.ts';
const client=connect(process.env.AIP_SESSION_TEST_URL,process.env.AIP_SESSION_TEST_TOKEN,contract);
const result=await client.writeExtension('Event.run',{{id:{id}}},{{key:'late-session',retries:0}});
console.log(JSON.stringify({{result,pending:client.pending()}}));
if ({expires_before_commit}) {{
    assert.equal(result.ok,false,'expired pre-commit authorization must refuse the write');
    assert.equal(result.code,'WIRE.TOKEN_EXPIRED');
}} else {{
    assert.equal(result.ok,true,'a confirmed commit must report its successful outcome');
    assert.deepEqual(result.output,{{id:{id},count:1}});
}}
assert.deepEqual(client.pending(),[]);
await assert.rejects(client.read({{read:'Event',select:['id']}}),error=>error.code==='WIRE.TOKEN_EXPIRED');
"#)).unwrap();
                    let token = server.keys.issue(1, if expires_before_commit { 2 } else { 3 });
                    let remaining = server.keys.verify_session(&token).unwrap().remaining_ms();
                    let release_ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() + u128::from(remaining) + 150;
                    db.batch_execute(&format!(
                        "UPDATE {schema}.session_gate SET release_at=to_timestamp({release_ms}::double precision / 1000)"
                    )).await?;
                    let mut node = tokio::process::Command::new("node");
                    node.args(["--experimental-strip-types", path.join("call.mts").to_str().unwrap()])
                        .env("AIP_SESSION_TEST_URL", format!("http://{}", server.address))
                        .env("AIP_SESSION_TEST_TOKEN", &token)
                        .kill_on_drop(true);
                    match tokio::time::timeout(Duration::from_secs(7), node.output()).await {
                        Ok(Ok(output)) if output.status.success() => {},
                        Ok(Ok(output)) => failures.push(format!(
                            "{lang:?} {wire:?} expires_before_commit={expires_before_commit}: stdout={} stderr={}",
                            String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr)
                        )),
                        other => failures.push(format!("{lang:?} {wire:?} expires_before_commit={expires_before_commit}: SDK process: {other:?}")),
                    }
                    let row = db.query_one(&format!(
                        "SELECT checked,(SELECT count(*) FROM {schema}.aip_idem) FROM {schema}.event WHERE id=11"
                    ), &[]).await?;
                    let committed = !expires_before_commit;
                    if row.get::<_, bool>(0) != committed || row.get::<_, i64>(1) != i64::from(committed) {
                        failures.push(format!("{lang:?} {wire:?} expires_before_commit={expires_before_commit}: effect/receipt state mismatch"));
                    }
                    if server.keys.verify_session(&token).is_ok() {
                        failures.push(format!("{lang:?} {wire:?}: session did not actually expire"));
                    }
                    server.shutdown().await.unwrap();
                }
            }
        }
        Ok(())
    }.await;
    let cleanup = db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await;
    fs::remove_dir_all(path).unwrap();
    assert!(result.is_ok(), "setup: {result:?}");
    assert!(cleanup.is_ok(), "cleanup: {cleanup:?}");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
