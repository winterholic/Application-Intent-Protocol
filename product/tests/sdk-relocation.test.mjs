import assert from "node:assert/strict";
import { mkdir, mkdtemp, readFile, readdir, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { relocateSdk, relocateFormalSdk, planFormalSdkRelocation } from "../tools/sdk-relocation.mjs";

async function fixture(t, entries) {
  const root = await mkdtemp(join(tmpdir(), "aip-sdk-relocate-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const staging = join(root, "staging"), out = join(root, "out");
  await mkdir(staging);
  await mkdir(out);
  for (const [name, content] of entries) {
    const path = join(staging, name);
    await mkdir(dirname(path), { recursive: true });
    await writeFile(path, content);
  }
  return { root, staging, out };
}

const engine = "spikes/spike-v5-sdk/sdk/";
const transport = "spikes/spike-v6-transport/client/";
const product = "product/sdk/";

test("normal SDK relocation preserves public JS and declaration imports", async t => {
  const { staging, out } = await fixture(t, [
    [product + "index.js", 'export { value } from "../../spikes/spike-v5-sdk/sdk/value.js";\n'],
    [product + "index.d.ts", 'export type { Value } from "../../spikes/spike-v5-sdk/sdk/value.js";\n'],
    [engine + "value.js", 'export { other as value } from "../../spike-v6-transport/client/other.js";\n'],
    [engine + "value.d.ts", 'export type Value = number;\n'],
    [transport + "other.js", 'export const other = 7;\n'],
  ]);
  await relocateSdk(staging, out);
  assert.equal(await readFile(join(out, product, "index.js"), "utf8"), 'export { value } from "./engine/value.js";\n');
  assert.equal(await readFile(join(out, product, "index.d.ts"), "utf8"), 'export type { Value } from "./engine/value.js";\n');
  assert.equal(await readFile(join(out, product, "engine/value.js"), "utf8"), 'export { other as value } from "../transport/other.js";\n');
  assert.equal(await readFile(join(out, product, "transport/other.js"), "utf8"), 'export const other = 7;\n');
});

for (const [name, left, right] of [
  ["engine file", product + "engine/value.js", engine + "value.js"],
  ["transport declaration", product + "transport/value.d.ts", transport + "value.d.ts"],
  ["case-folded file", product + "engine/Value.js", engine + "value.js"],
  ["case-folded directory", product + "engine/Area/one.js", engine + "area/two.js"],
  ["file versus directory", product + "engine/area", engine + "area/one.js"],
]) {
  test(`relocation rejects ${name} collision before writing any output`, async t => {
    const { staging, out } = await fixture(t, [[left, "left"], [right, "right"], [product + "index.js", "index"]]);
    await assert.rejects(relocateSdk(staging, out), /SDK output collision/);
    assert.deepEqual(await readdir(out), []);
    assert.equal(await readFile(join(staging, left), "utf8"), "left");
    assert.equal(await readFile(join(staging, right), "utf8"), "right");
  });
}

test("unknown emitted source root is rejected before output", async t => {
  const { staging, out } = await fixture(t, [[product + "index.js", "index"], ["other/value.js", "other"]]);
  await assert.rejects(relocateSdk(staging, out), /재배치 규칙/);
  assert.deepEqual(await readdir(out), []);
});

test("nonregular compiler output is rejected before output", async t => {
  const { staging, out } = await fixture(t, [[product + "index.js", "index"]]);
  await symlink(join(staging, product, "index.js"), join(staging, product, "alias.js"));
  await assert.rejects(relocateSdk(staging, out), /not a regular file/);
  assert.deepEqual(await readdir(out), []);
});

test("pre-existing output cannot be silently overwritten", async t => {
  const { staging, out } = await fixture(t, [[product + "index.js", "new"]]);
  await mkdir(join(out, product), { recursive: true });
  await writeFile(join(out, product, "index.js"), "existing");
  await assert.rejects(relocateSdk(staging, out), { code: "EEXIST" });
  assert.equal(await readFile(join(out, product, "index.js"), "utf8"), "existing");
});

for (const [name, entries, message] of [
  ["missing runtime", [[product+"z.js", 'export { v } from "./missing.js";']], /dependency missing/],
  ["missing declaration", [[product+"z.d.ts", 'export type { V } from "./runtime.js";'],[product+"runtime.js","export const v=1;"]], /dependency missing/],
  ["wrong extension", [[product+"z.js",'import "./value.ts";'],[product+"value.ts","export const v=1;"]], /must use .js/],
  ["outside package", [[product+"z.js",'import "../../outside.js";']], /패키지 밖/],
  ["wrong source root despite target collision", [[product+"z.js",'import "./engine/value.js";'],[engine+"value.js","export const v=1;"]], /dependency missing/],
]) {
  test(`relocation rejects ${name} before writing any output`, async t=>{
    const {staging,out}=await fixture(t,[[product+"a.js","export const a=1;"],...entries]);
    await assert.rejects(relocateSdk(staging,out),message);
    assert.deepEqual(await readdir(out),[]);
  });
}

test("type-only .js specifiers resolve to emitted declarations, without runtime files",async t=>{
  const {staging,out}=await fixture(t,[
    [product+"index.d.ts",'export type { T } from "./types.js";'],
    [product+"types.d.ts","export type T = number;"],
  ]);
  await relocateSdk(staging,out);
  assert.equal(await readFile(join(out,product,"index.d.ts"),"utf8"),'export type { T } from "./types.js";');
});

test("TypeScript compiler's retained .ts declaration specifiers stay usable",async t=>{
  const {staging,out}=await fixture(t,[
    [product+"index.d.ts",'export type { T } from "./types.ts";'],
    [product+"types.d.ts","export type T = number;"],
  ]);
  await relocateSdk(staging,out);
  assert.equal(await readFile(join(out,product,"index.d.ts"),"utf8"),'export type { T } from "./types.ts";');
});

test("formal emitted SDK files retain byte-identical public imports under both relocation APIs", async t => {
  const entries = [
    [product + "index.js", 'export { value } from "./engine/value.js";\n'],
    [product + "index.d.ts", 'export type { Value } from "./engine/value.ts";\n'],
    [product + "engine/value.js", 'export { other as value } from "../transport/other.js";\n'],
    [product + "engine/value.d.ts", "export type Value = number;\n"],
    [product + "transport/other.js", "export const other = 7;\n"],
  ];
  const strict = await fixture(t, entries);
  const legacy = await fixture(t, entries);
  await relocateFormalSdk(strict.staging, strict.out);
  await relocateSdk(legacy.staging, legacy.out);
  for (const [name, expected] of entries) {
    assert.equal(await readFile(join(strict.out, name), "utf8"), expected);
    assert.deepEqual(await readFile(join(strict.out, name)), await readFile(join(legacy.out, name)));
  }
});

for (const prefix of [engine, transport]) {
  test(`formal relocation rejects historical emitted root ${prefix} before output while compatibility remains`, async t => {
    const entries = [
      [product + "index.js", `export { value } from "../../${prefix}value.js";\n`],
      [prefix + "value.js", "export const value = 1;\n"],
    ];
    const strict = await fixture(t, entries);
    const legacy = await fixture(t, entries);
    await assert.rejects(relocateFormalSdk(strict.staging, strict.out), /재배치 규칙/);
    assert.deepEqual(await readdir(strict.out), []);
    await relocateSdk(legacy.staging, legacy.out);
    assert.match(await readFile(join(legacy.out, product, "index.js"), "utf8"), /\.\/(?:engine|transport)\/value\.js/u);
  });

  test(`formal relocation rejects imports outside formal source even without emitted dependency: ${prefix}`, async t => {
    const { staging, out } = await fixture(t, [[product + "index.js", `import "../../${prefix}unknown.js";`]]);
    await assert.rejects(relocateFormalSdk(staging, out), /패키지 밖/);
    assert.deepEqual(await readdir(out), []);
  });
}

test("formal relocation retains shared case-folded formal file rejection before output", async t => {
  const entries = [[product + "Area.js", "a"], [product + "area.js", "b"]];
  const { staging, out } = await fixture(t, entries);
  // Always exercise the exact production inventory planner with both logical
  // emitted paths, including on hosts where writing the second case variant
  // updates the same physical directory entry.
  assert.throws(() => planFormalSdkRelocation(entries.map(([path]) => path)), /SDK output collision/);
  assert.deepEqual(await readdir(out), []);
  const names = (await readdir(join(staging, product))).sort();
  if (names.length === 2) {
    // On a case-sensitive host the real conflicting files exist: continue to
    // require actual pre-write rejection and unchanged inputs.
    assert.deepEqual(names, ["Area.js", "area.js"]);
    await assert.rejects(relocateFormalSdk(staging, out), /SDK output collision/);
    assert.deepEqual(await readdir(out), []);
    assert.equal(await readFile(join(staging, product, "Area.js"), "utf8"), "a");
    assert.equal(await readFile(join(staging, product, "area.js"), "utf8"), "b");
  } else {
    // Prove the actual host alias rather than pretending two physical files
    // exist. A real single emitted file is valid and is not a collision.
    assert.equal(names.length, 1);
    assert.equal(names[0].toLowerCase(), "area.js");
    assert.equal(await readFile(join(staging, product, names[0]), "utf8"), "b");
    await relocateFormalSdk(staging, out);
    assert.deepEqual(await readdir(join(out, product)), names);
    assert.equal(await readFile(join(out, product, names[0]), "utf8"), "b");
  }
});

for (const [label, entries, diagnostic] of [
  ["formal missing declaration", [[product + "index.d.ts", 'export type { T } from "./missing.js";']], /dependency missing/],
  ["foreign root", [["unrelated/index.js", "other"]], /재배치 규칙/],
]) {
  test(`formal relocation retains shared ${label} rejection before output`, async t => {
    const { staging, out } = await fixture(t, entries);
    await assert.rejects(relocateFormalSdk(staging, out), diagnostic);
    assert.deepEqual(await readdir(out), []);
  });
}
