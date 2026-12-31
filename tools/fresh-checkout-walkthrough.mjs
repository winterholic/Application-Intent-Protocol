#!/usr/bin/env node
// DX-08: executes the commands a new reader would copy out of each template README, in a brand-new clone of the committed HEAD
// (not the working tree), so a file that exists only in someone's checkout, a renamed path or a command that no longer works
// fails here. Needs a built `aip` (AIP_BIN or target/debug/aip) and AIP_TEST_DATABASE_URL for the `run` step.
//
//   node tools/fresh-checkout-walkthrough.mjs [--repo <path-or-url>] [--ref <ref>] [template...]
import { spawnSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = resolve(dirname(fileURLToPath(import.meta.url)), "..");
function selection(argv) {
  const usage = "usage: fresh-checkout-walkthrough.mjs [--repo <path-or-url>] [--ref <ref>] [template...]";
  const options = {}, templates = [];
  for (let i = 0; i < argv.length; i++) {
    const token = argv[i];
    if (!token.trim()) throw new Error(usage);
    if (!token.startsWith("-")) { templates.push(token); continue; }
    if (!["--repo", "--ref"].includes(token) || Object.hasOwn(options, token)) throw new Error(usage);
    const value = argv[++i];
    if (!value?.trim() || value.startsWith("-")) throw new Error(usage);
    options[token] = value;
  }
  if (new Set(templates).size !== templates.length) throw new Error("duplicate template in selection");
  return { repo: options["--repo"] ?? here, ref: options["--ref"] ?? "HEAD", templates };
}
let chosen;
try { chosen = selection(process.argv.slice(2)); }
catch (error) { process.stderr.write(`${error.message}\n`); process.exit(2); }
const { repo, ref, templates } = chosen;
const aipBin = resolve(process.env.AIP_BIN ?? join(here, "target/debug/aip"));
if (!existsSync(aipBin)) { process.stderr.write(`no aip binary at ${aipBin}; build it or set AIP_BIN\n`); process.exit(2); }

const work = mkdtempSync(join(tmpdir(), "aip-fresh-"));
const sh = (command, cwd, env = {}) => spawnSync("bash", ["-ceu", command], { cwd, encoding: "utf8", env: { ...process.env, ...env }, timeout: 300_000, maxBuffer: 16 << 20 });
const succeeded = result => result.status === 0 && !result.error && !result.signal;
const git = (args, cwd) => spawnSync("git", args, { cwd, encoding: "utf8", timeout: 300_000, maxBuffer: 16 << 20 });
function commitAt(clone, ref) {
  const result = git(["rev-parse", "--verify", `${ref}^{commit}`], clone);
  const sha = result.stdout?.trim();
  return succeeded(result) && /^(?:[a-f0-9]{40}|[a-f0-9]{64})$/u.exec(sha)?.[0] === sha ? sha : null;
}

// The documented /absolute/new-dir is a pathname placeholder. Keep the
// actual temporary path out of shell source; parameter expansion is data,
// not another round of shell interpretation. Support bare and directly
// quoted path tokens, including a suffix such as /binding.ts.
function withOutputPath(block) {
  return block.replace(/(["'])?\/absolute\/new-dir(?=$|[/"'\s;|&<>()])/gu, (_value, quote) => {
    const variable = '${AIP_FRESH_OUTPUT_DIR}';
    if (quote === '"') return '"' + variable;
    if (quote === "'") return '"' + variable + '"' + "'";
    return '"' + variable + '"';
  });
}

// The existing six generated READMEs have these five exact independent
// commands. Preserve their per-command acceptance evidence in the one
// shell, reporting a success only after its command's exit succeeded.
// For other shell blocks do not try to parse shell grammar or invent
// physical-line successes; execute the block and report its real outcome.
function documentedCommands(name) {
  return [
    `node product/tools/app-manifest.mjs product/templates/${name}`,
    "mkdir -p /absolute/new-dir",
    `aip service check product/templates/${name}/app.aip`,
    `aip service gen product/templates/${name}/app.aip --out /absolute/new-dir/binding.ts`,
    `AIP_BIN="$(command -v aip)" node product/tools/templates.mjs run ${name}`,
  ];
}

function failedMessage(result) {
  const output = result.stderr?.trim() || result.stdout?.trim() || result.error?.message ||
    `shell block exited with status ${result.status ?? result.signal ?? "unknown"}`;
  return output.split("\n").slice(-6).join("\n     ");
}

function runReadmeBlock(name, block, clone, env) {
  const commands = block.split("\n").filter(Boolean);
  const documented = documentedCommands(name);
  const canonical = commands.length === documented.length && commands.every((line, index) => line === documented[index]);
  if (!canonical) {
    const result = sh(withOutputPath(block), clone, env);
    const ok = succeeded(result);
    console.log(`${ok ? "ok  " : "FAIL"} ${name}: README shell block`);
    if (!ok) console.log(`     ${failedMessage(result)}`);
    return ok;
  }

  const marker = `aip-fresh-step-${randomUUID()}`;
  const receiptFile = join(work, marker);
  writeFileSync(receiptFile, "", { flag: "wx", mode: 0o600 });
  // The shell writes completion evidence into an owned side file, not
  // stdout, so no application output can be mistaken for a receipt.
  const script = commands.map((command, index) =>
    `${withOutputPath(command)}\nprintf '%s\\n' '${marker}:${index}' >> "$AIP_FRESH_RECEIPTS"`).join("\n");
  const result = sh(script, clone, { ...env, AIP_FRESH_RECEIPTS: receiptFile });
  const receipts = existsSync(receiptFile) ? readFileSync(receiptFile, "utf8").split(/\r?\n/u).filter(Boolean) : [];
  rmSync(receiptFile, { force: true });
  let completed = 0;
  while (completed < commands.length && receipts[completed] === `${marker}:${completed}`) {
    console.log(`ok   ${name}: ${commands[completed]}`);
    completed++;
  }
  if (succeeded(result) &&
      completed === commands.length && receipts.length === commands.length) return true;
  console.log(`FAIL ${name}: ${commands[completed] ?? "README shell block completion"}`);
  console.log(`     ${failedMessage(result)}`);
  return false;
}

let failures = 0;
try {
  const clone = join(work, "checkout");
  const cloned = git(["clone", "--quiet", "--no-hardlinks", repo, clone]);
  if (!succeeded(cloned)) throw new Error(`git clone failed: ${failedMessage(cloned)}`);
  const requested = commitAt(clone, ref) ?? (ref === "HEAD" ? null : commitAt(clone, `refs/remotes/origin/${ref.replace(/^refs\/heads\//u, "")}`));
  if (!requested) throw new Error(`git ref ${ref} does not resolve to a committed revision in the clone`);
  if (ref !== "HEAD") {
    const checkedOut = git(["checkout", "--quiet", "--detach", requested], clone);
    if (!succeeded(checkedOut)) throw new Error(`git checkout ${ref} failed: ${failedMessage(checkedOut)}`);
  }
  const commit = commitAt(clone, "HEAD");
  if (commit !== requested) throw new Error("fresh checkout did not resolve the requested commit");
  console.log(`fresh clone of ${repo} at ${commit}`);

  // `aip` on PATH, exactly as the README writes it; nothing else from the original checkout is visible.
  const bin = join(work, "bin");
  mkdirSync(bin);
  symlinkSync(aipBin, join(bin, "aip"));
  const out = join(work, "out");
  mkdirSync(out);
  const env = { PATH: `${bin}${delimiter}${process.env.PATH}`, AIP_BIN: aipBin };

  const templatesDir = join(clone, "product/templates");
  const available = existsSync(templatesDir) ? readdirSync(templatesDir, { withFileTypes: true }).filter((e) => e.isDirectory()).map((e) => e.name) : [];
  if (!available.length) throw new Error("no templates registered in the fresh checkout");
  for (const name of templates) if (!available.includes(name)) throw new Error(`unknown template ${name} in the fresh checkout`);
  const names = (templates.length ? templates : available).sort();
  for (const name of names) {
    let readme;
    try { readme = readFileSync(join(templatesDir, name, "README.md"), "utf8"); }
    catch { console.log(`FAIL ${name}: README is missing or unreadable`); failures += 1; continue; }
    const block = /```sh\n([\s\S]*?)```/u.exec(readme);
    if (!block) { console.log(`FAIL ${name}: README has no sh block`); failures += 1; continue; }
    const dir = join(out, name);
    mkdirSync(dir);
    if (!runReadmeBlock(name, block[1], clone, { ...env, AIP_FRESH_OUTPUT_DIR: dir })) failures += 1;
    const binding = join(dir, "binding.ts");
    if (!existsSync(binding)) { console.log(`FAIL ${name}: the documented gen command left no binding.ts`); failures += 1; }
    else {
      const stat = statSync(binding, { throwIfNoEntry: false });
      if (!stat?.isFile() || stat.size === 0) {
        console.log(`FAIL ${name}: the documented gen command left no nonempty binding.ts file`);
        failures += 1;
      }
    }
  }
  const check = sh("node product/tools/templates.mjs check", clone, env);
  const checked = succeeded(check);
  console.log(`${checked ? "ok  " : "FAIL"} templates check in the clone: ${(check.stdout || check.stderr || "").trim().split("\n")[0]}`);
  if (!checked) { failures += 1; console.log(`     ${failedMessage(check)}`); }
} catch (error) {
  failures += 1;
  process.stderr.write(`${error.message ?? error}\n`);
} finally {
  rmSync(work, { recursive: true, force: true });
}
process.exit(failures ? 1 : 0);
