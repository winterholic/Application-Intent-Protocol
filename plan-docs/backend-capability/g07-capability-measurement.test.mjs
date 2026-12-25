import test from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { createRepoReader, loadPinnedReport, joinReview } from "./current-capability-scope-report.mjs";
import { readReviewedSources, buildMeasurement, parseRequired, parseRunnerUnits, parseInvocationNames, denominator } from "./g07-capability-measurement.mjs";

const root=fileURLToPath(new URL("../../",import.meta.url)),read=createRepoReader(root);
const DIR="plan-docs/backend-capability/",FIX="product/tests/fixtures/expr-apps/";
const review=JSON.parse(read(DIR+"current-capability-scope.json").toString("utf8"));
const manifest=JSON.parse(read(DIR+"g07-scenario-links.json").toString("utf8"));
const scope=joinReview(await loadPinnedReport(read,review),review);
const sources=readReviewedSources(read,manifest);
const actual=()=>buildMeasurement(structuredClone(scope),structuredClone(manifest),new Map(sources));
const mutate=(callback,pattern)=>{
 const s=structuredClone(scope),m=structuredClone(manifest),r=new Map(sources);
 callback(s,m,r); assert.throws(()=>buildMeasurement(s,m,r),pattern);
};

test("real pinned report reconciles independent denominators without support inference",()=>{
 const r=actual(),d=r.denominators;
 assert.equal(r.capabilities.length,107);
 assert.equal(Object.values(d.exclusive).reduce((a,b)=>a+b,0),107);
 const n=scope.currentReviewCounts.byDisposition;
 assert.equal(d.exclusive.native_only_bounded_path+d.exclusive.declarative_highest_observed_bounded_path+d.exclusive.extension_highest_observed_bounded_path,n.BOUNDED_EXECUTED);
 assert.equal(d.exclusive.documented_incomplete,n.DOCUMENTED_PATH_NOT_COMPLETE_EXECUTION);
 assert.equal(d.exclusive.unsupported_explicit_generic_scope,n.EXPLICITLY_EXCLUDED_GENERIC_SCOPE);
 assert.equal(d.exclusive.unverified,n.UNVERIFIED);assert.equal(d.exclusive.candidate_or_tool_only,n.CANDIDATE_OR_TOOL_ONLY);
 assert.deepEqual(d.overlappingLevelMembershipAllRows,scope.currentReviewCounts.levelMembership);
 assert.equal(d.formalSupportAudit.total,19);
 assert.equal(d.canonicalReviewCounts.total,107);
 assert.equal(r.currentScopeReviewBasis.canonicalCounts.acceptedBacklogTasks,scope.canonicalCounts.acceptedBacklogTasks);
 assert.ok(r.capabilities.every(x=>x.productSupport==="not_assessed_by_this_report"));
});
test("actual historical six and fixture unit source names reconcile, not test passes",()=>{
 const r=actual(),d=r.denominators;
 assert.equal(d.historicalScenarioCount,6);assert.equal(d.fixtureUnitCount,9);
 const required=parseRequired(sources.get(FIX+"lib/required-scenarios.mjs"));
 assert.equal(d.declaredFixtureInvocations,Object.values(required).flat().length);
 assert.equal(d.fixtureExecutionMeasurement,"NOT_MEASURED_BY_THIS_REPORT");
 assert.ok(r.fixtureUnits.every(u=>u.invocations.every(x=>x.executionState==="SOURCE_DECLARED_ONLY_NOT_EXECUTED_BY_REPORT")));
 assert.ok(r.historicalScenarios.every(x=>x.linkKind==="HISTORICAL_SCOPE_RELEVANCE_ONLY"));
 const gap=r.fixtureUnits.find(x=>x.label==="orders/ts").invocations.find(x=>x.name==="workaround-price-forgery-is-accepted");
 assert.match(gap.limitation,/limitation reproduction/);
});
test("all rows have evidence location, WBS state and explicit scenario link state",()=>{
 const r=actual(),d=r.denominators;
 assert.ok(r.capabilities.every(x=>x.currentWbs.length&&x.currentSourceReferences&&x.productTestLocationAtG01Review&&x.locationReviewBasis));
 assert.ok(r.capabilities.every(x=>x.scenarioLinkState==="NO_DIRECT_SCENARIO_LINK_REVIEWED"?!x.fixtureInvocations.length&&!x.historicalScenarioIds.length:!!(x.fixtureInvocations.length||x.historicalScenarioIds.length)));
 assert.equal(r.capabilities.filter(x=>x.scenarioLinkState==="NO_DIRECT_SCENARIO_LINK_REVIEWED").length,d.auditRowsWithNoDirectReviewedScenarioLink);
 assert.equal(r.explicitScenarioGaps.length,d.auditRowsWithNoDirectReviewedScenarioLink);
 assert.ok(r.capabilities.every(x=>x.scenarioLinkState==="NO_DIRECT_SCENARIO_LINK_REVIEWED"?!!x.scenarioGap:x.scenarioGap===null));
 assert.equal(r.capabilities.filter(x=>x.existingPartialEvidenceGroups.length>0).length,81);
});
test("report deterministic",()=>assert.deepEqual(actual(),actual()));
test("duplicate capability ID rejected",()=>mutate(s=>s.capabilities.push(structuredClone(s.capabilities[0])),/Duplicate/));
test("missing capability ID rejected",()=>mutate(s=>s.capabilities.pop(),/Missing capability/));
test("unknown replacement capability rejected",()=>mutate(s=>s.capabilities[0].id="ZZ999",/G01 snapshot ID mismatch/));
test("duplicate or missing historical ID rejected",()=>{
 mutate((s,m)=>m.historicalScenarios.push(structuredClone(m.historicalScenarios[0])),/Duplicate/);
 mutate((s,m)=>m.historicalScenarios.pop(),/Missing or duplicate canonical/);
});
test("unknown historical capability link rejected",()=>mutate((s,m)=>m.historicalScenarios[0].relevantCapabilityIds.push("ZZ999"),/Unknown, duplicate/));
test("duplicate or missing fixture unit rejected",()=>{
 mutate((s,m)=>m.fixtureUnits.push(structuredClone(m.fixtureUnits[0])),/Duplicate/);
 mutate((s,m)=>m.fixtureUnits.pop(),/Missing or unexpected fixture unit/);
});
test("fixture definition reassignment rejected",()=>mutate((s,m)=>m.fixtureUnits[0].definition=m.fixtureUnits[2].definition,/Fixture definition/));
test("missing duplicate unexpected invocation linkage rejected",()=>{
 mutate((s,m)=>m.fixtureUnits[0].invocations.pop(),/Missing\/unexpected/);
 mutate((s,m)=>m.fixtureUnits[0].invocations.push(structuredClone(m.fixtureUnits[0].invocations[0])),/Duplicate/);
 mutate((s,m)=>m.fixtureUnits[0].invocations[0].name="invented",/Missing\/unexpected/);
});
test("unknown fixture capability and invented execution result rejected",()=>{
 mutate((s,m)=>m.fixtureUnits[0].invocations[0].relevantCapabilityIds.push("ZZ999"),/Unknown, duplicate/);
 mutate((s,m)=>m.fixtureUnits[0].invocations[0].status="PASS",/must not include execution claim/);
});
test("source literal scenario mismatch and duplicate declarations rejected",()=>{
 mutate((s,m,r)=>r.set(m.fixtureUnits[0].scenarioSource,r.get(m.fixtureUnits[0].scenarioSource).replace('scenario("session-actor-binding"','scenario("renamed"')),/Required\/source invocation mismatch/);
 assert.throws(()=>parseInvocationNames('scenario("a", f)\nscenario("a", f)'),/duplicate/);
 assert.throws(()=>parseInvocationNames('scenario(dynamicName, f)'),/Nonliteral/);
});
test("duplicate required unit keys or duplicate case names are refused",()=>{
 assert.throws(()=>parseRequired('export const requiredScenarios = {\n"x": ["a"],\n"x": ["b"]\n};'),/duplicate required fixture unit/);
 assert.throws(()=>parseRequired('export const requiredScenarios = {\n"x": ["a","a"]\n};'),/Duplicate\/invalid required scenario/);
});
test("missing/extra pin rejected before path reads",()=>{
 const m=structuredClone(manifest);delete m.pins[DIR+"scenarios.md"];
 let calls=0;
 assert.throws(()=>readReviewedSources(p=>{calls++;return read(p)},m),/Missing or unexpected/);
 assert.equal(calls,0);m.pins["outside.txt"]="a".repeat(40);
 assert.throws(()=>readReviewedSources(p=>{calls++;return read(p)},m),/Missing or unexpected/);assert.equal(calls,0);
});
test("stale fixture or historical source blob rejected",()=>{
 for(const path of [DIR+"scenarios.md",FIX+"storefront/storefront.aip",FIX+"lib/required-scenarios.mjs"])
 assert.throws(()=>readReviewedSources(p=>p===path?Buffer.concat([read(p),Buffer.from("\n")]):read(p),manifest),/Exact G07 source pin mismatch/);
});
test("invalid/unknown disposition and missing executed Level cannot inflate denominator",()=>{
 const c=structuredClone(scope.capabilities); c[0].currentScopeReview.levelOfBoundedPath=[];assert.throws(()=>denominator(c),/lacks observed Level/);
 c[0].currentScopeReview.classification="UNVERIFIED";c[0].currentScopeReview.levelOfBoundedPath=["L1"];assert.throws(()=>denominator(c),/Non-path row claims/);
 c[0].currentScopeReview.classification="SUPPORTED";assert.throws(()=>denominator(c),/Unknown disposition/);
});
test("highest observed bounded level is exclusive while all membership overlaps",()=>{
 const rows=[{id:"a",currentScopeReview:{classification:"BOUNDED_EXECUTED",levelOfBoundedPath:["L1","L3","L4"]}},{id:"b",currentScopeReview:{classification:"DOCUMENTED_PATH_NOT_COMPLETE_EXECUTION",levelOfBoundedPath:["L4"]}},{id:"c",currentScopeReview:{classification:"UNVERIFIED",levelOfBoundedPath:[]}}];
 const d=denominator(rows);assert.equal(d.exclusive.extension_highest_observed_bounded_path,1);assert.equal(d.exclusive.documented_incomplete,1);assert.equal(d.exclusive.unverified,1);assert.equal(d.overlappingAll.L4,2);assert.equal(d.overlappingExecuted.L4,1);
});

test("missing, duplicate, unknown or already-linked explicit gap rejected",()=>{
 mutate((s,m)=>m.unlinkedCapabilityScenarios.pop(),/Missing\/duplicate\/overlapping/);
 mutate((s,m)=>m.unlinkedCapabilityScenarios.push(structuredClone(m.unlinkedCapabilityScenarios[0])),/Duplicate/);
 mutate((s,m)=>m.unlinkedCapabilityScenarios[0].id="ZZ999",/Missing\/duplicate\/overlapping/);
 mutate((s,m)=>m.unlinkedCapabilityScenarios[0].id="A01",/Missing\/duplicate\/overlapping/);
});
