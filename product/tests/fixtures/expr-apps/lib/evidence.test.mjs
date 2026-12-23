import assert from "node:assert/strict";
import { test } from "node:test";
import { parseRunnerArgs, buildEvidence, requireBuildEvidence, redactEvidence, requireContractReceipt, finalizeBuildEvidence } from "./evidence.mjs";

const sha = "a".repeat(40);
const version = commit => `aip 1.0.0\ncommit: ${commit}`;

test("runner accepts explicit filters and strict evidence mode", () => {
  assert.deepEqual(parseRunnerArgs(["--app", "orders", "--lang", "ts", "--json", "report.json", "--require-clean-build", "--keep-pg"]), {
    "--app": "orders", "--lang": "ts", "--json": "report.json", "--require-clean-build": true, "--keep-pg": true,
  });
  assert.deepEqual(parseRunnerArgs([]), {});
});

test("runner rejects unknown, repeated and missing arguments", () => {
  for (const args of [["--ap", "orders"], ["--app"], ["--json", "--keep-pg"], ["--lang", ""], ["--json", " "], ["--app", "orders", "--app", "saas"], ["--keep-pg", "--keep-pg"], ["extra"]]) {
    assert.throws(() => parseRunnerArgs(args), /runner option/);
  }
});

test("only clean checkout with a matching full reported commit is eligible", () => {
  const eligible = buildEvidence(sha, false, version(sha));
  assert.equal(eligible.eligible, true);
  assert.equal(eligible.buildCommit, sha);
  assert.equal(eligible.commitMatches, true);
  assert.doesNotThrow(() => requireBuildEvidence(eligible, true));
  for (const [revision, dirty, report] of [
    [sha, true, version(sha)],
    [sha, false, version("b".repeat(40))],
    [sha, false, version("unknown")],
    [sha, false, version(sha.slice(0, 7))],
    [sha, false, version(sha) + "\ncommit: " + sha],
    ["unknown", false, version("unknown")],
  ]) {
    const evidence = buildEvidence(revision, dirty, report);
    assert.equal(evidence.eligible, false);
    assert.throws(() => requireBuildEvidence(evidence, true), /matching reported binary/);
    assert.doesNotThrow(() => requireBuildEvidence(evidence, false));
  }
  assert.equal(buildEvidence("a".repeat(64), false, version("a".repeat(64))).eligible, true);
});

test("known secrets are removed from repeated and overlapping diagnostic values", () => {
  const dsn = "postgres://user:secret@example.test/aip_test";
  const token = "fixture.jwt.signature";
  assert.equal(redactEvidence(`failed ${dsn}; ${token}; ${token}`, [token, "secret", dsn, null, "", token]), "failed [redacted]; [redacted]; [redacted]");
  assert.equal(redactEvidence("ordinary failure", [null, undefined, ""]), "ordinary failure");
});

test("fixture contracts must agree across generation and the running service", () => {
  const first = { ok: true, idWire: "decimal-string-v13", fingerprint: "a".repeat(64) };
  const expected = requireContractReceipt(first);
  assert.deepEqual(expected, { idWire: first.idWire, fingerprint: first.fingerprint });
  assert.deepEqual(requireContractReceipt({ ...first, event: "listening" }, expected), expected);
  for (const invalid of [null, {}, { ...first, ok: "true" }, { ...first, idWire: "legacy" },
                         { ...first, fingerprint: first.fingerprint + "\n" }]) {
    assert.throws(() => requireContractReceipt(invalid), /Invalid contract receipt/);
  }
  assert.throws(() => requireContractReceipt({ ...first, fingerprint: "b".repeat(64) }, expected), /differs from generated SDK/);
});

test("end evidence rejects checkout drift, binary drift and failed cleanup", () => {
  const start = buildEvidence(sha, false, version(sha));
  const binary = "c".repeat(64);
  const finish = (endRevision = sha, endDirty = false, endBinary = binary, cleanup = "completed") =>
    finalizeBuildEvidence(start, sha, binary, endRevision, endDirty, endBinary, cleanup);
  assert.equal(finish().eligible, true);
  assert.equal(finish(sha, false, binary, "retained").cleanupStatus, "retained");
  for (const invalid of [
    finish("b".repeat(40)), finish(sha, true), finish(sha, false, "d".repeat(64)),
    finish(sha, false, null), finish(sha, null), finish(sha, false, binary, "failed"),
    finish(sha, false, binary, "unknown"),
    finalizeBuildEvidence(buildEvidence(sha, true, version(sha)), sha, binary, sha, false, binary, "completed"),
  ]) assert.equal(invalid.eligible, false);
});
