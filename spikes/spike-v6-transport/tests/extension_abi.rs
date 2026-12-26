//! EXEC-01: the extension ABI declaration through the product path (PostgreSQL, real Node and Python workers). The same module
//! set runs in both languages behind a read operation, a durable job and a transactional write extension: a module without the
//! declaration (written before it existed) and one declaring ABI 1 run and report `ctx.abi == 1`; one that needs a newer major or
//! declares a malformed value is refused before its code runs, with one fixed code on every path, nothing written, no retry, and
//! no module name or declared value in any public body.
mod exec_support;
use exec_support::*;
use serde_json::{json, Value};
use spike_v6_transport::{infrastructure::Infrastructure, server::WorkerLang};

const VARIANTS: [(&str, Option<&str>, bool); 4] =
    [("legacy", None, true), ("one", Some("1"), true), ("future", Some("2"), false), ("malformed", Some("\"1\""), false)];

fn fixture() -> String {
    let mut text = String::from(
        "resource Member { fields { id: Id } }\nactor Member\nresource Item {\n  fields { id: Id; owner: Member; qty: Int(0..1000) }\n  rows read when owner = actor\n  \
         expose read { select id, qty; filter id.eq; sort id; budget { rows 10; depth 1; deadline 2s; cost 1000 } }\n  \
         transition set { allow owner = actor; from true; patch qty }\n  expose apply set { target id; bulk maxRows 1 }\n",
    );
    for (name, _, _) in VARIANTS {
        text += &format!(
            "  extension write abiWrite_{name} {{ input {{ id: Item.Id }} output {{ name: Text(1..20); abi: Int }} access Item.set effect db deadline 3s implementation \"abi_{name}.write\" }}\n"
        );
    }
    text += "}\n";
    for (name, _, _) in VARIANTS {
        text += &format!(
            "operation read abiRead_{name} {{ input {{ text: Text(1..10) }} output {{ name: Text(1..20); abi: Int }} allow actor != null effect none deadline 3s implementation \"abi_{name}.read\" }}\n\
             operation job abiJob_{name} {{ input {{ id: Item.Id }} output {{ name: Text(1..20); abi: Int }} allow actor != null access Item.set effect managed deadline 10s implementation \"abi_{name}.job\" }}\n"
        );
    }
    text
}

fn module(lang: WorkerLang, name: &str, declared: Option<&str>) -> String {
    match lang {
        WorkerLang::Node => format!(
            "{}export function read(input, ctx) {{ return {{ name: \"{name}\", abi: ctx.abi }}; }}\n\
             export async function write(input, ctx) {{ await ctx.data.apply(\"Item\", \"set\", [input.id], \"w-{name}\", {{ qty: 5 }}); return {{ name: \"{name}\", abi: ctx.abi }}; }}\n\
             export async function job(input, ctx) {{ await ctx.data.apply(\"Item\", \"set\", [input.id], \"j-{name}\", {{ qty: 6 }}); return {{ name: \"{name}\", abi: ctx.abi }}; }}\n",
            declared.map(|v| format!("export const aipAbi = {v};\n")).unwrap_or_default()
        ),
        WorkerLang::Python => format!(
            "{}def read(input, ctx):\n    return {{\"name\": \"{name}\", \"abi\": ctx.abi}}\n\n\
             async def write(input, ctx):\n    await ctx.data.apply(\"Item\", \"set\", [input[\"id\"]], \"w-{name}\", {{\"qty\": 5}})\n    return {{\"name\": \"{name}\", \"abi\": ctx.abi}}\n\n\
             async def job(input, ctx):\n    await ctx.data.apply(\"Item\", \"set\", [input[\"id\"]], \"j-{name}\", {{\"qty\": 6}})\n    return {{\"name\": \"{name}\", \"abi\": ctx.abi}}\n",
            declared.map(|v| format!("AIP_ABI = {v}\n")).unwrap_or_default()
        ),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_abi_declaration_gates_read_write_and_job_extensions_identically_in_both_languages() {
    let source = fixture();
    let env =
        Env::new("abi", &source, "INSERT INTO {schema}.member(id) VALUES(1); INSERT INTO {schema}.item(id,owner_id,qty) VALUES(11,1,0)", 1).await;
    let root = TempDir::new("abi");
    let mut seen: Vec<Value> = vec![];
    for lang in [WorkerLang::Node, WorkerLang::Python] {
        let label = format!("{lang:?}").to_lowercase();
        let extensions = root.0.join(format!("ext-{label}"));
        std::fs::create_dir_all(&extensions).unwrap();
        for (name, declared, _) in VARIANTS {
            let file = if lang == WorkerLang::Node { format!("abi_{name}.mjs") } else { format!("abi_{name}.py") };
            std::fs::write(extensions.join(file), module(lang, name, declared)).unwrap();
        }
        let server = env.start(lang, extensions.clone(), true, Infrastructure::default()).await;
        let addr = server.address;
        let qty = || async { env.db.query_one(&format!("SELECT qty FROM {}.item WHERE id=11", env.schema), &[]).await.unwrap().get::<_, i64>(0) };
        let mut observed = serde_json::Map::new();
        for (name, _, supported) in VARIANTS {
            env.db.batch_execute(&format!("UPDATE {}.item SET qty=0", env.schema)).await.unwrap();
            // Read operation.
            let read = post(addr, "a1", "/operation", &env.fp, json!({"operation":format!("abiRead_{name}"),"input":{"text":"x"}})).await;
            // Transactional write extension.
            let write = post(
                addr,
                "a1",
                "/apply",
                &env.fp,
                json!({"key":format!("abi-w-{label}-{name}"),"request":{"extension":format!("Item.abiWrite_{name}"),"input":{"id":11}}}),
            )
            .await;
            let after_write = qty().await;
            // Durable job.
            let (job_id, job) = env.run(addr, "a1", &format!("abiJob_{name}"), json!({"id":11}), &format!("abi-j-{label}-{name}")).await;
            let after_job = qty().await;
            let public = format!("{read}{write}{job}");
            assert!(
                !public.contains(&format!("abi_{name}")) && !public.contains("aipAbi") && !public.contains("AIP_ABI"),
                "{label} {name}: {public}"
            );
            if supported {
                assert_eq!(read["output"], json!({"name":name,"abi":1}), "{label} {name}: {read}");
                assert_eq!(write["output"], json!({"name":name,"abi":1}), "{label} {name}: {write}");
                assert_eq!((after_write, after_job), (5, 6), "{label} {name}");
                assert_eq!(job["run"]["state"], "SUCCEEDED", "{label} {name}: {job}");
                assert_eq!(env.output(addr, "a1", &job_id).await, json!({"name":name,"abi":1}));
            } else {
                for response in [&read, &write] {
                    assert_eq!(response["ok"], false, "{label} {name}: {response}");
                    assert_eq!(response["code"], "WIRE.EXTENSION_ABI_UNSUPPORTED", "{label} {name}: {response}");
                    assert_eq!(response["retry"], "never", "{label} {name}: {response}");
                    assert!(response["requestId"].is_string(), "{label} {name}: {response}");
                    assert!(response.get("appCode").is_none() && response.get("cause").is_none(), "{label} {name}: {response}");
                }
                assert_eq!(after_write, 0, "{label} {name}: a refused module wrote");
                assert_eq!(job["run"]["state"], "FAILED", "{label} {name}: {job}");
                assert_eq!(job["run"]["error"], "WIRE.EXTENSION_ABI_UNSUPPORTED", "{label} {name}: {job}");
                assert_eq!(job["run"]["attempt"], 1, "{label} {name}: a refused module must not be retried: {job}");
                assert_eq!(after_job, 0, "{label} {name}: a refused module wrote");
            }
            observed.insert(
                name.into(),
                json!({"read":[read["output"],read["code"]],"write":[write["output"],write["code"]],"job":[job["run"]["state"],job["run"]["error"]]}),
            );
        }
        seen.push(Value::Object(observed));
        server.shutdown().await.unwrap();
    }
    assert_eq!(seen[0], seen[1], "Node and Python must agree on every variant and path");
}
