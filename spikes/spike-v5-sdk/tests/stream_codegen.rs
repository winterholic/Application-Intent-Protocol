//! Generated bindings for `operation stream`: the typed chunk shape in TypeScript and Python, the descriptor the clients
//! validate with, and no change for definitions that declare no stream.
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::id_wire::IdWire;
use std::io::Write;
use std::process::{Command, Stdio};

const SOURCE: &str = r#"
actor principal
operation stream chat {
  input { prompt: Text(1..500) }
  chunk { text: Text(0..200); index: Int(0..1000) }
  output { tokens: Int(0..100000) }
  allow actor != null
  effect none
  deadline 30s
  maxChunks 64
  maxBytes 65536
  implementation "chat.run"
}
operation read length {
  input { text: Text }
  output { length: Int }
  allow actor != null
  effect none
  deadline 2s
  implementation "length.run"
}
"#;

#[test]
fn the_typescript_contract_and_descriptor_carry_the_chunk_shape() {
    let facts = load_str(SOURCE, Form::A).unwrap().execution;
    for wire in [IdWire::SafeNumber, IdWire::DecimalString] {
        let ts = spike_v5_sdk::contract_ts_with_all_extensions(&facts, wire);
        let chat = ts.split("\"chat\": {").nth(1).expect("chat contract").split("\n  };").next().unwrap();
        assert!(chat.contains("input: {\n      prompt: string;"), "{chat}");
        assert!(chat.contains("chunk: {\n      text: string;\n      index: number;\n    };"), "{chat}");
        assert!(chat.contains("output: {\n      tokens: number;"), "{chat}");
        let length = ts.split("\"length\": {").nth(1).unwrap().split("\n  };").next().unwrap();
        assert!(!length.contains("chunk"), "a non-stream operation gains no chunk: {length}");
    }
    let descriptors = spike_v5_sdk::operation_descriptors(&facts);
    assert_eq!(descriptors["chat"]["lifetime"], "stream");
    assert_eq!(descriptors["chat"]["maxChunks"], 64);
    assert_eq!(descriptors["chat"]["maxBytes"], 65536);
    assert_eq!(descriptors["chat"]["chunk"]["text"]["type"], "Text");
    assert_eq!(descriptors["length"]["lifetime"], "sync");
    assert!(descriptors["length"].get("chunk").is_none());
}

#[test]
fn definitions_without_a_stream_keep_their_contract_and_descriptors() {
    let facts = load_str(
        SOURCE.split("operation read length").nth(1).map(|rest| format!("actor principal\noperation read length{rest}")).unwrap().as_str(),
        Form::A,
    )
    .unwrap()
    .execution;
    let descriptors = spike_v5_sdk::operation_descriptors(&facts);
    assert_eq!(
        descriptors["length"],
        serde_json::json!({
            "lifetime":"sync","effect":"none","deadlineMs":2000,"dependencies":facts["operations"]["length"]["dependencies"],
            "input":descriptors["length"]["input"],"output":descriptors["length"]["output"]
        })
    );
}

#[test]
fn the_python_binding_has_typed_chunks_and_stream_helpers_that_delegate_to_the_sdk() {
    let facts = load_str(SOURCE, Form::A).unwrap().execution;
    let generated = spike_v5_sdk::contract_module_python(&facts, IdWire::SafeNumber);
    assert!(
        generated.contains("ChatOperationChunk = TypedDict(\"ChatOperationChunk\", {\n    \"text\": str,\n    \"index\": int,\n})"),
        "{generated}"
    );
    assert!(
        generated.contains("def stream_chat(client: Client, input: ChatOperationInput) -> OperationStream[ChatOperationChunk, ChatOperationOutput]:")
    );
    assert!(generated.contains("def astream_chat("));
    assert!(!generated.contains("def call_chat"), "a stream has no single reply to call");
    assert!(generated.contains("def call_length("));
    let script = r#"
import sys
sys.path.insert(0, sys.argv[1])
scope = {}
exec(sys.stdin.read(), scope)
class Stub:
    def stream(self, name, values):
        assert name == 'chat' and values == {'prompt': 'hi'}
        return 'sync-stream'
    def astream(self, name, values):
        assert name == 'chat' and values == {'prompt': 'hi'}
        return 'async-stream'
assert scope['stream_chat'](Stub(), {'prompt': 'hi'}) == 'sync-stream'
assert scope['astream_chat'](Stub(), {'prompt': 'hi'}) == 'async-stream'
"#;
    let sdk = concat!(env!("CARGO_MANIFEST_DIR"), "/../../product/python");
    let mut child = Command::new("python3")
        .args(["-I", "-c", script, sdk])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("python3");
    child.stdin.take().unwrap().write_all(generated.as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}
