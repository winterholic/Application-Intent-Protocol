use spike_v1_fixture::{load_str, Form, contract_metadata::IdWire};
use serde_json::Value;
use sha2::{Digest,Sha256};
fn hash(s:&str)->String{Sha256::digest(s.as_bytes()).iter().map(|b|format!("{b:02x}")).collect()}
fn main(){
 let args:Vec<_>=std::env::args().collect();
 let root=std::path::Path::new(&args[1]);
 let old:Value=serde_json::from_str(&std::fs::read_to_string(&args[2]).unwrap()).unwrap();
 let new:Value=serde_json::from_str(&std::fs::read_to_string(&args[3]).unwrap()).unwrap();
 let mut changed=0;let mut unchanged=0;let mut changed_paths=0;let mut unchanged_paths=0;
 assert_eq!(old.as_object().unwrap().len(),170);
 for (path,pin) in old.as_object().unwrap(){
  let facts=load_str(&std::fs::read_to_string(root.join(path)).unwrap(),Form::A).unwrap().execution;
  assert_eq!(spike_v1_fixture::digest(&facts),pin["executionDigest"].as_str().unwrap(),"{path}");
  assert_eq!(pin["executionDigest"],new[path]["executionDigest"],"{path}");
  let mut changed_here=0;
  for wire in [IdWire::DecimalString,IdWire::SafeNumber,IdWire::Legacy] {
   let label=wire.label();
   for (scope_old,scope_new) in [(baseline_sdk_codegen::compatibility::Scope::Apply,spike_v5_sdk::compatibility::Scope::Apply),(baseline_sdk_codegen::compatibility::Scope::Extensions,spike_v5_sdk::compatibility::Scope::Extensions),(baseline_sdk_codegen::compatibility::Scope::AllExtensions,spike_v5_sdk::compatibility::Scope::AllExtensions)] {
    let expected=pin[label][scope_old.label()].as_str().unwrap();
    assert_eq!(scope_old.fingerprint(&facts,wire),expected,"{path}/{label}");
    assert_eq!(scope_new.fingerprint(&facts,wire),expected,"{path}/{label}");
    assert_eq!(new[path][label][scope_old.label()],expected,"{path}/{label}");
   }
   assert_eq!(baseline_sdk_codegen::contract_ts_with_apply(&facts,wire),spike_v5_sdk::contract_ts_with_apply(&facts,wire),"{path}/{label}");
   assert_eq!(baseline_sdk_codegen::contract_ts_with_extensions(&facts,wire),spike_v5_sdk::contract_ts_with_extensions(&facts,wire),"{path}/{label}");
   assert_eq!(baseline_sdk_codegen::contract_ts_with_all_extensions(&facts,wire),spike_v5_sdk::contract_ts_with_all_extensions(&facts,wire),"{path}/{label}");
   let a=std::panic::catch_unwind(||baseline_sdk_codegen::contract_module_with_all_extensions(&facts,"./generic.ts",wire));
   let b=std::panic::catch_unwind(||spike_v5_sdk::contract_module_with_all_extensions(&facts,"./generic.ts",wire));
   match (a,b) {
    (Ok(a),Ok(b))=>{
     let old_hash=hash(&a);let new_hash=hash(&b);
     assert_eq!(pin[label]["tsModule"],old_hash,"{path}/{label} old hash");
     assert_eq!(new[path][label]["tsModule"],new_hash,"{path}/{label} new hash");
     if a==b {unchanged+=1;} else {
      let start=b.find("const validationReadDescriptors = {\n").unwrap_or_else(||panic!("unexpected module change {path}/{label}"));
      let terminator="\n} as const;\n";
      let end=start+b[start..].find(terminator).expect("private overlay terminator")+terminator.len();
      let dropped=format!("{}{}",&b[..start],&b[end..]);
      assert_eq!(dropped.matches("readDescriptors: validationReadDescriptors").count(),1,"{path}/{label}");
      let restored=dropped.replacen("readDescriptors: validationReadDescriptors","readDescriptors: readDescriptors",1);
      assert_eq!(restored,a,"{path}/{label} non-overlay source change");
      changed+=1;changed_here+=1;println!("{path}\t{label}\t{old_hash}\t{new_hash}");
     }
    },
    (Err(_),Err(_))=>{assert_eq!(pin[label]["tsModule"],"panic");assert_eq!(new[path][label]["tsModule"],"panic");unchanged+=1;},
    _=>panic!("{path}/{label} changed panic behavior")
   }
  }
  if changed_here>0 {assert_eq!(changed_here,3);changed_paths+=1;} else {unchanged_paths+=1;}
 }
 assert_eq!((changed_paths,unchanged_paths,changed,unchanged),(100,70,300,210));
 println!("PASS paths=170 changed_paths={changed_paths} unchanged_paths={unchanged_paths} changed_modules={changed} unchanged_modules={unchanged}");
}
