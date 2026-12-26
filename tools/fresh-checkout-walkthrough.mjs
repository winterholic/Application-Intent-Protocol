#!/usr/bin/env node
// DX-08: executes the commands a new reader would copy out of each template README, in a brand-new clone of the committed HEAD
// (not the working tree), so a file that exists only in someone's checkout, a renamed path or a command that no longer works
// fails here. Needs a built `aip` (AIP_BIN or target/debug/aip) and AIP_TEST_DATABASE_URL for the `run` step.
//
//   node tools/fresh-checkout-walkthrough.mjs [--repo <path-or-url>] [--ref <ref>] [template...]
import { spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const args = process.argv.slice(2);
const option = (name) => { const i = args.indexOf(`--${name}`); return i === -1 ? undefined : args.splice(i, 2)[1]; };
const repo = option("repo") ?? here;
const ref = option("ref") ?? "HEAD";
const aipBin = resolve(process.env.AIP_BIN ?? join(here, "target/debug/aip"));
if (!existsSync(aipBin)) { process.stderr.write(`no aip binary at ${aipBin}; build it or set AIP_BIN\n`); process.exit(2); }

const work = mkdtempSync(join(tmpdir(), "aip-fresh-"));
const sh = (command, cwd, env = {}) => spawnSync("bash", ["-ceu", command], { cwd, encoding: "utf8", env: { ...process.env, ...env }, timeout: 300_000, maxBuffer: 16 << 20 });
let failures = 0;
try {
  const clone = join(work, "checkout");
  const cloned = spawnSync("git", ["clone", "--quiet", "--no-hardlinks", repo, clone], { encoding: "utf8" });
  if (cloned.status !== 0) throw new Error(`git clone failed: ${cloned.stderr}`);
  if (ref !== "HEAD") {
    const checkedOut = spawnSync("git", ["checkout", "--quiet", ref], { cwd: clone, encoding: "utf8" });
    if (checkedOut.status !== 0) throw new Error(`git checkout ${ref} failed: ${checkedOut.stderr}`);
  }
  const commit = spawnSync("git", ["rev-parse", "HEAD"], { cwd: clone, encoding: "utf8" }).stdout.trim();
  console.log(`fresh clone of ${repo} at ${commit}`);

  // `aip` on PATH, exactly as the README writes it; nothing else from the original checkout is visible.
  const bin = join(work, "bin");
  mkdirSync(bin);
  symlinkSync(aipBin, join(bin, "aip"));
  const out = join(work, "out");
  mkdirSync(out);
  const env = { PATH: `${bin}${delimiter}${process.env.PATH}`, AIP_BIN: aipBin };

  const templatesDir = join(clone, "product/templates");
  const names = (args.length ? args : readdirSync(templatesDir, { withFileTypes: true }).filter((e) => e.isDirectory()).map((e) => e.name)).sort();
  for (const name of names) {
    const readme = readFileSync(join(templatesDir, name, "README.md"), "utf8");
    const block = /```sh\n([\s\S]*?)```/u.exec(readme);
    if (!block) { console.log(`FAIL ${name}: README has no sh block`); failures += 1; continue; }
    const dir = join(out, name);
    mkdirSync(dir);
    const commands = block[1].split("\n").filter(Boolean).map((line) => line.replaceAll("/absolute/new-dir", dir).replace(/^AIP_BIN=\S+ /u, ""));
    for (const command of commands) {
      const result = sh(command, clone, env);
      const ok = result.status === 0;
      console.log(`${ok ? "ok  " : "FAIL"} ${name}: ${command}`);
      if (!ok) { failures += 1; console.log(`     ${(result.stderr || result.stdout).trim().split("\n").slice(-6).join("\n     ")}`); break; }
    }
    if (!existsSync(join(dir, "binding.ts"))) { console.log(`FAIL ${name}: the documented gen command left no binding.ts`); failures += 1; }
  }
  const check = sh("node product/tools/templates.mjs check", clone, env);
  console.log(`${check.status === 0 ? "ok  " : "FAIL"} templates check in the clone: ${(check.stdout || check.stderr).trim().split("\n")[0]}`);
  failures += check.status === 0 ? 0 : 1;
} finally {
  rmSync(work, { recursive: true, force: true });
}
process.exit(failures ? 1 : 0);
