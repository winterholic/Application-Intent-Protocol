//! Relation-only roots have no scalar selection but still produce valid Python modules.
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::id_wire::IdWire;
use spike_v5_sdk::{contract_fingerprint_with_all_extensions, contract_module_python, contract_ts_with_all_extensions};
use std::io::Write;
use std::process::{Command, Stdio};

const SOURCE: &str = r#"
actor Curator
resource Curator { fields { id: Id } }
resource Room {
  fields { id: Id; label: Text }
  rows read when true
  expose read { select id, label }
}
resource Rack {
  fields { id: Id; label: Text; room: Room }
  rows read when true
  expose read { select id, label, room; traverse room { select id, label } }
}
resource Artifact {
  fields { id: Id; rack: Rack? }
  rows read when true
  expose read {
    traverse rack { select id, label, room }
    budget { rows 10; depth 3; deadline 2s; cost 1000 }
  }
}
resource Crate {
  fields { id: Id }
  rows read when true
  expose read {
    traverse compartments via Compartment.crate { select id, label; limit 3 }
    budget { rows 10; depth 2; deadline 2s; cost 1000 }
  }
}
resource Compartment {
  fields { id: Id; crate: Crate; label: Text }
  rows read when true
  expose read { select id, label; budget { rows 5; depth 1; deadline 1s; cost 100 } }
}
resource Blank { fields { id: Id } rows read when true expose read { budget { rows 5; depth 1; deadline 1s; cost 100 } } }
"#;

#[test]
fn generated_relation_only_root_queries_import_and_decode_in_both_wires() {
    let facts = load_str(SOURCE, Form::A).unwrap().execution;
    for wire in [IdWire::SafeNumber, IdWire::DecimalString] {
        let generated = contract_module_python(&facts, wire);
        let fingerprint = contract_fingerprint_with_all_extensions(&facts, wire);
        assert!(generated.contains(&format!("CONTRACT_FINGERPRINT = {fingerprint:?}")));
        let ts = contract_ts_with_all_extensions(&facts, wire);
        assert!(ts.contains("Artifact: {") && ts.contains("Crate: {"));
        for name in ["Artifact", "Blank", "Crate"] {
            assert!(generated.contains(&format!("{name}Field = NoReturn\n")));
        }
        assert!(!generated.contains("Literal[]"));
        assert!(!generated.contains("Union[ArtifactField,") && !generated.contains("Union[CrateField,"));
        assert!(generated.contains("CompartmentField = Literal[\"id\", \"label\"]"));
        let script = r#"
import ast, sys
from typing import NoReturn, Literal
sys.path.insert(0, sys.argv[1])
source = sys.stdin.read()
# Verify syntax supported by Python 3.9, then execute the complete generated module.
ast.parse(source, feature_version=(3, 9))
scope = {}
exec(source, scope)
for name in ('Artifact', 'Blank', 'Crate'):
    assert scope[name+'Field'] is NoReturn
assert scope['CompartmentField'] == Literal['id', 'label']
assert scope['ArtifactQuery'].__annotations__['select'] == list[scope['ArtifactSelect_rack']]
assert scope['CrateQuery'].__annotations__['select'] == list[scope['CrateSelect_compartments']]
assert scope['BlankQuery'].__annotations__['select'] == list[NoReturn]
assert scope['CompartmentQuery'].__annotations__['select'] == list[scope['CompartmentField']]
ident = lambda n: n if sys.argv[2] == 'safe-number-v13' else str(n)
class Stub:
    def __init__(self, rows):
        self.rows = rows
        self.calls = []
    def read(self, query):
        self.calls.append(query)
        return self.rows
query = {'read':'Artifact', 'select':[{'rack':{'select':['id','label',{'room':{'select':['label']}}]}}]}
rows = [{'rack':{'id':ident(3),'label':'north rack','room':{'label':'reading room'}}}, {'rack':None}]
stub = Stub(rows)
assert scope['read_artifact'](stub, query) == rows
assert stub.calls == [query]
query = {'read':'Crate', 'select':[{'compartments':{'select':['id','label'],'limit':2}}]}
rows = [{'compartments':[{'id':ident(5),'label':'left'},{'id':ident(7),'label':'right'}]}, {'compartments':[]}]
stub = Stub(rows)
assert scope['read_crate'](stub, query) == rows
assert stub.calls == [query]
query = {'read':'Compartment', 'select':['id','label']}
rows = [{'id':ident(5),'label':'left'}]
assert scope['read_compartment'](Stub(rows), query) == rows
"#;
        let sdk = concat!(env!("CARGO_MANIFEST_DIR"), "/../../product/python");
        let mut child = Command::new("python3")
            .args(["-c", script, sdk, wire.label()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("python3 available");
        child.stdin.take().unwrap().write_all(generated.as_bytes()).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    }
}
