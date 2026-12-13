import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

function unique(ids, kind) {
  const seen = new Set();
  for (const id of ids) {
    if (seen.has(id)) throw new Error(`duplicate ${kind}: ${id}`);
    seen.add(id);
  }
  return seen;
}

// Validate the mapping structure, not feature implementation or runtime evidence.
export function validateCrosswalk(matrix, backlog, crosswalk) {
  const matrixRows = [...matrix.matchAll(/^\| ([A-J]\d{2}) \| ([^|]+) \|/gm)];
  const legacy = unique(matrixRows.map(m => m[1]), "legacy ID");
  const legacyNames = new Map(matrixRows.map(([, id, name]) => [id, name.trim()]));
  const tasks = unique([...backlog.matchAll(/^- \[[ x]\] \*\*([A-Z]+-\d+) /gm)].map(m => m[1]), "task ID");
  const rows = [...crosswalk.matchAll(/^\| ([A-J]\d{2}) \| ([^|]+) \| ([^|]+) \|/gm)];
  const mapped = unique(rows.map(m => m[1]), "crosswalk ID");
  if (legacy.size !== 105 || tasks.size !== 126) throw new Error("baseline denominator changed; review the mapping");
  for (const id of legacy) if (!mapped.has(id)) throw new Error(`missing mapping: ${id}`);
  const linked = new Set();
  for (const [, id, name, references] of rows) {
    if (!legacy.has(id)) throw new Error(`unknown legacy ID: ${id}`);
    if (legacyNames.get(id) !== name.trim()) throw new Error(`capability name mismatch: ${id}`);
    const refs = unique(references.trim().split(/,\s*/u), `reference in ${id}`);
    for (const ref of refs) {
      if (!tasks.has(ref)) throw new Error(`unknown task: ${id} -> ${ref}`);
      linked.add(ref);
    }
  }
  return { legacy: legacy.size, tasks: tasks.size, mapped: mapped.size, linkedTasks: linked.size, unlinkedTasks: [...tasks].filter(id => !linked.has(id)) };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const read = name => readFileSync(new URL(name, import.meta.url), "utf8");
  console.log(JSON.stringify(validateCrosswalk(read("capability-matrix.md"), read("framework-completeness-checklist-2026-12-06.md"), read("capability-crosswalk-2026-12-08.md")), null, 2));
}
