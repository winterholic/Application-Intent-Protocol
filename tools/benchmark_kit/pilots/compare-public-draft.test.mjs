import {test} from "node:test";
import assert from "node:assert/strict";
import {createHash} from "node:crypto";
import {readFileSync} from "node:fs";
import {run} from "./draft-core.mjs";
import {comparisonControls} from "./compare-public-draft-controls.mjs";
import {domain as s03} from "./s03/reference.mjs";
import {domain as s05} from "./s05/reference.mjs";
import {domain as s09} from "./s09/reference.mjs";
import {domain as s10} from "./s10/reference.mjs";
for(const [id,domain] of Object.entries({s03,s05,s09,s10})){
 test(id+" pinned trace comparator",()=>{const pack=JSON.parse(readFileSync(new URL("./"+id+"/example-input.json",import.meta.url),"utf8"));const trace=run(pack,domain);assert.equal(comparisonControls(trace,domain.status,text=>createHash("sha256").update(text).digest("hex")),78);});
}
