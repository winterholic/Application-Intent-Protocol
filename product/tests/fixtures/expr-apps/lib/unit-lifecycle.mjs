// Fixture runner lifecycle only. Never interpret cleanup failures as a pass.
export async function cleanupUnit(unit, rows, { stop, drop, redact }) {
  for (const [name, operation, detail] of [
    ["service-cleanup", stop, "test service cleanup failed"],
    ["schema-cleanup", drop, "test schema cleanup failed"],
  ]) {
    try { await operation(); }
    catch { rows.push({ unit, status: "FAIL", name, detail }); }
  }
  for (const row of rows) {
    row.name = redact(row.name);
    row.detail = redact(row.detail);
  }
}

// Schema cleanup failure is visible and invalidates provenance. A service that
// may still be alive (or an unclassified harness failure) stops further work.
// Retain rows for all requested units, including the ones not executed.
export async function runUnitSequence(units, execute, onRows = () => {}) {
  const results = [];
  let cleanupFailed = false;
  let stopAdmission = false;
  for (const unit of units) {
    const label = unit.label ?? `${unit.app}/${unit.lang}`;
    let rows;
    if (stopAdmission) {
      rows = [{ unit: label, status: "FAIL", name: "unit-not-run", detail: "Earlier unit could not be safely completed" }];
    } else {
      try { rows = await execute(unit); }
      catch {
        cleanupFailed = true;
        stopAdmission = true;
        rows = [{ unit: label, status: "FAIL", name: "unit-harness", detail: "Unexpected unit failure; cleanup state unknown" }];
      }
      for (const row of rows) {
        if (row.status !== "FAIL") continue;
        if (row.name === "schema-cleanup" || row.name === "service-cleanup") cleanupFailed = true;
        if (row.name === "service-cleanup") stopAdmission = true;
      }
    }
    results.push(...rows);
    onRows(rows);
  }
  return { results, cleanupFailed };
}
