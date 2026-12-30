// G-07: join the existing historical matrix, crosswalk and canonical evidence
// ledger without assigning product support or task acceptance from partial links.
import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";
import { summarize as summarizeBacklog, summarizeAudit } from "./checklist-progress.mjs";
import { summarize as summarizeCrosswalk } from "./status-report.mjs";

const header = "ID,영역,기능,일반적인 구현 방식,제품 지원 상태(2026-10-09 감사),PoC 또는 실험 상태,감사 당시 표현 Level,목표 표준화 Level,프론트 표현 가능 여부(목표),서버 Specification 필요 여부(목표),JS/TS·Python 확장 필요 여부(목표),보안 및 실행 제약,제거 가능한 반복 구현(가설),참고 오픈소스,우선순위,표준화 근거".split(",");

// The canonical CSV has quoted commas. Reject malformed quoting, ragged rows,
// extra/duplicate IDs, and silent column drift before joining metadata.
export function parseCsv(source) {
  const records = [];
  let record = [], field = "", mode = "start";
  const endField = () => { record.push(field); field = ""; mode = "start"; };
  const endRecord = () => { endField(); records.push(record); record = []; };
  for (let i = 0; i < source.length; i++) {
    const c = source[i];
    if (mode === "quoted") {
      if (c === '"' && source[i + 1] === '"') { field += '"'; i++; }
      else if (c === '"') mode = "closed";
      else field += c;
    } else if (c === ",") {
      endField();
    } else if (c === "\r" || c === "\n") {
      if (c === "\r" && source[i + 1] === "\n") i++;
      endRecord();
    } else if (mode === "closed") {
      throw new Error("Unexpected character after closing CSV quote");
    } else if (c === '"') {
      if (mode !== "start") throw new Error("Quote in unquoted CSV field");
      mode = "quoted";
    } else {
      mode = "bare"; field += c;
    }
  }
  if (mode === "quoted") throw new Error("Unclosed CSV quote");
  if (record.length || field.length || mode !== "start") endRecord();
  return records;
}

function matrixMetadata(source, legacy) {
  const rows = parseCsv(source);
  if (JSON.stringify(rows.shift()) !== JSON.stringify(header)) throw new Error("Unexpected historical matrix header");
  const expected = new Map(legacy.map(({id, name}) => [id, name]));
  const mapped = new Map();
  for (const row of rows) {
    if (row.length !== header.length || row.some(cell => !cell.trim())) throw new Error("Ragged or empty historical matrix row");
    const [id, group, name, implementation, support, poc, level, targetLevel, frontend,
      spec, extension, security, repeatedCode, references, priority, rationale] = row;
    if (!expected.has(id) || mapped.has(id)) throw new Error("Unknown or duplicate historical matrix ID: " + id);
    if (group !== id[0] || name !== expected.get(id)) throw new Error("Historical matrix label mismatch: " + id);
    mapped.set(id, { group, name, implementation, historicalSupport: support, historicalPoc: poc,
      historicalLevel: level, targetLevel, frontend, spec, extension, security, repeatedCode,
      references, priority, rationale });
  }
  if (mapped.size !== expected.size) throw new Error("Missing historical matrix ID");
  return mapped;
}

export function buildReport({matrixCsv, matrixMarkdown, backlog, crosswalk}) {
  const legacy = summarizeCrosswalk(matrixMarkdown, backlog, crosswalk);
  const current = summarizeBacklog(backlog);
  const audit = summarizeAudit(backlog, current.items);
  const metadata = matrixMetadata(matrixCsv, legacy.legacy);
  const tasks = new Map(current.items.map(task => [task.id, task]));
  const legacyById = new Map(legacy.legacy.map(row => [row.id, row]));
  for (const task of legacy.tasks) {
    if (tasks.get(task.id)?.state !== task.status) throw new Error("Backlog state mismatch: " + task.id);
  }
  if (tasks.size !== legacy.tasks.length) throw new Error("Backlog denominator mismatch");

  const auditById = new Map(audit.rows.map(row => [row.id, row]));
  for (const id of metadata.keys()) {
    if (!auditById.has(id)) throw new Error("Historical capability missing in current audit: " + id);
  }
  const extraAuditIds = [...auditById.keys()].filter(id => !metadata.has(id)).sort();
  const rows = audit.rows.map(row => {
    const historical = metadata.get(row.id) ?? null; // K01/02 have no original CSV row.
    const historicalTaskIds = legacyById.get(row.id)?.relatedTasks.map(task => task.id).sort() ?? [];
    const currentTaskIds = [...row.workIds].sort();
    return {
      id: row.id,
      historical,
      auditFeature: row.feature,
      auditHistoricalDisposition: row.historical,
      historicalTaskIds,
      currentTaskIds,
      mappingDiffers: historical !== null && JSON.stringify(historicalTaskIds) !== JSON.stringify(currentTaskIds),
      auditEvidenceState: row.state,
      auditEvidenceIds: [...row.evidenceIds].sort(),
      productSupport: "not_assessed_by_this_report",
    };
  });
  const taskRows = legacy.tasks.map(task => {
    const related = rows.filter(row => row.currentTaskIds.includes(task.id));
    return { ...task, relatedAuditIds: related.map(row => row.id),
      // Reachable through historical relationships; never interpreted as task proof.
      associatedPartialAuditEvidenceIds: [...new Set(related.flatMap(row => row.auditEvidenceIds))].sort(),
      acceptanceState: task.status };
  });
  const counts = {historicalCapabilities: metadata.size, extendedAuditCapabilities: audit.total,
    backlogTasks: current.total, acceptedBacklogTasks: current.done,
    resolvedByDesign: current.resolvedByDesign, partialAuditLinks: audit.linked,
    unverifiedAuditRows: audit.unverified, evidenceGroups: audit.evidenceGroups};
  return {counts, extraAuditIds, mappingDifferenceIds: rows.filter(row => row.mappingDiffers).map(row => row.id),
    capabilities: rows, tasks: taskRows, evidenceGroups: audit.evidence,
    note: "Historical and target Level metadata is not current coverage. Partial audit links and mapping differences are not task acceptance, adapter/SDK support, or release readiness. Confirm exact-SHA execution and limits separately."};
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  if (process.argv.length !== 2) {
    console.error("Usage: node coverage-evidence-report.mjs");
    process.exitCode = 1;
  } else {
    try {
      const read = name => readFileSync(new URL(name, import.meta.url), "utf8");
      const result = buildReport({matrixCsv: read("capability-matrix.csv"),
        matrixMarkdown: read("capability-matrix.md"),
        backlog: read("framework-completeness-checklist-2026-12-06.md"),
        crosswalk: read("capability-crosswalk-2026-12-08.md")});
      console.log(JSON.stringify(result, null, 2));
    } catch (error) {
      console.error(error.message); process.exitCode = 1;
    }
  }
}
