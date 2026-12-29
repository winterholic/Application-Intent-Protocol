import { mkdir, readFile, readdir, writeFile } from "node:fs/promises";
import { dirname, join, posix } from "node:path";

// Keep public package paths stable while implementation modules are promoted
// from the historical engine layout. Validate the complete emitted file map
// before writing anything so a source migration cannot silently replace it.
const RELOCATIONS = [
  ["product/sdk/", "product/sdk/"],
  ["spikes/spike-v5-sdk/sdk/", "product/sdk/engine/"],
  ["spikes/spike-v6-transport/client/", "product/sdk/transport/"],
];
const SPECIFIER = /((?:\bfrom\s*|\bimport\s*\(?\s*)["'])(\.{1,2}\/[^"']+)(["'])/gu;

function relocated(path) {
  for (const [from, to] of RELOCATIONS) {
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

function relocationPlan(files) {
  const targets = new Map();
  const directories = new Map();
  for (const source of files.sort()) {
    const target = relocated(source);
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

export async function relocateSdk(staging, out) {
  const plan = relocationPlan(await walk(staging));
  for (const { source, target } of plan) {
    const text = (await readFile(join(staging, source), "utf8")).replace(SPECIFIER, (whole, head, specifier, tail) => {
      const dependency = relocated(posix.join(posix.dirname(source), specifier));
      if (!dependency) throw new Error(`${source}의 import가 패키지 밖을 가리킵니다: ${specifier}`);
      let next = posix.relative(posix.dirname(target), dependency);
      if (!next.startsWith(".")) next = `./${next}`;
      return `${head}${next}${tail}`;
    });
    await mkdir(dirname(join(out, target)), { recursive: true });
    await writeFile(join(out, target), text, { flag: "wx" });
  }
}
