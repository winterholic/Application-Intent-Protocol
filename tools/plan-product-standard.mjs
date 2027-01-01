// No network, writes, task-state changes or release actions.
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { buildQueue } from "./product-standard-queue.mjs";

const flags = process.argv.slice(2);
if (flags.some(flag=>!["--json","--frontier"].includes(flag)) || flags.length>1) {
  console.error("Usage: node tools/plan-product-standard.mjs [--json | --frontier]");
  process.exitCode=2;
} else {
  try {
    const auditPath=fileURLToPath(new URL("./audit-product-standard.mjs",import.meta.url));
    const result=spawnSync(process.execPath,[auditPath,"--json","--self-test"],{encoding:"utf8",maxBuffer:8*1024*1024,timeout:30000});
    if(result.error || result.status!==0) throw new Error("Structural audit failed: "+(result.error?.message || result.stderr || result.stdout || result.status));
    const queue=buildQueue(JSON.parse(result.stdout));
    if(flags.includes("--json")) console.log(JSON.stringify(queue,null,2));
    else {
      console.log(queue.disclaimer);
      console.log("Tasks: "+queue.taskCount+"; open P0: "+queue.openP0.length);
      console.log("Dependency-ready: "+queue.workFrontier.dependencyReady.join(", "));
      console.log("Parallel investigation (acceptance prerequisites unresolved): "+queue.workFrontier.investigateInParallel.length);
      console.log("Root prerequisites and downstream open P0 (overlapping counts):");
      for (const root of queue.workFrontier.rootPrerequisites)
        console.log("  "+root.id+" ["+root.lane+"] "+root.downstreamOpenP0+" — "+queue.taskMap[root.id].title);
      if (flags.includes("--frontier")) {
        console.log("Explicitly blocked/deferred: "+JSON.stringify(queue.blocked));
        console.log("Completed tasks with outstanding prerequisites: "+JSON.stringify(queue.completedWithOutstandingPrerequisites));
      } else {
      console.log("Lanes: "+JSON.stringify(queue.byLane));
      for(const batch of queue.batches) {
        console.log("Batch "+batch.group+" ("+batch.taskIds.length+", P0 "+batch.p0+")");
        for(const id of batch.taskIds) {
          const task=queue.taskMap[id];
          console.log("  "+id+" ["+task.lane+"] "+task.title+" — "+task.acceptance+" / "+task.verification);
        }
      }
      console.log("Explicitly blocked/deferred: "+JSON.stringify(queue.blocked));
      console.log("Completed tasks with outstanding prerequisites: "+JSON.stringify(queue.completedWithOutstandingPrerequisites));
      }
    }
  } catch(error) {
    console.error(error.message);
    process.exitCode=1;
  }
}
