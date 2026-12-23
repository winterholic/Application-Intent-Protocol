// Report semantics shared by the live runner and PG-free regression tests.
export function parseResults(unit, output) {
  const rows = [];
  for (const line of output.split(/\r?\n/u)) {
    const m = line.match(/^RESULT (PASS|FAIL|SKIP) (\S+)(?: :: (.*))?$/u);
    if (m) rows.push({ unit, status: m[1], name: m[2], detail: m[3] ?? "" });
    const info = line.match(/^INFO (\S+): (.*)$/u);
    if (info) rows.push({ unit, status: "INFO", name: info[1], detail: info[2] });
  }
  return rows;
}

export function scenarioResults(unit, output, exitStatus, required) {
  const rows = parseResults(unit, output);
  const reported = rows.filter(row => row.status !== "INFO");
  // A malformed result marker is not diagnostic noise. Otherwise a broken
  // fixture could report all expected passes and silently lose extra failures.
  if (output.split(/\r?\n/u).some(line => /^\s*RESULT\b/u.test(line) &&
      !/^RESULT (PASS|FAIL|SKIP) \S+(?: :: .*)?$/u.test(line))) {
    rows.push({ unit, status: "FAIL", name: "malformed-scenario-result", detail: "Invalid RESULT marker" });
  }
  const seen = new Set();
  for (const row of reported) {
    if (seen.has(row.name)) {
      rows.push({ unit, status: "FAIL", name: "duplicate-scenario-result", detail: row.name });
      break;
    }
    seen.add(row.name);
  }
  if (required !== undefined) {
    if (!Array.isArray(required) || required.length === 0 ||
        !required.every(name => typeof name === "string" && /^\S+$/u.test(name))) {
      throw new Error("invalid required scenario manifest");
    }
    const names = new Set(required);
    if (names.size !== required.length) throw new Error("invalid required scenario manifest");
    const observed = new Map(reported.map(row => [row.name, row.status]));
    for (const name of names) {
      if (!observed.has(name) || observed.get(name) === "SKIP") {
        rows.push({ unit, status: "FAIL", name: "required-scenario-not-executed", detail: name });
      }
    }
    for (const name of observed.keys()) {
      if (!names.has(name)) {
        rows.push({ unit, status: "FAIL", name: "unexpected-scenario-result", detail: name });
      }
    }
  }
  if (exitStatus !== 0) {
    rows.push({ unit, status: "FAIL", name: "scenario-process", detail: `exit ${exitStatus ?? "signal"}` });
  }
  if (!rows.some(row => row.status === "PASS") && !rows.some(row => row.status === "FAIL")) {
    rows.push({ unit, status: "FAIL", name: "scenario-evidence", detail: "No executed scenario reported PASS or FAIL" });
  }
  return rows;
}
