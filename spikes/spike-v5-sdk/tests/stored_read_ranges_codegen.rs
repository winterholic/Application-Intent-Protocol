//! Stored read validation metadata is private and added after the historical
//! canonical contract fingerprint. Generic callable and computed fields stay separate.
use spike_v1_fixture::{contract_metadata::IdWire, load_str, Form};
use spike_v5_sdk::{
    contract_fingerprint_with_all_extensions, contract_module_python, contract_module_with_all_extensions, contract_ts_with_all_extensions,
};
use std::{fs, process::Command};

const SOURCE: &str = "
resource Reader { fields { id: Id } rows read when true }
actor Reader
resource Item {
  fields { id: Id; narrow: Int(-10..10); wide: Int(-9223372036854775807..9223372036854775807);
    high: Int(9007199254740992..9223372036854775807); low: Int(-9223372036854775807..-9007199254740992);
    label: Text(1..4); note: Text(1..4)?; plain: Int }
  rows read when true
  expose read {
    select id, narrow, wide, high, low, label, note, plain
    sort id
    window position = rank order wide desc
    budget { rows 20; depth 1; deadline 2s; cost 1000; windowRows 50 }
  }
}
";

#[test]
fn stored_range_overlay_is_noncanonical_and_respects_exact_js_intersection() {
    let facts = load_str(SOURCE, Form::A).unwrap().execution;
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let transport = root.join("product/sdk/transport/transport.ts");
    let sdk = root.join("product/sdk/index.ts");
    for (wire, label) in [(IdWire::DecimalString, "decimal"), (IdWire::SafeNumber, "safe")] {
        let canonical = contract_ts_with_all_extensions(&facts, wire);
        let fingerprint = contract_fingerprint_with_all_extensions(&facts, wire);
        let generated = contract_module_with_all_extensions(&facts, sdk.to_str().unwrap(), wire);
        assert!(generated.starts_with(&canonical));
        assert!(generated.contains(&format!("export const contractFingerprint = {fingerprint:?}")));
        assert!(generated.contains("readDescriptors: validationReadDescriptors"));
        let dir = std::env::temp_dir().join(format!("aip-stored-range-{}-{label}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("binding.ts"), generated).unwrap();
        fs::write(dir.join("binding.py"), contract_module_python(&facts, wire)).unwrap();
        let script = format!(
            "import {{validScalar}} from {transport:?};\n{}",
            r#"
import assert from 'node:assert/strict';
import {contract, readDescriptors} from './binding.ts';
const pub=readDescriptors.Item;
const actual=contract.readDescriptors.Item;
assert.equal(pub.fields.narrow.range,undefined);
assert.equal(pub.window.fields.label.range,undefined);
assert.deepEqual(actual.fields.narrow.range,[-10,10]);
assert.deepEqual(actual.fields.wide.range,[-Number.MAX_SAFE_INTEGER,Number.MAX_SAFE_INTEGER]);
assert.deepEqual(actual.fields.high.range,[1,0]);
assert.deepEqual(actual.fields.low.range,[1,0]);
assert.deepEqual(actual.fields.label.range,[1,4]);
assert.deepEqual(actual.fields.note.range,[1,4]);
assert.equal(actual.fields.plain.range,undefined);
assert.deepEqual(actual.window.fields.wide.range,actual.fields.wide.range);
assert.deepEqual(actual.window.fields.note.range,[1,4]);
assert.equal(actual.window.windows.position.type.range,undefined);
const check=(key,value,want)=>assert.equal(validScalar(value,actual.fields[key],contract.idWire),want);
for(const n of [-10,0,10])check('narrow',n,true);
for(const n of [-11,11,true,1.5,'1',null])check('narrow',n,false);
for(const n of [-Number.MAX_SAFE_INTEGER,0,Number.MAX_SAFE_INTEGER])check('wide',n,true);
for(const n of [-Number.MAX_SAFE_INTEGER-1,Number.MAX_SAFE_INTEGER+1,true,1.1,null])check('wide',n,false);
for(const n of [-Number.MAX_SAFE_INTEGER,0,Number.MAX_SAFE_INTEGER]){check('high',n,false);check('low',n,false)}
for(const t of ['a','a😀é中'])check('label',t,true);
for(const t of ['', 'a😀é中b', null, true])check('label',t,false);
check('note',null,true);check('note','a😀é中',true);check('note','a😀é中b',false);
assert.equal(validScalar(Number.MAX_SAFE_INTEGER+1,actual.window.windows.position.type,contract.idWire),false);
"#
        );
        fs::write(dir.join("check.ts"), script).unwrap();
        let ts = Command::new("node").arg("--experimental-strip-types").arg(dir.join("check.ts")).output().unwrap();
        assert!(ts.status.success(), "{}", String::from_utf8_lossy(&ts.stderr));
        let py = r#"
import sys
sys.path.insert(0,sys.argv[1])
sys.path.insert(0,sys.argv[2])
import binding
from aip_sdk import AipError, validate_operation_output
class Stub:
    def __init__(self,rows): self.rows=rows
    def read(self,query): return self.rows
def refused(fn):
    try: fn()
    except AipError as e: assert e.code=='CLIENT.PROTOCOL_ERROR'
    else: raise AssertionError('out-of-contract row accepted')
for field,valid,invalid in [
 ('narrow',[-10,0,10],[-11,11,True,1.5,'1',None]),
 ('wide',[-9223372036854775807,9223372036854775807],[-9223372036854775808,9223372036854775808]),
 ('high',[9007199254740992,9223372036854775807],[9007199254740991,0]),
 ('low',[-9223372036854775807,-9007199254740992],[-9007199254740991,0]),
 ('label',['a','a😀é中'],['','a😀é中b',None,True]),
 ('note',[None,'a','a😀é中'],['','a😀é中b',True])]:
    q={'read':'Item','select':[field]}
    for value in valid:
        row={field:value}
        assert binding.read_item(Stub([row]),q)==[row]
        assert binding.window_item(Stub([{**row,'position':1}]),window=['position'],select=[field])==[{**row,'position':1}]
    for value in invalid:
        refused(lambda:binding.read_item(Stub([{field:value}]),q))
        refused(lambda:binding.window_item(Stub([{field:value,'position':1}]),window=['position'],select=[field]))
refused(lambda:binding.window_item(Stub([{'label':'a','position':9007199254740992}]),window=['position'],select=['label']))
refused(lambda:validate_operation_output({'n':9007199254740992},{'n':{'type':'Int','nullable':False}},binding.ID_WIRE))
"#;
        let python = Command::new("python3").args(["-I", "-c", py]).arg(root.join("product/python")).arg(&dir).output().unwrap();
        assert!(python.status.success(), "{}", String::from_utf8_lossy(&python.stderr));
        fs::remove_dir_all(dir).unwrap();
    }
    let plain = load_str("resource Reader { fields { id: Id } } actor Reader resource Plain { fields { id: Id; n: Int; t: Text } rows read when true expose read { select id, n, t } }", Form::A)
        .unwrap()
        .execution;
    assert!(!contract_module_with_all_extensions(&plain, "@aip/sdk", IdWire::SafeNumber).contains("validationReadDescriptors"));
}

#[test]
fn range_overlay_is_appended_after_all_three_binding_fingerprints() {
    let input = include_str!("../../../product/tests/fixtures/sdk-semantics/app.aip");
    let operation = "\noperation read summarize { input { text: Text } output { count: Int } allow actor != null effect none deadline 2s implementation \"range.summarize\" }\n";
    for source in [input.to_string(), format!("{input}{operation}")] {
        let facts = load_str(&source, Form::A).unwrap().execution;
        for wire in [IdWire::DecimalString, IdWire::SafeNumber] {
            let canonical = contract_ts_with_all_extensions(&facts, wire);
            let generated = contract_module_with_all_extensions(&facts, "@aip/sdk", wire);
            assert!(generated.starts_with(&canonical));
            assert!(generated.contains(&format!("export const contractFingerprint = {:?}", contract_fingerprint_with_all_extensions(&facts, wire))));
            assert!(generated.contains("readDescriptors: validationReadDescriptors"));
            assert!(generated.contains("writeExtensions: writeExtensionDescriptors"));
            let read_only_canonical = spike_v5_sdk::contract_ts_with_extensions(&facts, wire);
            let read_only_module = spike_v5_sdk::contract_module_with_extensions(&facts, "@aip/sdk", wire);
            assert!(read_only_module.starts_with(&read_only_canonical));
            assert!(read_only_module.contains("readDescriptors: validationReadDescriptors"));
        }
    }
}
