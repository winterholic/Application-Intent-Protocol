//! EXEC-03: what an extension may reach, and what it keeps when something fails, on PostgreSQL with real Node and Python workers.
//! The internal transition `add` is applied only through a grant (a synchronous write extension or a durable job), never by a caller;
//! the actor policy (`working` and ownership) binds every ctx call; a synchronous write extension rolls back everything on failure
//! while a durable job keeps each committed effect exactly once; paging shows only the caller's own rows.
mod exec_support;
use exec_support::*;
use serde_json::{json, Value};
use spike_v6_transport::{infrastructure::Infrastructure, server::WorkerLang};

const SETUP: &str = "INSERT INTO {schema}.member(id,suspended) VALUES(1,false),(2,false),(3,true);
    INSERT INTO {schema}.tally(id,owner_id,total,version) VALUES(11,1,0,0),(12,1,0,0),(13,1,0,0),(14,1,0,0),(15,1,0,0),(16,1,0,0),(17,1,0,0),(18,1,0,0),(21,2,0,0),(31,3,0,0)";

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_extension_reaches_data_only_through_its_grant_and_the_actor_policy_and_keeps_or_loses_effects_by_its_kind() {
    let env = Env::new("exec03", include_str!("fixtures/exec-contract.aip"), SETUP, 3).await;
    let root = TempDir::new("exec03");
    let row = |id: i64| {
        let env = &env;
        async move {
            let r = env.db.query_one(&format!("SELECT total,version FROM {}.tally WHERE id=$1", env.schema), &[&id]).await.unwrap();
            (r.get::<_, i64>(0), r.get::<_, i64>(1))
        }
    };
    let effects = |run: String| {
        let env = &env;
        async move { env.db.query(&format!("SELECT state FROM {}.aip_effects WHERE run_id=$1::text::uuid", env.schema), &[&run]).await.unwrap().len() }
    };
    for lang in [WorkerLang::Node, WorkerLang::Python] {
        let label = format!("{lang:?}").to_lowercase();
        env.db.batch_execute(&format!("UPDATE {}.tally SET total=0, version=0", env.schema)).await.unwrap();
        let extensions = root.0.join(format!("ext-{label}"));
        std::fs::create_dir_all(&extensions).unwrap();
        let file = if lang == WorkerLang::Node { "ex.mjs" } else { "ex.py" };
        std::fs::copy(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/exec-contract").join(file), extensions.join(file))
            .unwrap();
        let server = env.start(lang, extensions, true, Infrastructure::default()).await;
        let addr = server.address;
        let ext = |token: &'static str, name: &'static str, id: i64, amount: i64, mode: &'static str, key: String| {
            let fp = env.fp.clone();
            async move {
                post(
                    addr,
                    token,
                    "/apply",
                    &fp,
                    json!({"key":key,"request":{"extension":format!("Tally.{name}"),"input":{"id":id,"amount":amount,"version":0,"mode":mode}}}),
                )
                .await
            }
        };

        // The internal transition is not a public one: a caller cannot apply it directly, whoever the caller is.
        let direct = post(
            addr,
            "a1",
            "/apply",
            &env.fp,
            json!({"key":format!("direct-{label}"),"request":{"apply":"Tally.add","target":{"ids":[11]},"values":{"total":99},"expect":{"version":0}}}),
        )
        .await;
        assert_eq!(direct["code"], "WIRE.NOT_EXPOSED", "{label}: {direct}");
        assert_eq!(row(11).await, (0, 0), "{label}");

        // A write extension that holds the grant applies it, through the caller's policy, in the caller's transaction.
        let ok = ext("a1", "bump", 11, 40, "ok", format!("ok-{label}")).await;
        assert_eq!(ok["output"], json!({"total":40,"seen":""}), "{label}: {ok}");
        assert_eq!(row(11).await, (40, 1), "{label}: one internal apply: total and the transition's own version bump");
        // The same request again is the same outcome, not a second add.
        let replay = ext("a1", "bump", 11, 40, "ok", format!("ok-{label}")).await;
        assert_eq!(replay["replayed"], true, "{label}: {replay}");
        assert_eq!(row(11).await, (40, 1), "{label}");

        // Without the grant in its `access`, the same ctx call is refused before any SQL, and nothing changes.
        let ungranted = ext("a1", "noInternal", 12, 1, "ok", format!("ungranted-{label}")).await;
        assert_eq!(ungranted["code"], "WIRE.EXTENSION_ERROR", "{label}: {ungranted}");
        assert_eq!(row(12).await, (0, 0), "{label}");

        // Actor policy: another actor's row, and a suspended actor's own row, are invisible to the extension's reads and applies.
        let stranger = ext("a2", "bump", 11, 1, "ok", format!("stranger-{label}")).await;
        assert_eq!(stranger["ok"], false, "{label}: {stranger}");
        assert_eq!(row(11).await, (40, 1), "{label}: a2 changed a1's row");
        let suspended = ext("a3", "bump", 31, 1, "ok", format!("suspended-{label}")).await;
        assert_eq!(suspended["ok"], false, "{label}: {suspended}");
        assert_eq!(row(31).await, (0, 0), "{label}: a suspended actor changed its own row");

        // Everything a failed synchronous write extension did is rolled back: a later exception, a business refusal, a refused second
        // apply on a row the caller cannot see, and a worker that dies after the apply.
        for (id, mode, code) in [
            (13, "throw", "WIRE.EXTENSION_ERROR"),
            (14, "reject", "WIRE.EXTENSION_REJECTED"),
            (15, "foreign", "WIRE.EXTENSION_ERROR"),
            (16, "exit", "WIRE.WORKER_FAILED"),
        ] {
            let failed = ext("a1", "bump", id, 5, mode, format!("fail-{mode}-{label}")).await;
            assert_eq!(failed["code"], code, "{label} {mode}: {failed}");
            assert_eq!(row(id).await, (0, 0), "{label} {mode}: the applied internal transition was not rolled back");
            assert_eq!(row(21).await, (0, 0), "{label} {mode}: a row the caller cannot see changed");
            let text = failed.to_string();
            assert!(!text.contains("private-marker-7f3a"), "{label} {mode}: {text}");
        }
        // A declared check refuses an over-cap internal apply; the extension catches the code, but the call still fails closed.
        let capped = ext("a1", "bump", 17, 600, "check", format!("check-{label}")).await;
        assert_eq!(capped["ok"], false, "{label}: {capped}");
        assert_eq!(row(17).await, (0, 0), "{label}");

        // Paging inside the extension: every page is the caller's own rows in the declared order, never a neighbour's.
        let pages = ext("a1", "bump", 11, 0, "pages", format!("pages-{label}")).await;
        assert_eq!(pages["output"]["seen"], "11,12,13,14,15,16,17,18", "{label}: {pages}");
        let foreign_pages = ext("a2", "bump", 21, 0, "pages", format!("pages2-{label}")).await;
        assert_eq!(foreign_pages["output"]["seen"], "21", "{label}: {foreign_pages}");

        // The durable job holds the same grant and the same policy, but commits each effect on its own: a failure afterwards keeps it,
        // and the retried attempt replays the journaled receipt instead of adding again.
        let (id, status) = env.run(addr, "a1", "bumpJob", json!({"id":11,"amount":42,"version":1,"mode":"ok"}), &format!("job-ok-{label}")).await;
        assert_eq!(status["run"]["state"], "SUCCEEDED", "{label}: {status}");
        assert_eq!(env.output(addr, "a1", &id).await, json!({"total":42,"seen":""}), "{label}");
        assert_eq!(row(11).await, (42, 2), "{label}");
        assert_eq!(effects(id).await, 1, "{label}");
        // A suspended actor cannot even start the job (`allow working(actor)`).
        let denied = post(
            addr,
            "a3",
            "/jobs/enqueue",
            &env.fp,
            json!({"operation":"bumpJob","input":{"id":31,"amount":1,"version":0,"mode":"ok"},"key":format!("deny-{label}"),"delayMs":0}),
        )
        .await;
        assert_eq!(denied["code"], "WIRE.ACCESS_DENIED", "{label}: {denied}");
        // Another actor's run cannot reach a1's row.
        let (id, status) =
            env.run(addr, "a2", "bumpJob", json!({"id":12,"amount":3,"version":0,"mode":"ok"}), &format!("job-stranger-{label}")).await;
        assert_eq!(status["run"]["state"], "FAILED", "{label}: {status}");
        assert_eq!(row(12).await, (0, 0), "{label}: a2's job changed a1's row");
        assert_eq!(effects(id).await, 0, "{label}");
        for (id, mode, state, code, min_attempts) in [
            (13, "throw", "FAILED", "WIRE.EXTENSION_ERROR", 1),
            (14, "reject", "FAILED", "WIRE.EXTENSION_REJECTED", 1),
            (16, "exit", "FAILED", "WIRE.WORKER_FAILED", 3),
        ] {
            let (run, status) =
                env.run(addr, "a1", "bumpJob", json!({"id":id,"amount":5,"version":0,"mode":mode}), &format!("job-{mode}-{label}")).await;
            assert_eq!(status["run"]["state"], state, "{label} {mode}: {status}");
            assert_eq!(status["run"]["error"], code, "{label} {mode}: {status}");
            assert!(status["run"]["attempt"].as_i64().unwrap() >= min_attempts, "{label} {mode}: {status}");
            assert_eq!(row(id).await, (5, 1), "{label} {mode}: the committed effect must stay, exactly once, whatever happened after it");
            assert_eq!(effects(run).await, 1, "{label} {mode}");
            assert!(!status.to_string().contains("private-marker-7f3a"), "{label} {mode}: {status}");
        }
        let job_pages = env.run(addr, "a1", "bumpJob", json!({"id":11,"amount":0,"version":0,"mode":"pages"}), &format!("job-pages-{label}")).await;
        assert_eq!(env.output(addr, "a1", &job_pages.0).await["seen"], "11,12,13,14,15,16,17,18", "{label}");
        let _: Value = job_pages.1;
        server.shutdown().await.unwrap();
    }
}
