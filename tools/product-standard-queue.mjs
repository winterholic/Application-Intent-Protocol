// Read-only execution planning over the existing RC-01 structural audit.
function taskMetadata(item) {
  for(const key of ["title","acceptance","verification"])if(typeof item[key]!=="string"||item[key].trim()==="")throw new Error("Missing task metadata: "+item.id+" / "+key);
  return {title:item.title,acceptance:item.acceptance,verification:item.verification};
}
function taskMap(records) {
  return Object.fromEntries(records.map(row=>[row.id,{title:row.title,acceptance:row.acceptance,verification:row.verification,priority:row.priority,status:row.status,lane:row.lane,group:row.group,dependencies:row.dependencies,historicalIds:row.historicalIds,acceptanceBlockedBy:row.acceptanceBlockedBy,upstreamHardBlockers:row.upstreamHardBlockers,rootOutstandingPrerequisites:row.rootOutstandingPrerequisites,downstreamOpenP0:row.downstreamOpenP0,acceptanceDependenciesSatisfied:row.acceptanceDependenciesSatisfied}]));
}

export function buildQueue(audit) {
  if (!audit || !Array.isArray(audit.errors) || audit.errors.length || !Array.isArray(audit.items) || !audit.items.length)
    throw new Error("A successful, nonempty structural audit is required");
  const lanes = {
    BASELINE_REVIEW: "baseline", TODO: "implement", IN_PROGRESS: "implement",
    IMPLEMENTED_UNVERIFIED: "verify", VERIFIED_PENDING_REVIEW: "independent-review",
    STALE: "revalidate", BLOCKED_ENV: "blocked", BLOCKED_DECISION: "blocked",
    DONE: "done", DEFERRED_APPROVED: "deferred",
  };
  const groupFor = id => {
    const prefix = id.split("-")[0];
    const groups = {
      PHI:"A", CLEAN:"A", ARCH:"A", LANG:"B", DEFAULT:"B", SEC:"B", SDK:"B",
      AUTH:"C", HTTP:"C", DATA:"C", BIZ:"C", FLOW:"D", JOB:"D", INT:"D",
      FILE:"D", CACHE:"D", RT:"D", EXT:"D", AI:"E", DX:"E", OPS:"E", BENCH:"F", RC:"G",
    };
    return id === "RC-01" ? "A" : groups[prefix] ?? prefix;
  };
  const byId = new Map();
  for (const item of audit.items) {
    if (!item || typeof item.id !== "string" || !/^[A-Z]+-\d+$/.test(item.id) ||
        !["P0", "P1", "P2"].includes(item.priority) || !Object.hasOwn(lanes,item.status) ||
        !Array.isArray(item.dependencies) || item.dependencies.some(dep=>typeof dep!=="string") ||
        new Set(item.dependencies).size!==item.dependencies.length || byId.has(item.id))
      throw new Error("Invalid or duplicate task: "+String(item?.id));
    taskMetadata(item);
    byId.set(item.id,item);
  }
  const reverse = new Map([...byId.keys()].map(id=>[id,[]]));
  for (const item of byId.values()) for (const dep of item.dependencies) {
    if (!byId.has(dep)) throw new Error("Unknown dependency: "+item.id+" -> "+dep);
    if (item.priority==="P0" && byId.get(dep).priority!=="P0") throw new Error("Priority inversion: "+item.id+" -> "+dep);
    reverse.get(dep).push(item.id);
  }
  const memo = new Map(), active = new Set();
  function ancestors(id) {
    if (active.has(id)) throw new Error("Dependency cycle: "+id);
    if (memo.has(id)) return memo.get(id);
    active.add(id);
    const result = new Set();
    for (const dep of byId.get(id).dependencies) {
      result.add(dep);
      for (const ancestor of ancestors(dep)) result.add(ancestor);
    }
    active.delete(id); memo.set(id,result); return result;
  }
  const descendants = id => {
    const seen = new Set(), pending = [...reverse.get(id)];
    while (pending.length) {
      const next = pending.pop();
      if (seen.has(next)) continue;
      seen.add(next); pending.push(...reverse.get(next));
    }
    return seen;
  };
  const records = [...byId.values()].map(item=>{
    const upstream = [...ancestors(item.id)].sort();
    const outstanding = upstream.filter(id=>byId.get(id).status!=="DONE");
    const rootOutstandingPrerequisites = outstanding.filter(id=>[...ancestors(id)].every(ancestor=>byId.get(ancestor).status==="DONE"));
    const hardBlockers = outstanding.filter(id=>["blocked","deferred"].includes(lanes[byId.get(id).status]));
    const impact = [...descendants(item.id)].filter(id=>byId.get(id).priority==="P0" && byId.get(id).status!=="DONE").length;
    return {
      id:item.id, ...taskMetadata(item), priority:item.priority, status:item.status, lane:lanes[item.status], group:groupFor(item.id),
      dependencies:[...item.dependencies].sort(), historicalIds:[...(item.historicalIds??[])].sort(),
      acceptanceBlockedBy:outstanding, upstreamHardBlockers:hardBlockers, rootOutstandingPrerequisites, downstreamOpenP0:impact,
      acceptanceDependenciesSatisfied:outstanding.length===0,
    };
  });
  const rank = {revalidate:0,verify:1,"independent-review":2,implement:3,baseline:4,blocked:5,deferred:6,done:7};
  const compare = (a,b)=>a.priority.localeCompare(b.priority) ||
    Number(b.acceptanceDependenciesSatisfied)-Number(a.acceptanceDependenciesSatisfied) ||
    Number(a.upstreamHardBlockers.length>0)-Number(b.upstreamHardBlockers.length>0) ||
    b.downstreamOpenP0-a.downstreamOpenP0 || rank[a.lane]-rank[b.lane] || a.id.localeCompare(b.id);
  records.sort(compare);
  const actionable = records.filter(row=>!["blocked","done","deferred"].includes(row.lane));
  const batches = [...new Set(actionable.map(row=>row.group))].map(group=>{
    const items = actionable.filter(row=>row.group===group);
    return {group, taskIds:items.map(row=>row.id), p0:items.filter(row=>row.priority==="P0").length,
      dependencyReady:items.filter(row=>row.acceptanceDependenciesSatisfied).map(row=>row.id),
      investigateInParallel:items.filter(row=>!row.acceptanceDependenciesSatisfied).map(row=>row.id)};
  });
  const byLane = Object.fromEntries(Object.values(lanes).map(lane=>[lane,0]));
  for (const row of records) byLane[row.lane]++;
  const openP0 = records.filter(row=>row.priority==="P0" && row.status!=="DONE").map(row=>row.id);
  const workFrontier = {
    dependencyReady:actionable.filter(row=>row.acceptanceDependenciesSatisfied).map(row=>row.id),
    investigateInParallel:actionable.filter(row=>!row.acceptanceDependenciesSatisfied).map(row=>row.id),
    rootPrerequisites:records.filter(row=>row.status!=="DONE"&&row.acceptanceDependenciesSatisfied&&row.downstreamOpenP0>0).map(row=>({id:row.id,lane:row.lane,status:row.status,downstreamOpenP0:row.downstreamOpenP0})),
  };
  return {
    disclaimer:"Planning only; dependency readiness is not product acceptance. No state or release approval is granted.",
    taskCount:records.length, byLane, openP0, releaseBlockedByP0:openP0.length>0,
    completedWithOutstandingPrerequisites:records.filter(row=>row.lane==="done"&&!row.acceptanceDependenciesSatisfied).map(row=>({id:row.id,blockedBy:row.acceptanceBlockedBy})),
    reviewCandidates:actionable.filter(row=>row.lane==="independent-review"&&row.acceptanceDependenciesSatisfied).map(row=>row.id),
    blocked:records.filter(row=>["blocked","deferred"].includes(row.lane)).map(row=>({id:row.id,status:row.status})),
    workFrontier,batches,items:records,taskMap:taskMap(records),
  };
}
