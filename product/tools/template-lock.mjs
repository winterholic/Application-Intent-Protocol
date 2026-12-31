export const LOCK_VERSION = "aip-templates-lock/1";
const object = value => value !== null && typeof value === "object" && !Array.isArray(value);
const digest = value => typeof value === "string" && /^[a-f0-9]{64}$/u.exec(value)?.[0] === value;
const fields = ["executionDigest", "definitionSha256", "inputsSha256", "stepCount"];

export function compilerExecutionDigest(report) {
  if (!object(report) || report.ok !== true || !digest(report.executionDigest)) throw new Error("invalid compiler success report or executionDigest");
  return report.executionDigest;
}

export function compareTemplateLock(lock, current) {
  const problems = [];
  if (!object(lock) || lock.version !== LOCK_VERSION || !object(lock.templates) ||
      Object.keys(lock).some(key => !["version", "templates"].includes(key))) return ["templates.lock.json has an invalid format or version"];
  for (const name of new Set([...Object.keys(lock.templates), ...Object.keys(current.templates)])) {
    if (!Object.hasOwn(lock.templates, name) || !Object.hasOwn(current.templates, name)) {
      problems.push(`${name}: ${Object.hasOwn(lock.templates, name) ? "template directory is gone" : "missing from templates.lock.json"}`);
      continue;
    }
    const a = lock.templates[name], b = current.templates[name];
    if (!object(a) || Object.keys(a).length !== fields.length || !fields.every(key => Object.hasOwn(a, key)) ||
        !fields.slice(0, 3).every(key => digest(a[key])) || !Number.isSafeInteger(a.stepCount) || a.stepCount < 1) {
      problems.push(`${name}: invalid template lock entry`);
      continue;
    }
    for (const key of fields) if (a[key] !== b[key]) problems.push(`${name}: ${key} changed (${String(a[key]).slice(0, 12)} -> ${String(b[key]).slice(0, 12)}); review the change and run: node product/tools/templates.mjs write`);
  }
  return problems;
}
