// Optional, compiler-only check for the documented synthetic references.
// Does not start a service, configure a database, run a worker or award WBS acceptance.
import { execFileSync } from "node:child_process";
import { readdirSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const directory = fileURLToPath(new URL(".", import.meta.url));
const binary = process.argv[2];
if (!binary || process.argv.length !== 3) {
  console.error("Usage: node check.mjs /absolute/path/to/aip");
  process.exit(2);
}
const fixtures = readdirSync(directory).filter(name => name.endsWith(".aip")).sort();
if (!fixtures.length) {
  console.error("No reference fixtures found.");
  process.exit(1);
}
const results = [];
for (const name of fixtures) {
  try {
    const output = execFileSync(resolve(binary), ["service", "check", "--for-postgres-init", join(directory, name)], {
      cwd: directory,
      encoding: "utf8",
      timeout: 30000,
      maxBuffer: 1024 * 1024,
      stdio: ["ignore", "pipe", "pipe"],
    });
    const result = JSON.parse(output);
    if (result.ok !== true || result.workers?.required !== false) {
      throw new Error("Expected an accepted ordinary PostgreSQL reference with no required worker.");
    }
    results.push({ fixture: name, status: "pass", executionDigest: result.executionDigest, workersRequired: false });
  } catch (error) {
    results.push({ fixture: name, status: "fail", code: error.code ?? "CHECK_FAILED" });
  }
}
const failed = results.filter(result => result.status === "fail").length;
console.log(JSON.stringify({ scope: "COMPILER_ADMISSION_ONLY", passed: results.length - failed, failed, results }, null, 2));
process.exitCode = failed ? 1 : 0;
