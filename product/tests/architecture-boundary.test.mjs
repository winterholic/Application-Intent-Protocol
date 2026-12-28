import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../../", import.meta.url));

function productionClosure(metadata, entryNames) {
  const packages = new Map(metadata.packages.map(p => [p.id, p]));
  const nodes = new Map(metadata.resolve.nodes.map(n => [n.id, n]));
  const workspace = new Set(metadata.workspace_members);
  const local = metadata.packages.filter(p => workspace.has(p.id));
  const pending = entryNames.map(name => {
    const p = local.find(candidate => candidate.name === name);
    assert.ok(p, `missing workspace entry ${name}`);
    return [p.id, [name]];
  });
  const seen = new Map();
  while (pending.length) {
    const [id, chain] = pending.pop();
    if (seen.has(id)) continue;
    const p = packages.get(id);
    const node = nodes.get(id);
    assert.ok(p && node, `unresolved dependency ${chain.join(" -> ")}`);
    seen.set(id, { p, chain });
    for (const dep of node.deps) {
      // Include runtime and build dependencies on every declared platform. Dev-only
      // edges are not part of the product executable and must not pollute this check.
      if (!dep.dep_kinds.some(k => k.kind === null || k.kind === "build")) continue;
      const target = packages.get(dep.pkg);
      assert.ok(target, `missing dependency package ${dep.pkg}`);
      pending.push([dep.pkg, [...chain, target.name]]);
    }
  }
  return { seen, workspace };
}

function boundaryViolations(metadata, entryNames, allowPoc = false) {
  const { seen, workspace } = productionClosure(metadata, entryNames);
  const problems = [];
  for (const { p, chain } of seen.values()) {
    if (p.source !== null) continue; // registry/Git dependencies have their own audit gate
    const location = relative(metadata.workspace_root, p.manifest_path).split(sep).join("/");
    let reason;
    if (location.startsWith("../") || !location.startsWith("crates/")) reason = "local product dependency is outside crates/";
    else if (!workspace.has(p.id)) reason = "local product dependency excluded from workspace";
    else if (/^spike[-_]/i.test(p.name)) reason = "product depends on exploratory package";
    else if (/^aip-test(?:-|$)/.test(p.name)) reason = "test-only package is reachable through normal/build edges";
    else if (p.name === "aip-runtime" && !allowPoc) reason = "PoC runtime reachable in ordinary product build";
    if (reason) problems.push(`${chain.join(" -> ")}: ${reason} (${location})`);
  }
  return problems.sort();
}

function cargoMetadata(features = []) {
  const args = ["metadata", "--format-version", "1", "--locked", "--manifest-path", resolve(root, "Cargo.toml")];
  if (features.length) args.push("--features", features.join(","));
  const result = spawnSync("cargo", args, { cwd: root, encoding: "utf8", maxBuffer: 32 * 1024 * 1024 });
  assert.ifError(result.error);
  assert.equal(result.status, 0, result.stderr);
  return JSON.parse(result.stdout);
}

test("graph audit catches transitive and build-only violations but ignores dev-only dependencies", () => {
  const names = ["aip-cli", "aip-service", "aip-engine", "aip-runtime", "spike-old", "aip-test-support"];
  const packages = names.map(name => ({
    id: name, name, source: null,
    manifest_path: `/repo/${name === "spike-old" ? "spikes" : "crates"}/${name}/Cargo.toml`,
  }));
  const nodes = names.map(id => ({ id, deps: [] }));
  const edge = (from,to,kind) => nodes.find(n => n.id === from).deps.push({ pkg: to, dep_kinds: [{kind}] });
  edge("aip-cli", "aip-service", null);
  edge("aip-service", "aip-engine", null);
  edge("aip-engine", "aip-test-support", "dev");
  const graph = { workspace_root: "/repo", packages, resolve: { nodes }, workspace_members: names.filter(n => n !== "spike-old") };
  assert.deepEqual(boundaryViolations(graph, ["aip-cli"]), []);
  edge("aip-engine", "spike-old", "build");
  edge("aip-engine", "aip-runtime", null);
  edge("aip-service", "aip-test-support", null);
  const problems = boundaryViolations(graph, ["aip-cli"]);
  assert.equal(problems.length, 3, problems.join("\n"));
  assert.ok(problems.some(x => /exploratory|outside crates/.test(x)));
  assert.ok(problems.some(x => /test-only/.test(x)));
  assert.ok(problems.some(x => /PoC runtime/.test(x)));
  assert.equal(boundaryViolations(graph, ["aip-cli"], true).length, 2);
});

for (const [label, features] of [
  ["default product", []],
  ["optional MySQL and broker product", ["aip-cli/mysql", "aip-cli/external-brokers"]],
]) {
  test(`${label}: all local normal/build dependencies are first-class product workspace crates`, () => {
    const metadata = cargoMetadata(features);
    const problems = boundaryViolations(metadata, ["aip-cli", "aip-service"]);
    assert.deepEqual(problems, [], problems.join("\n"));
  });
}

test("the PoC runtime remains explicitly opt-in when that compatibility feature exists", () => {
  const ordinary = cargoMetadata();
  const cli = ordinary.packages.find(p => p.name === "aip-cli" && ordinary.workspace_members.includes(p.id));
  assert.ok(cli, "missing product CLI");
  // Removing the compatibility runtime completely also meets the product boundary;
  // this test must not force experimental code back into the product.
  if (!Object.hasOwn(cli.features, "poc-runtime")) {
    assert.ok(!ordinary.packages.some(p => p.name === "aip-runtime" && productionClosure(ordinary, ["aip-cli"]).seen.has(p.id)));
    return;
  }
  const explicit = cargoMetadata(["aip-cli/poc-runtime"]);
  const closure = productionClosure(explicit, ["aip-cli"]);
  assert.ok([...closure.seen.values()].some(({ p }) => p.name === "aip-runtime"), "PoC option did not resolve its advertised runtime");
  // The explicit experimental build is outside the supported product boundary.
  // Its extra dependencies are governed by the separately documented PoC gate.
});
