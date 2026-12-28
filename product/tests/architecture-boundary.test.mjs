import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { dirname, isAbsolute, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../../", import.meta.url));
function runCargo(args) {
  const result = spawnSync("cargo", [...args, "--locked", "--manifest-path", resolve(root, "Cargo.toml")],
    { cwd: root, encoding: "utf8", maxBuffer: 32 * 1024 * 1024 });
  assert.ifError(result.error);
  assert.equal(result.status, 0, result.stderr);
  return result.stdout;
}

function selectedGraph(tree) {
  const packages = new Map();
  for (const line of tree.split("\n")) {
    // Cargo's {p} format prints the absolute directory for path packages, a
    // registry or git provenance (if any) for remote packages, and (*) for repeats.
    const match = line.match(/^(\S+) v\S+ \((.+?)\)(?: \(\*\))?$/);
    if (match && isAbsolute(match[2])) packages.set(resolve(match[2]), match[1]);
  }
  return packages;
}
function workspaceMembers(metadata) {
  const members = new Set(metadata.workspace_members);
  return new Map(metadata.packages.filter(p => members.has(p.id))
    .map(p => [resolve(dirname(p.manifest_path)), p.name]));
}
function boundaryViolations(graph, members, workspaceRoot) {
  const problems = [];
  for (const [directory, name] of graph) {
    const location = relative(workspaceRoot, directory).split(sep).join("/");
    let reason;
    if (!location.startsWith("crates/")) reason = "local product dependency is outside crates/";
    else if (members.get(directory) !== name) reason = "local product dependency excluded from workspace";
    else if (/^spike[-_]/i.test(name)) reason = "product depends on exploratory package";
    else if (/^aip-test(?:-|$)/.test(name)) reason = "test-only package is reachable through normal/build edges";
    else if (name === "aip-runtime") reason = "PoC runtime reachable in ordinary product build";
    if (reason) problems.push(`${name}: ${reason} (${location})`);
  }
  return problems.sort();
}
function cargoGraph(packageName, features = []) {
  // Unlike workspace-wide metadata's resolve graph, Cargo's package-selected
  // tree and normal/build edges do not conflate dev-only feature unification
  // with dependencies in the actual product build.
  const args = ["tree", "-p", packageName, "--no-default-features", "--edges", "normal,build", "--prefix", "none", "--format", "{p}"];
  if (features.length) args.push("--features", features.join(","));
  const graph = selectedGraph(runCargo(args));
  assert.ok([...graph.values()].includes(packageName), `selected product dependency graph missing ${packageName}`);
  return graph;
}
function readWorkspace() {
  return JSON.parse(runCargo(["metadata", "--format-version", "1", "--no-deps"]));
}

test("production graph audit catches experimental, test-only, nonmember and PoC packages, not registries", () => {
  const local = label => resolve(root, label);
  const members = new Map([
    [local("crates/aip-cli"), "aip-cli"], [local("crates/aip-test-support"), "aip-test-support"],
    [local("crates/aip-engine"), "aip-engine"], [local("crates/aip-runtime"), "aip-runtime"],
  ]);
  const row = (name, location, repeated = false) => `${name} v1.0.0 (${local(location)})${repeated ? " (*)" : ""}`;
  const good = [row("aip-cli", "crates/aip-cli"), row("aip-engine", "crates/aip-engine"),
    row("aip-engine", "crates/aip-engine", true), "serde v1.0.0", "dep v1.0.0 (https://example.invalid/repo#sha)"];
  assert.equal(selectedGraph(good.join("\n")).size, 2);
  assert.deepEqual(boundaryViolations(selectedGraph(good.join("\n")), members, root), []);
  const bad = [...good, row("aip-test-support", "crates/aip-test-support"),
    row("spike-old", "spikes/spike-old"), row("aip-runtime", "crates/aip-runtime"), row("aip-unlisted", "crates/aip-unlisted")];
  const problems = boundaryViolations(selectedGraph(bad.join("\n")), members, root);
  assert.equal(problems.length, 4, problems.join("\n"));
  for (const reason of ["test-only", "outside crates", "PoC runtime", "excluded from workspace"]) {
    assert.ok(problems.some(x => x.includes(reason)), reason);
  }
});

for (const [packageName, features] of [
  ["aip-cli", []], ["aip-service", []],
  ["aip-cli", ["mysql", "external-brokers"]],
  ["aip-service", ["mysql", "external-brokers"]],
]) {
  test(`${packageName} (${features.join(",") || "default"}): normal/build path dependencies are first-class product workspace crates`, () => {
    const metadata = readWorkspace();
    const problems = boundaryViolations(cargoGraph(packageName, features), workspaceMembers(metadata), metadata.workspace_root);
    assert.deepEqual(problems, [], problems.join("\n"));
  });
}

for (const packageName of ["aip-sdk-gen", "aip-definition-checks"]) {
  test(`${packageName} does not depend on read/write/worker/transport or execution engines`, () => {
    const graph = cargoGraph(packageName);
    const names = new Set(graph.values());
    const forbidden = ["aip-read", "aip-write", "aip-worker", "aip-transport", "aip-service", "aip-cli", "aip-execution", "aip-runtime"];
    assert.deepEqual(forbidden.filter(name => names.has(name)), []);
  });
}

test("the PoC runtime is explicitly opt-in when its compatibility feature exists", () => {
  const metadata = readWorkspace();
  const cli = metadata.packages.find(p => p.name === "aip-cli" && metadata.workspace_members.includes(p.id));
  assert.ok(cli, "missing product CLI");
  assert.equal([...cargoGraph("aip-cli").values()].includes("aip-runtime"), false);
  if (Object.hasOwn(cli.features, "poc-runtime")) {
    assert.ok([...cargoGraph("aip-cli", ["poc-runtime"]).values()].includes("aip-runtime"), "PoC feature did not resolve advertised runtime");
  }
});
