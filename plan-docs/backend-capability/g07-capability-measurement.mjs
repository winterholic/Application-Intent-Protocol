// Read-only G07 report: static reviewed links, not an execution or release verdict.
import { createHash } from "node:crypto";
import { fileURLToPath, pathToFileURL } from "node:url";
import { createRepoReader, loadPinnedReport, joinReview } from "./current-capability-scope-report.mjs";
const DIR = "plan-docs/backend-capability/";
const FIX = "product/tests/fixtures/expr-apps/";
const SNAP = DIR + "g01-review-63f80f64/";
const expectedPaths = Object.freeze([
  "plan-docs/backend-capability/g01-review-63f80f64/batch-provenance.json",
  "plan-docs/backend-capability/g01-review-63f80f64/group-provenance.json",
  "plan-docs/backend-capability/g01-review-63f80f64/per-id-map.json",
  "plan-docs/backend-capability/scenarios.md",
  "product/tests/fixtures/expr-apps/community/community.aip",
  "product/tests/fixtures/expr-apps/community/scenario.py",
  "product/tests/fixtures/expr-apps/community/scenario.ts",
  "product/tests/fixtures/expr-apps/lib/required-scenarios.mjs",
  "product/tests/fixtures/expr-apps/orders/orders.current.aip",
  "product/tests/fixtures/expr-apps/orders/orders.target-b.aip",
  "product/tests/fixtures/expr-apps/orders/orders.target.aip",
  "product/tests/fixtures/expr-apps/orders/scenario.current.ts",
  "product/tests/fixtures/expr-apps/orders/scenario.target-a.ts",
  "product/tests/fixtures/expr-apps/orders/scenario.target-b.ts",
  "product/tests/fixtures/expr-apps/run.mjs",
  "product/tests/fixtures/expr-apps/saas/scenario.py",
  "product/tests/fixtures/expr-apps/saas/scenario.ts",
  "product/tests/fixtures/expr-apps/saas/workspace.aip",
  "product/tests/fixtures/expr-apps/storefront/scenario.ts",
  "product/tests/fixtures/expr-apps/storefront/storefront.aip",
  "product/tests/fixtures/expr-apps/teamdocs/scenario.ts",
  "product/tests/fixtures/expr-apps/teamdocs/teamdocs.aip"
]);
const same = (a,b) => JSON.stringify([...a].sort()) === JSON.stringify([...b].sort());
const sha = x => typeof x === "string" && /^[0-9a-f]{40}$/.test(x);
const str = x => typeof x === "string" && x.trim().length > 0;
const need = (ok,msg) => { if (!ok) throw new Error(msg); };
const inc = (m,k) => { m[k] = (m[k] ?? 0) + 1; };
const hash = b => createHash("sha1").update("blob "+b.length+"\0").update(b).digest("hex");
const unique = values => Array.isArray(values) && values.length === new Set(values).size;
const object = v => v && typeof v === "object" && !Array.isArray(v);
function indexed(rows,key,label) {
  need(Array.isArray(rows),"Missing "+label+" array");
  const m = new Map();
  for(const row of rows) { const id=row?.[key]; need(str(id)&&!m.has(id),"Duplicate or invalid "+label+" ID: "+id); m.set(id,row); }
  return m;
}
function knownIds(values,known,label,nonempty=true) {
  need(unique(values)&&(!nonempty||values.length>0)&&values.every(v=>known.has(v)), "Unknown, duplicate or empty "+label);
}

export function readReviewedSources(read,manifest) {
  need(manifest?.schemaVersion===1 && sha(manifest.reviewBasis) && object(manifest.pins)
    && same(Object.keys(manifest.pins),expectedPaths), "Missing or unexpected G07 source pins");
  for(const p of expectedPaths) need(sha(manifest.pins[p]),"Invalid G07 pin: "+p);
  const result=new Map();
  for(const p of expectedPaths) {
    const b=read(p); need(Buffer.isBuffer(b)&&hash(b)===manifest.pins[p],"Exact G07 source pin mismatch: "+p); result.set(p,b.toString("utf8"));
  }
  return result;
}
export function parseRequired(source) {
  // This file is a pinned JSON-compatible literal, never dynamically imported/executed.
  const match=source.match(/^export const requiredScenarios = (\{[\s\S]*?\});\s*$/m);
  need(match,"Required scenario manifest format changed; review needed");
  const unitNames=[...match[1].matchAll(/^\s*"([^"]+)": \[/gm)].map(m=>m[1]);
  const result=JSON.parse(match[1]);
  need(object(result)&&Object.keys(result).length>0&&unique(unitNames)&&same(unitNames,Object.keys(result)),"Missing or duplicate required fixture unit");
  for(const [k,v] of Object.entries(result)) need(str(k)&&unique(v)&&v.length>0&&v.every(str),"Duplicate/invalid required scenario: "+k);
  return result;
}
export function parseRunnerUnits(source) {
  const match=source.match(/^const units = \[\n([\s\S]*?)^\];/m);
  need(match,"Fixture runner units format changed; review needed");
  const rows=[];
  for(const line of match[1].split("\n").map(s=>s.trim()).filter(s=>s&&!s.startsWith("//"))) {
    const m=line.match(/^\{ app: "([a-z-]+)", lang: "(ts|py)", (?:(?:label: "([a-z/-]+)", )?)definition: "([a-z.-]+\.aip)", scenario: "([a-z.-]+\.(?:ts|py))"(?:, workers: true)? \},$/);
    need(m,"Unrecognized runner unit declaration; review needed");
    const [,app,lang,label,definition,scenario]=m;
    rows.push({label:label??(app+"/"+lang),definition:FIX+app+"/"+definition,scenarioSource:FIX+app+"/"+scenario});
  }
  return indexed(rows,"label","runner unit");
}
export function parseInvocationNames(source) {
  const calls=source.split(/\r?\n/).filter(line=>/^\s*(?:await )?scenario\s*\(/.test(line));
  const names=calls.map(line=>{
    const m=line.match(/^\s*(?:await )?scenario\("([^"\r\n]+)",/);
    need(m,"Nonliteral scenario invocation; review needed"); return m[1];
  });
  need(unique(names)&&names.length>0,"Missing or duplicate literal fixture invocation");
  return names;
}
export function denominator(rows) {
  const exclusive={native_only_bounded_path:0,declarative_highest_observed_bounded_path:0,extension_highest_observed_bounded_path:0,documented_incomplete:0,candidate_or_tool_only:0,unsupported_explicit_generic_scope:0,unverified:0};
  const overlappingAll={L1:0,L2:0,L3:0,L4:0}, overlappingExecuted={L1:0,L2:0,L3:0,L4:0};
  const nonexecuted={DOCUMENTED_PATH_NOT_COMPLETE_EXECUTION:"documented_incomplete",CANDIDATE_OR_TOOL_ONLY:"candidate_or_tool_only",EXPLICITLY_EXCLUDED_GENERIC_SCOPE:"unsupported_explicit_generic_scope",UNVERIFIED:"unverified"};
  const byId={};
  for(const row of rows) {
    const r=row.currentScopeReview, levels=r.levelOfBoundedPath;
    need(str(row.id)&&!Object.hasOwn(byId,row.id),"Duplicate capability ID: "+row.id);
    need(unique(levels)&&levels.every(l=>Object.hasOwn(overlappingAll,l)),"Invalid bounded Level: "+row.id);
    need(r.classification==="BOUNDED_EXECUTED"||Object.hasOwn(nonexecuted,r.classification),"Unknown disposition: "+row.id);
    for(const l of levels) inc(overlappingAll,l);
    let group;
    if(r.classification==="BOUNDED_EXECUTED") {
      need(levels.length>0,"Bounded executed row lacks observed Level: "+row.id);
      for(const l of levels) inc(overlappingExecuted,l);
      group=levels.includes("L4")?"extension_highest_observed_bounded_path":levels.some(l=>l==="L2"||l==="L3")?"declarative_highest_observed_bounded_path":"native_only_bounded_path";
    } else {
      group=nonexecuted[r.classification];
      need(r.classification==="DOCUMENTED_PATH_NOT_COMPLETE_EXECUTION"||levels.length===0,"Non-path row claims observed Level: "+row.id);
    }
    inc(exclusive,group); byId[row.id]=group;
  }
  need(Object.values(exclusive).reduce((a,b)=>a+b,0)===rows.length,"Exclusive denominator mismatch");
  return {exclusive,overlappingAll,overlappingExecuted,byId};
}
export function buildMeasurement(scope,manifest,source) {
  // Current scope data has already passed canonical report source pin validation.
  const ids=indexed(scope.capabilities,"id","capability"), taskMap=indexed(scope.tasks,"id","WBS task");
  const groups=indexed(scope.evidenceGroups,"id","evidence group");
  need(ids.size===scope.canonicalCounts.extendedAuditCapabilities && ids.size===107 && taskMap.size===scope.canonicalCounts.backlogTasks,"Missing capability/WBS IDs");
  const observed=denominator(scope.capabilities);
  for(const l of Object.keys(observed.overlappingAll)) need((scope.currentReviewCounts.levelMembership[l]??0)===observed.overlappingAll[l],"Canonical Level membership mismatch: "+l);
  const snapshot=JSON.parse(source.get(SNAP+"per-id-map.json"));
  const provenance=JSON.parse(source.get(SNAP+"group-provenance.json"));
  const batches=JSON.parse(source.get(SNAP+"batch-provenance.json"));
  need(object(snapshot.byId)&&same(Object.keys(snapshot.byId),[...ids.keys()]),"G01 snapshot ID mismatch");
  need(same(Object.keys(provenance),[...groups.keys()]),"G01 group provenance mismatch");
  const batchIds=new Map();
  for(const [batchId,batch] of Object.entries(batches)) {
    knownIds(batch.ids,ids,"independent reconciliation IDs");
    for(const id of batch.ids){need(!batchIds.has(id),"Duplicate G01 batch row: "+id); batchIds.set(id,batchId);}
  }
  const historic=indexed(manifest.historicalScenarios,"id","historical scenario");
  const headings=[...source.get(DIR+"scenarios.md").matchAll(/^## ([A-F]) — (.+)$/gm)].map(m=>[m[1],m[2]]);
  need(unique(headings.map(h=>h[0]))&&same(headings.map(h=>h[0]),[...historic.keys()])&&headings.length===6,"Missing or duplicate canonical historical scenario");
  const historicalRows=[], byHistorical=new Map([...ids.keys()].map(id=>[id,[]]));
  for(const [id,heading] of headings) {
    const s=historic.get(id);
    need(s.heading===heading&&str(s.limitations),"Wrong historical scenario heading/limit: "+id);
    knownIds(s.relevantCapabilityIds,ids,"historical scenario capability links");
    historicalRows.push({...s,source:DIR+"scenarios.md",sourceBlob:manifest.pins[DIR+"scenarios.md"],linkKind:"HISTORICAL_SCOPE_RELEVANCE_ONLY"});
    for(const cap of s.relevantCapabilityIds) byHistorical.get(cap).push(id);
  }
  const required=parseRequired(source.get(FIX+"lib/required-scenarios.mjs"));
  const runner=parseRunnerUnits(source.get(FIX+"run.mjs"));
  const units=indexed(manifest.fixtureUnits,"label","fixture unit");
  need(same(Object.keys(required),[...runner.keys()])&&same([...units.keys()],[...runner.keys()]),"Missing or unexpected fixture unit");
  const fixtureRows=[], byFixture=new Map([...ids.keys()].map(id=>[id,[]]));
  for(const [label,names] of Object.entries(required)) {
    const u=units.get(label),r=runner.get(label);
    need(u.definition===r.definition && u.scenarioSource===r.scenarioSource && source.has(u.definition)&&source.has(u.scenarioSource)&&str(u.limitations),"Fixture definition/source/link mismatch: "+label);
    knownIds(u.historicalScenarioIds,historic,"fixture historical scenario links",false);
    const literal=parseInvocationNames(source.get(u.scenarioSource));
    need(JSON.stringify(literal)===JSON.stringify(names),"Required/source invocation mismatch: "+label);
    const invocations=indexed(u.invocations,"name","fixture invocation");
    need(same([...invocations.keys()],names),"Missing/unexpected fixture scenario linkage: "+label);
    const linked=names.map(name=>{
      const x=invocations.get(name);
      knownIds(x.relevantCapabilityIds,ids,"fixture capability links");
      need(!Object.hasOwn(x,"status")&&!Object.hasOwn(x,"passed"),"Fixture source link must not include execution claim");
      if(Object.hasOwn(x,"limitation"))need(str(x.limitation),"Invalid fixture limitation");
      for(const cap of x.relevantCapabilityIds) byFixture.get(cap).push({unit:label,name});
      return {name,relevantCapabilityIds:x.relevantCapabilityIds,limitation:x.limitation??null,executionState:"SOURCE_DECLARED_ONLY_NOT_EXECUTED_BY_REPORT"};
    });
    fixtureRows.push({label,definition:u.definition,definitionBlob:manifest.pins[u.definition],scenarioSource:u.scenarioSource,scenarioBlob:manifest.pins[u.scenarioSource],historicalScenarioIds:u.historicalScenarioIds,limitations:u.limitations,invocations:linked});
  }
  const linkGaps=indexed(manifest.unlinkedCapabilityScenarios,"id","unlinked capability");
  const expectedGaps=[...ids.keys()].filter(id=>!byHistorical.get(id).length&&!byFixture.get(id).length);
  need(same(expectedGaps,[...linkGaps.keys()])&&[...linkGaps.values()].every(g=>str(g.reason)),"Missing/duplicate/overlapping explicit scenario gap");
  const capabilities=[];
  for(const [id,row] of ids) {
    const s=row.currentScopeReview,old=snapshot.byId[id];
    need(old.feature===row.auditFeature&&same(old.currentWbs,row.currentTaskIds),"Stale G01 capability mapping: "+id);
    knownIds(row.currentTaskIds,taskMap,"current WBS task links");
    knownIds(row.auditEvidenceIds,groups,"historical evidence groups",false);
    const hasOld=row.auditEvidenceIds.length>0;
    let location;
    if(hasOld) {
      need(same(old.evidence.groups,row.auditEvidenceIds)&&row.auditEvidenceIds.every(g=>Array.isArray(provenance[g]?.pathPins)&&provenance[g].pathPins.length>0&&provenance[g].pathPins.every(p=>str(p.path)&&sha(p.current)&&sha(p.historical))),"Missing reviewed historical product/test paths: "+id);
      location={historicalGroupIds:row.auditEvidenceIds,source:SNAP+"group-provenance.json"};
    } else {
      need(batchIds.has(id)&&batchIds.get(id)===old.evidence.batch&&Array.isArray(old.evidence.sourceTestPins)&&old.evidence.sourceTestPins.length>0&&old.evidence.sourceTestPins.every(p=>str(p.path)&&sha(p.current)),"Missing bounded independent review paths: "+id);
      location={independentReviewBatch:old.evidence.batch,productTestPaths:old.evidence.sourceTestPins};
    }
    const historicalScenarioIds=byHistorical.get(id),fixtureInvocations=byFixture.get(id);
    capabilities.push({
      id,feature:row.auditFeature,currentWbs:row.currentTaskIds.map(t=>({id:t,state:taskMap.get(t).acceptanceState})),
      scope:s.currentScope,limitation:s.limitations,classification:s.classification,
      levelOfBoundedPath:s.levelOfBoundedPath,exclusiveMeasurementBucket:observed.byId[id],
      adapters:s.adapters,sdk:s.sdk,existingPartialEvidenceGroups:row.auditEvidenceIds,
      currentSourceReferences:Object.fromEntries(s.sourceRefs.map(key=>[key,scope.sources[key]])),
      productTestLocationAtG01Review:location,locationReviewBasis:snapshot.reviewBasis.commit,
      historicalScenarioIds,fixtureInvocations,scenarioGap:linkGaps.get(id)?.reason??null,scenarioLinkState:historicalScenarioIds.length||fixtureInvocations.length?"REVIEWED_RELEVANCE_ONLY":"NO_DIRECT_SCENARIO_LINK_REVIEWED",
      productSupport:row.productSupport
    });
  }
  const invocations=fixtureRows.reduce((n,u)=>n+u.invocations.length,0);
  return {
    schemaVersion:1,kind:"READ_ONLY_MEASUREMENT_OF_REVIEWED_SCOPE_NOT_EXECUTION_OR_SUPPORT",
    currentScopeReviewBasis:{base:scope.reviewBase,tree:scope.reviewTree,canonicalCounts:scope.canonicalCounts},
    scenarioLinkReviewBasis:manifest.reviewBasis,g01LocationReviewBasis:snapshot.reviewBasis.commit,
    denominators:{
      capabilityRows:ids.size,exclusive:observed.exclusive,
      exclusiveRule:"Bounded executed only: L1 only=native; highest observed L2/L3=declarative/spec; any L4=extension. This measures reviewed path shape, not the minimum necessary Level or complete feature support. All other dispositions stay separate; explicit exclusion is not synonymous with unverified.",
      overlappingLevelMembershipAllRows:observed.overlappingAll,
      overlappingLevelMembershipBoundedExecutedOnly:observed.overlappingExecuted,
      overlapRule:"A row may count at several Levels; do not add membership counts to obtain a support denominator.",
      canonicalReviewCounts:scope.currentReviewCounts,formalSupportAudit:scope.officialSupportAudit,
      historicalScenarioCount:historicalRows.length,fixtureUnitCount:fixtureRows.length,declaredFixtureInvocations:invocations,
      fixtureExecutionMeasurement:"NOT_MEASURED_BY_THIS_REPORT",
      auditRowsWithHistoricalScenarioLink:capabilities.filter(r=>r.historicalScenarioIds.length).length,
      auditRowsWithFixtureInvocationLink:capabilities.filter(r=>r.fixtureInvocations.length).length,
      auditRowsWithNoDirectReviewedScenarioLink:capabilities.filter(r=>!r.historicalScenarioIds.length&&!r.fixtureInvocations.length).length
    },
    pinnedScenarioSources:manifest.pins,historicalScenarios:historicalRows,fixtureUnits:fixtureRows,explicitScenarioGaps:[...linkGaps.values()],locationGroupProvenance:provenance,independentReviewBatches:batches,capabilities
  };
}

if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href) {
  try {
    need(process.argv.length===2,"Usage: node g07-capability-measurement.mjs");
    const read=createRepoReader(fileURLToPath(new URL("../../",import.meta.url)));
    const review=JSON.parse(read(DIR+"current-capability-scope.json").toString("utf8"));
    const manifest=JSON.parse(read(DIR+"g07-scenario-links.json").toString("utf8"));
    const source=readReviewedSources(read,manifest),scope=joinReview(await loadPinnedReport(read,review),review);
    console.log(JSON.stringify(buildMeasurement(scope,manifest,source),null,2));
  } catch(e) { console.error(e.message); process.exitCode=1; }
}
