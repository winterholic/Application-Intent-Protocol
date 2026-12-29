//! All generated ordinary caller helpers keep original JSON container semantics.
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::id_wire::IdWire;
use spike_v5_sdk::contract_module_python;
use std::io::Write;
use std::process::{Command, Stdio};

const SOURCE: &str = include_str!("../../../product/tests/fixtures/generated-native-inputs/app.aip");

#[test]
fn generated_python_native_inputs_refuse_coercion() {
    let facts = load_str(SOURCE, Form::A).unwrap().execution;
    let bindings = serde_json::json!({
        "decimal": contract_module_python(&facts, IdWire::DecimalString),
        "safe": contract_module_python(&facts, IdWire::SafeNumber),
    });
    let script = r#"
import ast, json, sys, types, unittest
sys.path.insert(0, sys.argv[1])
from product.tests.python_sdk_generated_native_inputs_test import GeneratedNativeInputsTest
def load(source):
    ast.parse(source, feature_version=(3, 9))
    scope = {}
    exec(source, scope)
    return types.SimpleNamespace(**scope)
bindings = json.load(sys.stdin)
class GeneratedNativeInputs(GeneratedNativeInputsTest):
    @classmethod
    def setUpClass(cls):
        cls.decimal = load(bindings['decimal'])
        cls.safe = load(bindings['safe'])
    @classmethod
    def tearDownClass(cls):
        pass
case = GeneratedNativeInputs('test_generated_helpers_reject_coercion_before_dispatch')
result = unittest.TextTestRunner(verbosity=2).run(unittest.TestSuite([case]))
print('positive request wire sha256:', case.positive_wire_digest)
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
    assert!(output.status.success(), "{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    print!("{}", String::from_utf8_lossy(&output.stdout));
}
