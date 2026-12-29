//! The Python binding has the typed create and write-extension helpers the TypeScript binding has (`bundle` create, `writeExtension`).
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::id_wire::IdWire;
use std::io::Write;
use std::process::{Command, Stdio};

const SOURCE: &str = r#"
resource Member { fields { id: Id } }
actor Member
resource Log {
  fields { id: Id; owner: Member; name: Text(1..50); note: Text?; touched: Bool }
  rows read when owner = actor
  transition touch { allow owner = actor; from touched = false; to touched = true }
  expose apply touch { target id; bulk maxRows 2 }
  expose create { allow owner = actor; fields owner, name, note, touched }
  extension write touchAll {
    input { id: Log.Id; reason: Text? }
    output { id: Log.Id; count: Int }
    access Log.touch
    effect db
    deadline 2s
    implementation "log.touch_all"
  }
  extension write hidden {
    input { id: Log.Id }
    output { count: Int }
    access Log.touch
    effect db
    deadline 2s
    internal
    implementation "log.hidden"
  }
}
"#;

#[test]
fn create_and_write_extension_helpers_are_generated_and_delegate_to_the_client() {
    let facts = load_str(SOURCE, Form::A).unwrap_or_else(|errors| panic!("{errors:?}")).execution;
    for wire in [IdWire::SafeNumber, IdWire::DecimalString] {
        let generated = spike_v5_sdk::contract_module_python(&facts, wire);
        for expected in [
            "LogCreateValues = TypedDict(\"LogCreateValues\"",
            "\"note\": NotRequired[Optional[str]]",
            "def create_log(client: Client, values: LogCreateValues, *, key: Optional[str] = None) -> LogCreateResult:",
            "LogTouchAllWriteInput = TypedDict(\"LogTouchAllWriteInput\"",
            "\"reason\": Optional[str]",
            "LogTouchAllWriteOutput = TypedDict(\"LogTouchAllWriteOutput\"",
            "def write_log_touch_all(client: Client, input: LogTouchAllWriteInput, *, key: Optional[str] = None) -> LogTouchAllWriteResult:",
        ] {
            assert!(generated.contains(expected), "{wire:?}: missing {expected}\n{generated}");
        }
        assert!(!generated.contains("\"reason\": NotRequired"));
        assert!(!generated.contains("LogHidden") && !generated.contains("Log.hidden"), "an internal extension is not part of the caller contract");
        let script = r#"
import sys
sys.path.insert(0, sys.argv[1])
scope = {}
exec(sys.stdin.read(), scope)
class Stub:
    def __init__(self): self.calls = []
    def create(self, resource, values, key=None): self.calls.append(("create", resource, values, key)); return {"ok": True}
    def _apply(self, request, key, retries, expected):
        assert retries == 2
        assert expected[0] == scope["_WRITE_EXTENSION_OUTPUTS"]["Log.touchAll"]
        assert expected[1] == scope["ID_WIRE"]
        self.calls.append(("write_extension", request["extension"], request["input"], key))
        return {"ok": True}
stub = Stub()
scope["create_log"](stub, {"owner": "1", "name": "n", "touched": False}, key="c1")
scope["write_log_touch_all"](stub, {"id": "9", "reason": None}, key="w1")
assert stub.calls == [("create", "Log", {"owner": "1", "name": "n", "touched": False}, "c1"), ("write_extension", "Log.touchAll", {"id": "9", "reason": None}, "w1")], stub.calls
"#;
        let sdk = concat!(env!("CARGO_MANIFEST_DIR"), "/../../product/python");
        let mut child = Command::new("python3").args(["-c", script, sdk]).stdin(Stdio::piped()).stderr(Stdio::piped()).spawn().expect("python3");
        child.stdin.take().unwrap().write_all(generated.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{wire:?}: {}", String::from_utf8_lossy(&out.stderr));
    }
}

#[test]
fn a_definition_without_creates_or_write_extensions_generates_no_new_helper() {
    let facts = load_str("resource Member { fields { id: Id } }\nactor Member\n", Form::A).unwrap_or_else(|errors| panic!("{errors:?}")).execution;
    let generated = spike_v5_sdk::contract_module_python(&facts, IdWire::DecimalString);
    assert!(!generated.contains("def create_") && !generated.contains("def write_"), "{generated}");
}

#[test]
fn python_bindings_accept_declared_json_reads_in_both_wire_modes() {
    let source = include_str!("../../../product/tests/fixtures/facereview-mysql/facereview.aip");
    let facts = load_str(source, Form::A).expect("FaceReview definition").execution;
    for wire in [IdWire::SafeNumber, IdWire::DecimalString] {
        let generated = spike_v5_sdk::contract_module_python(&facts, wire);
        assert!(generated.contains("\"dna_data\": object"), "{wire:?}: missing Json read type");
        let fingerprint = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, wire);
        assert!(generated.contains(&fingerprint));
        // A string assertion alone misses import-time TypedDict/name errors in the full real fixture.
        let script = r#"
import sys
sys.path.insert(0, sys.argv[1])
scope = {}
exec(sys.stdin.read(), scope)
assert scope["UserEmotionDnaRow"].__annotations__["dna_data"] is object
assert scope["ID_WIRE"] == sys.argv[2]
class Stub:
    def __init__(self, value): self.value = value
    def read(self, query): return [{"dna_data": self.value}]
# A Json field is any JSON value; the generated read checks the row against the descriptor and keeps the value as is.
for value in (None, True, 1, "text", [1], {"nested": [False]}):
    assert scope["read_user_emotion_dna"](Stub(value), {"read": "UserEmotionDna", "select": ["dna_data"]}) == [{"dna_data": value}]
"#;
        let sdk = concat!(env!("CARGO_MANIFEST_DIR"), "/../../product/python");
        let mut child =
            Command::new("python3").args(["-c", script, sdk, wire.label()]).stdin(Stdio::piped()).stderr(Stdio::piped()).spawn().expect("python3");
        child.stdin.take().unwrap().write_all(generated.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{wire:?}: {}", String::from_utf8_lossy(&out.stderr));
    }
}
