import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";
import { validateCrosswalk } from "./check-crosswalk.mjs";

const validStates = new Set(["OPEN", "IN_PROGRESS", "IMPLEMENTED_UNVERIFIED", "BLOCKED_DECISION", "BLOCKED_ENV", "VERIFIED_PENDING_REVIEW", "DONE", "RESOLVED_BY_DESIGN"]);

const closedStates = new Set(["DONE", "RESOLVED_BY_DESIGN"]);

function breakdown(tasks) {
  const counts = Object.fromEntries([...validStates].map(state => [state, 0]));
  for (const task of tasks) counts[task.status]++;
  const closed = counts.DONE + counts.RESOLVED_BY_DESIGN;
  return { total: tasks.length, closed, remaining: tasks.length - closed, counts };
}

function groupBy(tasks, key) {
  const groups = new Map();
  for (const task of tasks) {
    const value = task[key];
    if (!groups.has(value)) groups.set(value, []);
    groups.get(value).push(task);
  }
  return Object.fromEntries([...groups].sort(([a], [b]) => a.localeCompare(b, "en")).map(([name, rows]) => [name, breakdown(rows)]));
}

// Progress is a task ledger, not a measured product-support percentage.
export function summarize(matrix, backlog, crosswalk) {
  const mapping = validateCrosswalk(matrix, backlog, crosswalk);
  const tasks = [...backlog.matchAll(/^- \[([ x])\] \*\*([A-Z]+-\d+) \[(P[0-3])\] (.*?)\*\*/gm)].map(([, mark, id, priority, title]) => {
    const status = title.match(/\[([A-Z_]+)\]$/u)?.[1] ?? "OPEN";
    if (!validStates.has(status)) throw new Error(`unknown state: ${id} ${status}`);
    if ((mark === "x") !== closedStates.has(status)) {
      throw new Error(`checkbox/status mismatch: ${id}`);
    }
    return { id, group: id.split("-")[0], priority, status, title: title.replace(/ \[[A-Z_]+\]$/u, "") };
  });
  if (tasks.length !== mapping.tasks) throw new Error("task state parser omitted rows");
  const totals = breakdown(tasks);
  const byId = new Map(tasks.map(task => [task.id, task]));
  const legacy = [...crosswalk.matchAll(/^\| ([A-J]\d{2}) \| ([^|]+) \| ([^|]+) \|/gm)].map(([, id, name, links]) => ({
    id, name: name.trim(), relatedTasks: links.trim().split(/,\s*/u).map(ref => ({ id: ref, status: byId.get(ref).status })),
    productSupport: "not_assessed_by_task_status"
  }));
  return {
    denominators: { historicalCapabilities: mapping.legacy, backlogTasks: mapping.tasks },
    counts: totals.counts, totals, byGroup: groupBy(tasks, "group"), byPriority: groupBy(tasks, "priority"),
    additionalTasks: mapping.unlinkedTasks, legacy, tasks,
    note: "Related work and completion are not a product support score; check adapter, SDK and exact-SHA runtime evidence separately."
  };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const read = name => readFileSync(new URL(name, import.meta.url), "utf8");
  const report = summarize(read("capability-matrix.md"), read("framework-completeness-checklist-2026-12-06.md"), read("capability-crosswalk-2026-12-08.md"));
  console.log(JSON.stringify(report, null, 2));
}
