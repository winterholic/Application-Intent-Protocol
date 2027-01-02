import { mkdir, readFile, readdir, writeFile } from "node:fs/promises";
import { dirname, join, posix } from "node:path";

// Keep public package paths stable while implementation modules are promoted
// from the historical engine layout. Validate the complete emitted file map
// before writing anything so a source migration cannot silently replace it.
const FORMAL_RELOCATIONS = [["product/sdk/", "product/sdk/"]];
// Historical generated-output relocation remains testable for existing
// compatibility consumers, but the product compiler must never accept it.
const COMPATIBILITY_RELOCATIONS = [
  ...FORMAL_RELOCATIONS,
  ["spikes/spike-v5-sdk/sdk/", "product/sdk/engine/"],
  ["spikes/spike-v6-transport/client/", "product/sdk/transport/"],
];
const SPECIFIER = /((?:\bfrom\s*|\bimport\s*\(?\s*)["'])(\.{1,2}\/[^"']+)(["'])/gu;

function relocated(path, relocations) {
  for (const [from, to] of relocations) {
    if (path.startsWith(from)) return to + path.slice(from.length);
  }
  return undefined;
}

async function walk(directory, prefix = "") {
  const entries = await readdir(directory, { withFileTypes: true });
  const files = [];
  for (const entry of entries) {
    const name = prefix ? `${prefix}/${entry.name}` : entry.name;
    if (entry.isDirectory()) files.push(...await walk(join(directory, entry.name), name));
    else if (entry.isFile()) files.push(name);
    else throw new Error(`SDK output is not a regular file: ${name}`);
  }
  return files;
}

function relocationPlan(files, relocate) {
  const targets = new Map();
  const directories = new Map();
  for (const source of files.sort()) {
    const target = relocate(source);
    if (!target) throw new Error(`재배치 규칙이 없는 산출물: ${source}`);
    // npm consumers install on both case-sensitive and case-insensitive filesystems.
    const key = target.toLowerCase();
    if (targets.has(key) || directories.has(key)) throw new Error(`SDK output collision: ${target}`);
    for (let dir = posix.dirname(target); dir !== "."; dir = posix.dirname(dir)) {
      const dirKey = dir.toLowerCase();
      if (targets.has(dirKey) || (directories.has(dirKey) && directories.get(dirKey) !== dir)) {
        throw new Error(`SDK output collision: ${dir}`);
      }
      directories.set(dirKey, dir);
    }
    targets.set(key, { source, target });
  }
  return [...targets.values()];
}

// Resolve the actual emitted source, not merely a path inside a known
// relocation prefix. Declarations may retain .ts or .js specifiers but
// require the corresponding .d.ts; JS must resolve to a JS module.
function resolveDependency(source, specifier, sources, relocate) {
  const requested = posix.join(posix.dirname(source), specifier);
  if (!relocate(requested)) throw new Error(`${source}의 import가 패키지 밖을 가리킵니다: ${specifier}`);
  const declaration = source.endsWith(".d.ts");
  if (!specifier.endsWith(".js") && !(declaration && specifier.endsWith(".ts"))) {
    throw new Error(`SDK emitted import must use .js (or .ts in declarations): ${source}: ${specifier}`);
  }
  const actual = declaration ? requested.replace(/\.(?:js|ts)$/u, ".d.ts") : requested;
  if (!sources.has(actual)) throw new Error(`SDK emitted dependency missing: ${source}: ${specifier}`);
  return relocate(requested);
}

// Pure inventory seam of the exact formal production planner. A host with a
// case-insensitive filesystem cannot materialize two filenames that alias;
// logical emitted paths still must be rejected on every supported host.
export function planFormalSdkRelocation(files) {
  return relocationPlan([...files], path => relocated(path, FORMAL_RELOCATIONS));
}

async function relocateSdkWith(staging, out, relocations, planFiles) {
  const relocate = path => relocated(path, relocations);
  const files = await walk(staging);
  const plan = planFiles ? planFiles(files) : relocationPlan(files, relocate);
  const sources = new Set(plan.map(entry => entry.source));
  // Read and validate the complete dependency map before any output writes.
  // In particular, a missing import in the last file cannot leave earlier
  // relocated files behind. The builder owns and cleans its fresh output on IO failure.
  const prepared = [];
  for (const { source, target } of plan) {
    const text = (await readFile(join(staging, source), "utf8")).replace(SPECIFIER, (whole, head, specifier, tail) => {
      const dependency = resolveDependency(source, specifier, sources, relocate);
      let next = posix.relative(posix.dirname(target), dependency);
      if (!next.startsWith(".")) next = `./${next}`;
      return `${head}${next}${tail}`;
    });
    prepared.push({ target, text });
  }
  for (const { target, text } of prepared) {
    await mkdir(dirname(join(out, target)), { recursive: true });
    await writeFile(join(out, target), text, { flag: "wx" });
  }
}

// Stable historical relocation API for compatibility verification.
export async function relocateSdk(staging, out) {
  return relocateSdkWith(staging, out, COMPATIBILITY_RELOCATIONS);
}

// The current product emits exactly the formal SDK source subtree. Reject
// every historical/foreign root even if the old rules could relocate it.
export async function relocateFormalSdk(staging, out) {
  return relocateSdkWith(staging, out, FORMAL_RELOCATIONS, planFormalSdkRelocation);
}
