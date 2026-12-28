//! DATA-21: generated TypeScript and Python bindings carry the declared upsert, and only for definitions that declare one.
use aip_definition::{load_str, Form};
use aip_read::id_wire::IdWire;
use aip_sdk_gen::{contract_fingerprint_with_apply, contract_module_python, contract_module_with_apply, contract_ts_with_apply};
use std::io::Write;
use std::process::{Command, Stdio};

const SOURCE: &str = "
resource Member { fields { id: Id } }
actor Member
resource Counter {
  fields { id: Id; owner: Member; code: Text(1..20); hits: Int(0..100) }
  rows read when owner = actor
  unique owner, code
  expose create { allow owner = actor; fields owner, code, hits }
  transition bump { from true; allow owner = actor; to hits = hits + 1 }
  expose apply bump { target id; bulk maxRows 1 }
  expose upsert { key owner, code; onConflict bump }
}
resource Plain {
  fields { id: Id; owner: Member; code: Text(1..20) }
  rows read when owner = actor
  expose create { allow owner = actor; fields owner, code }
}
";

fn without_upsert() -> String {
    SOURCE.replace("  expose upsert { key owner, code; onConflict bump }\n", "")
}

fn facts(text: &str) -> serde_json::Value {
    load_str(text, Form::A).unwrap_or_else(|e| panic!("{e:?}")).execution
}

#[test]
fn only_the_resource_that_declares_an_upsert_carries_it() {
    let (with, without) = (facts(SOURCE), facts(&without_upsert()));
    for wire in [IdWire::Legacy, IdWire::DecimalString, IdWire::SafeNumber] {
        let ts = contract_ts_with_apply(&with, wire);
        assert!(ts.contains("upsert: { onConflict: \"Counter.bump\" }"), "{ts}");
        let plain_line = ts.lines().find(|line| line.contains("\"Plain\": { idOutput")).expect("Plain create contract");
        assert!(!plain_line.contains("upsert"), "{plain_line}");
        assert!(!contract_ts_with_apply(&without, wire).contains("upsert"));
        assert_ne!(contract_fingerprint_with_apply(&with, wire), contract_fingerprint_with_apply(&without, wire));
    }
    assert!(!contract_module_python(&without, IdWire::DecimalString).contains("def upsert_"));
    let python = contract_module_python(&with, IdWire::DecimalString);
    assert!(python.contains("def upsert_counter(") && !python.contains("def upsert_plain("), "{python}");
}

fn tsc(dir: &std::path::Path, file: &str) -> (bool, String) {
    let local = concat!(env!("CARGO_MANIFEST_DIR"), "/../../spikes/spike-0-ts/node_modules/.bin/tsc");
    let compiler = if std::path::Path::new(local).exists() {
        local.to_string()
    } else {
        std::env::var("AIP_TSC").unwrap_or_else(|_| panic!("tsc is missing: run npm ci in spikes/spike-0-ts or set AIP_TSC"))
    };
    let out = Command::new(compiler)
        .current_dir(dir)
        .args([
            "--noEmit",
            "--strict",
            "--target",
            "esnext",
            "--module",
            "nodenext",
            "--moduleResolution",
            "nodenext",
            "--allowImportingTsExtensions",
            "--skipLibCheck",
            file,
        ])
        .output()
        .expect("run tsc");
    (out.status.success(), String::from_utf8_lossy(&out.stdout).to_string())
}

#[test]
fn generated_typescript_types_upsert_requests_and_refuses_what_the_server_owns() {
    let generic = concat!(env!("CARGO_MANIFEST_DIR"), "/sdk/generic.ts");
    let dir = std::env::temp_dir().join(format!("aip-upsert-codegen-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("contract.ts"), contract_module_with_apply(&facts(SOURCE), generic, IdWire::DecimalString)).unwrap();
    let header = format!(
        "import type {{ UpsertRequest, UpsertRoot }} from {generic:?};\nimport type {{ ApplyContract, CreateContract }} from \"./contract.ts\";\ntype R = UpsertRequest<ApplyContract, CreateContract>;\nexport type Roots = UpsertRoot<CreateContract>;\n"
    );
    std::fs::write(
        dir.join("ok.ts"),
        format!(
            "{header}
const created: R = {{ upsert: \"Counter\", values: {{ owner: \"1\" as any, code: \"sku\", hits: 0 }} }};
const updated: R = {{ upsert: \"Counter\", values: {{ owner: \"1\" as any, code: \"sku\", hits: 0 }}, update: {{}} }};
const root: Roots = \"Counter\";
export {{ created, updated, root }};
"
        ),
    )
    .unwrap();
    let (ok, out) = tsc(&dir, "ok.ts");
    assert!(ok, "valid upsert usage does not compile:\n{out}");
    for (name, body) in [
        ("not-declared", "const bad: R = { upsert: \"Plain\", values: { owner: \"1\" as any, code: \"x\" } };"),
        ("caller-key", "const bad: R = { upsert: \"Counter\", values: { owner: \"1\" as any, code: \"sku\", hits: 0 }, key: [\"code\"] };"),
        (
            "caller-transition",
            "const bad: R = { upsert: \"Counter\", values: { owner: \"1\" as any, code: \"sku\", hits: 0 }, onConflict: \"bump\" };",
        ),
        ("wrong-type", "const bad: R = { upsert: \"Counter\", values: { owner: \"1\" as any, code: 5, hits: 0 } };"),
        ("missing-field", "const bad: R = { upsert: \"Counter\", values: { owner: \"1\" as any, hits: 0 } };"),
        ("not-a-root", "const bad: Roots = \"Plain\";"),
    ] {
        std::fs::write(dir.join(format!("{name}.ts")), format!("{header}{body}\nexport {{ bad }};\n")).unwrap();
        let (ok, out) = tsc(&dir, &format!("{name}.ts"));
        assert!(!ok, "{name}: invalid usage compiled");
        assert!(out.contains("error TS"), "{name}: {out}");
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn generated_python_helper_delegates_to_the_client_upsert() {
    let generated = contract_module_python(&facts(SOURCE), IdWire::DecimalString);
    let script = r#"
import sys
sys.path.insert(0, sys.argv[1])
scope = {}
exec(sys.stdin.read(), scope)
class Stub:
    def __init__(self): self.calls = []
    def upsert(self, resource, values, update=None, key=None):
        self.calls.append((resource, values, update, key))
        return {"ok": True, "outcome": "created", "id": "1"}
stub = Stub()
scope['upsert_counter'](stub, {"owner": "1", "code": "sku", "hits": 0}, key="k")
scope['upsert_counter'](stub, {"owner": "1", "code": "sku", "hits": 0}, {"input": {}})
assert stub.calls == [("Counter", {"owner": "1", "code": "sku", "hits": 0}, None, "k"),
                      ("Counter", {"owner": "1", "code": "sku", "hits": 0}, {"input": {}}, None)], stub.calls
"#;
    let mut child = Command::new("python3")
        .args(["-c", script, concat!(env!("CARGO_MANIFEST_DIR"), "/../../product/python")])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(generated.as_bytes()).unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
}
