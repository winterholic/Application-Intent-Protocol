//! A generated job result is bound to the operation identity, even for identical outputs.
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::id_wire::IdWire;
use spike_v5_sdk::contract_module_python;
use std::io::Write;
use std::process::{Command, Stdio};

const SOURCE: &str = include_str!("../../../product/tests/fixtures/generated-job-results/app.aip");

#[test]
fn generated_python_job_results_bind_operation_identity() {
    let facts = load_str(SOURCE, Form::A).unwrap().execution;
    let bindings = serde_json::json!({
        "decimal": contract_module_python(&facts, IdWire::DecimalString),
        "safe": contract_module_python(&facts, IdWire::SafeNumber),
    });
    let script = r#"
import ast, json, sys, types, unittest
sys.path.insert(0, sys.argv[1])
from product.tests.python_sdk_generated_job_result_test import GeneratedJobResultTest
def load(source):
    ast.parse(source, feature_version=(3, 9))
    scope = {}
    exec(source, scope)
    return types.SimpleNamespace(**scope)
bindings = json.load(sys.stdin)
class GeneratedJobResult(GeneratedJobResultTest):
    @classmethod
    def setUpClass(cls):
        cls.decimal = load(bindings['decimal'])
        cls.safe = load(bindings['safe'])
    @classmethod
    def tearDownClass(cls):
        pass
case = GeneratedJobResult('test_result_identity_is_bound_before_the_receipt_is_discarded')
result = unittest.TextTestRunner(verbosity=2).run(unittest.TestSuite([case]))
sys.exit(not result.wasSuccessful())
"#;
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let mut child = Command::new("python3")
        .args(["-c", script, root])
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("python3 available");
    child.stdin.take().unwrap().write_all(bindings.to_string().as_bytes()).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}
