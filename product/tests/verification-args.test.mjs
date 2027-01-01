import assert from "node:assert/strict";
import {test} from "node:test";
import {verificationArgs} from "../tools/verification-args.mjs";
const fields={"--bin":null,"--wire":["decimal","safe"],"--workers":["python","node","none"]};
test("verification options are explicit, independent of host or DB setup",()=>{
  assert.deepEqual({...verificationArgs(["--bin","/tmp/my engine","--wire","safe"],fields).values},{"--bin":"/tmp/my engine","--wire":"safe"});
  assert.deepEqual({...verificationArgs([],fields).values},{});
  for(const flag of ["--help","-h"])assert.equal(verificationArgs([flag],fields).help,true);
  for(const argv of [["--help","--bin","x"],["--bin"],["--bin","--wire"],["--bin"," "],["--bin","x","--bin","y"],["--wire","other"],["--wire","safe","extra"],["--workers","ruby"],["--unknown","a"],["--__proto__","x"]])
    assert.throws(()=>verificationArgs(argv,fields),/invalid verification arguments/);
});
