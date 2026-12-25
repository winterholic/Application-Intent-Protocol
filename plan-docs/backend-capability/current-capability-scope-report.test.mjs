import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import { createRepoReader, joinReview, loadPinnedReport, readPinnedSources } from "./current-capability-scope-report.mjs";
const read=createRepoReader(fileURLToPath(new URL("../../",import.meta.url)));
const review=JSON.parse(read("plan-docs/backend-capability/current-capability-scope.json").toString("utf8"));
const base=await loadPinnedReport(read, review);
const fresh = () => structuredClone(review);
test("entire exact three denominators + current review remain independent", () => {
  const result = joinReview(base,review);
  assert.deepEqual([result.canonicalCounts.historicalCapabilities,result.canonicalCounts.extendedAuditCapabilities,result.canonicalCounts.backlogTasks,result.canonicalCounts.acceptedBacklogTasks],[105,107,126,56]);
  assert.equal(result.currentReviewCounts.total,107);
  assert.match(result.reviewScope,/107-row dispositions retained/);
  const a11=result.capabilities.find(r=>r.id==="A11").currentScopeReview;
  assert.ok(a11.sourceRefs.includes("OPS05"));
  assert.ok(a11.sourceRefs.includes("OPS03WINDOW"));
  assert.match(a11.currentScope,/100,003-row chunk/);
  assert.match(a11.limitations,/old\/new AIP runtime contract coexistence/);
  assert.match(a11.limitations,/no current MySQL binary rerun/);
  assert.equal(a11.adapters.mariadb114,"NO_MARIADB_SERVICE_CLAIM");
  const b01=result.capabilities.find(r=>r.id==="B01").currentScopeReview;
  assert.ok(b01.sourceRefs.includes("SEC08"));
  assert.match(b01.currentScope,/signed real Keycloak 26.2.5/);
  assert.match(b01.limitations,/No all-provider/);
  const k01=result.capabilities.find(r=>r.id==="K01").currentScopeReview;
  assert.ok(k01.sourceRefs.includes("SEC08"));
  assert.match(k01.limitations,/No generic OTP/);
  assert.equal(k01.classification,"DOCUMENTED_PATH_NOT_COMPLETE_EXECUTION");
  for (const [id,classification] of [["J06","UNVERIFIED"],["J09","CANDIDATE_OR_TOOL_ONLY"],["J10","DOCUMENTED_PATH_NOT_COMPLETE_EXECUTION"]]) {
    const row=result.capabilities.find(r=>r.id===id).currentScopeReview;
    assert.equal(row.classification,classification); assert.ok(row.sourceRefs.includes("DX07REVIEW")); assert.deepEqual(row.ledgerEvidenceIds,[]);
  }
  assert.match(result.capabilities.find(r=>r.id==="J06").currentScopeReview.limitations,/model-token metric unavailable/);
  assert.match(result.capabilities.find(r=>r.id==="J10").currentScopeReview.currentScope,/two-agent author study both 18\/18/);
  assert.deepEqual(result.currentReviewCounts.byDisposition,{BOUNDED_EXECUTED:76,EXPLICITLY_EXCLUDED_GENERIC_SCOPE:3,UNVERIFIED:10,CANDIDATE_OR_TOOL_ONLY:4,DOCUMENTED_PATH_NOT_COMPLETE_EXECUTION:14});
  assert.ok(result.capabilities.every(r=>r.productSupport==="not_assessed_by_this_report"));
  assert.deepEqual(result.tasks,base.tasks);
  assert.equal(result.officialSupportAudit.total,19);
  assert.equal(Object.values(result.currentReviewCounts.exclusiveLevelShape).reduce((a,b)=>a+b,0),107);
});
test("no duplicate or missing or renamed IDs", () => {
  const a=fresh(); a.rows.push(a.rows[0]); assert.throws(()=>joinReview(base,a),/duplicate/);
  const b=fresh(); b.rows.pop(); assert.throws(()=>joinReview(base,b),/Missing/);
  const c=fresh(); c.rows[0].feature="renamed"; assert.throws(()=>joinReview(base,c),/relabeled/);
});
test("no invented stale evidence or unsupported Level promotion", () => {
  const a=fresh(); a.rows[0].ledgerEvidenceIds.push("V99"); assert.throws(()=>joinReview(base,a),/fabricated/);
  const b=fresh(); b.rows.find(r=>r.id==="B03").levelOfBoundedPath=["L1"]; assert.throws(()=>joinReview(base,b),/Unsupported level/);
  const c=fresh(); c.rows[0].sourceRefs.push("UNKNOWN"); assert.throws(()=>joinReview(base,c),/Unknown review source/);
});
test("false MariaDB service or Python realtime claims are not silently accepted", () => {
  const a=fresh(); a.rows[0].adapters.mariadb114="FULL_SERVICE"; assert.throws(()=>joinReview(base,a),/Invalid adapter scope/);
  const b=fresh(); b.rows[0].sdk.Python="FULL_PARITY"; assert.throws(()=>joinReview(base,b),/Invalid SDK scope/);
  const h=joinReview(base,review).capabilities.find(r=>r.id==="H02").currentScopeReview;
  assert.equal(h.sdk.Python,"QUERY_SSE_BOUNDED_NATIVE_CALLER_VALIDATOR");
  const h07=joinReview(base,review).capabilities.find(r=>r.id==="H07").currentScopeReview;
  assert.equal(h07.sdk.TypeScript,"EVENT_RECONNECT_OPT_IN_PORTABLE"); assert.equal(h07.sdk.Python,"EVENT_RECONNECT_OPT_IN_PORTABLE"); assert.equal(h07.classification,"DOCUMENTED_PATH_NOT_COMPLETE_EXECUTION");
  assert.ok(h.sourceRefs.includes("PYREADSSE"));
  assert.equal(joinReview(base,review).capabilities.find(r=>r.id==="H01").currentScopeReview.sdk.Python,"QUERY_WS_BOUNDED_NATIVE_INJECTED_ADAPTER");
  assert.equal(joinReview(base,review).capabilities.find(r=>r.id==="H01").currentScopeReview.sdk.TypeScript,"QUERY_WS_BOUNDED_NATIVE_GENERATED_CLIENT");
  assert.equal(h.adapters.mysql84Feature,"EXCLUDED_PATH");
});
test("planner/tool or unverified rows cannot inflate actual runtime or SDK counts", () => {
  for (const [id, mutate] of [
    ["D10", r=>{r.adapters.postgres17="ACTUAL_PG17_BOUNDED_PATH";}],
    ["D11", r=>{r.adapters.mysql84Feature="MYSQL_8_4_FEATURE_BOUNDED_PATH_ACTUAL";}],
    ["B10", r=>{r.adapters.mariadb114="MARIADB_11_4_STORE_OR_FENCE_ONLY";}],
    ["B06", r=>{r.sdk.TypeScript="ACTUAL_BOUNDED_GENERATED_OR_INSTALLED_CLIENT";}],
    ["J09", r=>{r.sdk.Python="ACTUAL_SDK_CACHE";}],
    ["J09", r=>{r.sdk.Python="QUERY_SSE_BOUNDED_NATIVE_CALLER_VALIDATOR";}],
    ["J09", r=>{r.sdk.TypeScript="QUERY_WS_BOUNDED_NATIVE_GENERATED_CLIENT";}],
    ["J09", r=>{r.sdk.Python="QUERY_WS_BOUNDED_NATIVE_INJECTED_ADAPTER";}]
  ]) {
    const v=fresh(); mutate(v.rows.find(r=>r.id===id));
    assert.throws(()=>joinReview(base,v),/Non-runtime disposition claims actual product execution/);
  }
  // Exclusion of generic event ordering does not deny its bounded lower-level paths.
  const e09=joinReview(base,review).capabilities.find(r=>r.id==="E09").currentScopeReview;
  assert.equal(e09.classification,"EXPLICITLY_EXCLUDED_GENERIC_SCOPE");
  assert.equal(e09.adapters.postgres17,"ACTUAL_PG17_BOUNDED_PATH");
});
test("stale input blob fails before report join", async () => {
  await assert.rejects(()=>loadPinnedReport(file=>file===review.sources.MATRIX.path?Buffer.from("tampered"):read(file),review),/pin mismatch/);
});

test("all 40 exact source blobs are read, not only inputs to the old report", () => {
  const seen=[];
  const pins=readPinnedSources(file=>{seen.push(file);return read(file);},review);
  assert.equal(pins.size,40);
  assert.deepEqual([...seen].sort(),Object.values(review.sources).map(s=>s.path).sort());
});
test("stale non-matrix support, limits, SDK, receipts and report fail closed", async () => {
  for (const id of ["SUP","LIMIT","SDK","SEC09","REPORT","CHECK","OPS05","SEC08","DX07REVIEW","OPS03WINDOW","G01REVIEW","DX04REVIEW","G07REVIEW","PYREADSSE","OPS02REVIEW","TSQUERYWS","PYQUERYWS","OPS07TRACE","RT02REVIEW","PYEVREVIEW"]) {
    const target=review.sources[id].path;
    await assert.rejects(()=>loadPinnedReport(path=>path===target?Buffer.concat([read(path),Buffer.from("\nchanged")]):read(path),review),error=>error.message==="Exact source pin mismatch: "+target);
  }
});
test("missing/extra/source reassignment and traversal are refused before any source read", () => {
  const variants=[];
  const missing=fresh();delete missing.sources.SUP;variants.push(missing);
  const extra=fresh();extra.sources.OTHER=extra.sources.SUP;variants.push(extra);
  for(const path of ["../outside","/etc/passwd","product/../product/SUPPORT.md","product\\SUPPORT.md","product//SUPPORT.md","product/SDK.md"]) {
    const changed=fresh();changed.sources.SUP.path=path;variants.push(changed);
  }
  for (const variant of variants) {
    let reads=0;
    assert.throws(()=>readPinnedSources(()=>{reads++;return Buffer.from("");},variant),/source keys|source pin/);
    assert.equal(reads,0);
  }
});
test("repo-root reader accepts regular files and refuses traversal, symlinked ancestor/file and directory", () => {
  const root=mkdtempSync(join(tmpdir(),"aip-g07-pins-"));
  try {
    mkdirSync(join(root,"product"));
    writeFileSync(join(root,"product","SUPPORT.md"),"synthetic");
    symlinkSync(join(root,"product"),join(root,"alias"));
    symlinkSync(join(root,"product","SUPPORT.md"),join(root,"linked.md"));
    const read=createRepoReader(root);
    assert.equal(read("product/SUPPORT.md").toString(),"synthetic");
    assert.throws(()=>read("../outside"),/Noncanonical/);
    assert.throws(()=>read("/etc/passwd"),/Noncanonical/);
    assert.throws(()=>read("product/../linked.md"),/Noncanonical/);
    assert.throws(()=>read("alias/SUPPORT.md"),/Symlinked/);
    assert.throws(()=>read("linked.md"),/Symlinked/);
    assert.throws(()=>read("product"),/Nonregular/);
  } finally {rmSync(root,{recursive:true,force:true});}
});
