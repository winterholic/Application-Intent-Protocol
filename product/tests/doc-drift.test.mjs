// FINAL-14: documentation that names a command, a flag, a file, a link target or an error code must name one that exists.
// `doc-aip-examples.test.mjs` already runs the ```aip examples through `aip service check`; this covers the rest of what a
// new developer copies out of the docs and what breaks silently when the CLI, the layout or the code table moves:
//   1. every `aip ...` command line (fenced sh blocks and inline code) names a real subcommand and real flags of the built CLI;
//   2. every relative markdown link, its `#anchor`, and every repo-rooted path in inline code exists;
//   3. every WIRE./DEF./CLIENT. error code mentioned is in `aip diagnostics --json`.
// Extraction is tested on its own below, so a parser regression cannot make the checks pass by finding nothing.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { test } from "node:test";

const root = resolve(import.meta.dirname, "../..");
const bin = resolve(process.env.AIP_BIN ?? resolve(root, process.env.CARGO_TARGET_DIR || "target", "debug/aip"));

const docs = ["README.md", ...readdirSync(join(root, "product")).filter((name) => name.endsWith(".md")).sort().map((name) => `product/${name}`)];
const text = (doc) => readFileSync(join(root, doc), "utf8");

// Links to files another track has not written yet: "<doc> -> <target as written>" with the reason. Each entry is removed when the
// file lands; the test fails if a listed link already resolves.
const PENDING_LINKS = new Map([]);
// VERIFICATION.md is a dated log of what was run; it quotes an external adapter's own codes.
const FOREIGN_CODES = new Set(["product/VERIFICATION.md CLIENT.BAD_ARGUMENT"]);

/** Fenced-code lines and the lines outside fences, with 1-based numbers; `info` is the fence language. */
export function scan(markdown) {
  const fenced = [];
  const prose = [];
  let open;
  markdown.split(/\r?\n/).forEach((line, index) => {
    const fence = /^\s{0,3}(`{3,}|~{3,})([^`]*)$/.exec(line);
    if (open) {
      if (fence && fence[1][0] === open.marker && fence[1].length >= open.length && fence[2].trim() === "") open = undefined;
      else fenced.push({ line: index + 1, text: line, info: open.info });
    } else if (fence) open = { marker: fence[1][0], length: fence[1].length, info: fence[2].trim().split(/\s+/)[0] };
    else prose.push({ line: index + 1, text: line });
  });
  return { fenced, prose };
}

const SHELL = new Set(["sh", "bash", "shell", "console", "zsh"]);

/** Shell command lines: backslash continuations joined, trailing comments dropped. */
export function shellCommands(fenced) {
  const out = [];
  let pending;
  for (const { line, text, info } of fenced) {
    if (!SHELL.has(info)) { pending = undefined; continue; }
    const joined = pending ? { line: pending.line, text: `${pending.text} ${text.trim()}` } : { line, text };
    if (/\\\s*$/.test(text)) { pending = { line: joined.line, text: joined.text.replace(/\\\s*$/, "") }; continue; }
    pending = undefined;
    out.push({ line: joined.line, text: joined.text.replace(/\s#.*$/, "") });
  }
  return out;
}

const AIP_CALL = /(?:^|[\s(;&|`$])(?:\.?\.?\/?(?:[\w.-]+\/)*)?aip\s+((?:service|explain-code|diagnostics|check|core|diff|migrate|gen-ts|parse|ddl|ir|explain|run|token|contract|rekey|check-docs)\b.*)$/;

/** The `aip` invocations on a line: the tokens after `aip`, for shell lines and for inline code spans. */
export function aipInvocations(commands) {
  return commands.flatMap(({ line, text }) => {
    const m = AIP_CALL.exec(text);
    return m ? [{ line, tokens: m[1].trim().split(/\s+/) }] : [];
  });
}

export function inlineAip(prose) {
  return prose.flatMap(({ line, text }) => [...text.matchAll(/`((?:\.\/)?aip (?:service|explain-code|diagnostics)\b[^`]*)`/g)].map((m) => ({ line, text: m[1] })));
}

const helpCache = new Map();
function help(path) {
  const key = path.join(" ");
  if (!helpCache.has(key)) {
    const result = spawnSync(bin, [...path, "--help"], { encoding: "utf8", timeout: 30_000 });
    helpCache.set(key, result.status === 0 ? result.stdout : null);
  }
  return helpCache.get(key);
}

/** Resolve the subcommand path of one invocation; flags are valid when any level of the path documents them. */
export function judge(tokens) {
  const path = [];
  const levels = [];
  for (const token of tokens) {
    if (!/^[a-z][a-z-]*$/.test(token)) continue;
    const text = help([...path, token]);
    if (text === null) { if (path.length) continue; break; }
    path.push(token);
    levels.push(text);
  }
  if (!path.length) return { path, missing: [`command ${tokens[0]}`] };
  const flags = tokens.filter((token) => /^--[a-z][a-z0-9-]*/.test(token)).map((token) => /^--[a-z][a-z0-9-]*/.exec(token)[0]);
  return { path, missing: flags.filter((flag) => !levels.some((level) => level.includes(flag))) };
}

test("extraction finds fenced shell commands, joins continuations and drops comments", () => {
  const md = ["text `aip service check app.aip` inline", "```sh", "aip service gen app.aip \\", "  --wire decimal --out b.ts   # note", "$ export X=1", "```", "```json", "aip service nope", "```"].join("\n");
  const { fenced, prose } = scan(md);
  const found = aipInvocations(shellCommands(fenced));
  assert.deepEqual(found, [{ line: 3, tokens: ["service", "gen", "app.aip", "--wire", "decimal", "--out", "b.ts"] }]);
  assert.deepEqual(inlineAip(prose), [{ line: 1, text: "aip service check app.aip" }]);
  assert.deepEqual(aipInvocations([{ line: 1, text: "FP=$(aip service gen x.aip --out y)" }])[0].tokens.slice(0, 2), ["service", "gen"]);
  assert.deepEqual(aipInvocations([{ line: 1, text: "./target/debug/aip check examples/a/app.aipoc" }])[0].tokens[0], "check");
  assert.deepEqual(aipInvocations([{ line: 1, text: "cat aip-notes.txt" }]), []);
});

test("an unknown subcommand or flag is reported, a flag of a parent level is accepted", () => {
  assert.deepEqual(judge(["service", "check", "a.aip"]).missing, []);
  assert.deepEqual(judge(["service", "check", "a.aip", "--no-such-flag"]).missing, ["--no-such-flag"]);
  assert.deepEqual(judge(["service", "principal", "--config", "c.json", "bind", "--subject", "s", "--actor", "1"]).missing, []);
  assert.deepEqual(judge(["service", "principal", "bind", "--nonsense", "x"]).missing, ["--nonsense"]);
  assert.equal(judge(["explain-code", "WIRE.BAD_VALUE", "--json"]).path[0], "explain-code");
});

test("every aip command line in the docs names a real subcommand and real flags", () => {
  const failures = [];
  let checked = 0;
  for (const doc of docs) {
    const { fenced, prose } = scan(text(doc));
    const calls = [...aipInvocations(shellCommands(fenced)), ...aipInvocations(inlineAip(prose))];
    for (const { line, tokens } of calls) {
      checked += 1;
      const { path, missing } = judge(tokens);
      if (missing.length) failures.push(`${doc}:${line}: aip ${path.join(" ") || tokens[0]} -> ${missing.join(", ")}`);
    }
  }
  assert.ok(checked >= 100, `only ${checked} command lines found; the extractor stopped matching`);
  assert.deepEqual(failures, []);
});

const slug = (heading) => heading.trim().toLowerCase().replace(/[`*_~]/g, "").replace(/[^\p{L}\p{N}\s-]/gu, "").replace(/\s/g, "-");
export function anchors(markdown) {
  const seen = new Map();
  return new Set(scan(markdown).prose.flatMap(({ text: line }) => {
    const m = /^#{1,6}\s+(.*?)\s*#*\s*$/.exec(line);
    if (!m) return [];
    const base = slug(m[1]);
    const n = seen.get(base) ?? 0;
    seen.set(base, n + 1);
    return [n ? `${base}-${n}` : base];
  }));
}

test("anchor slugs follow the host's rules", () => {
  assert.deepEqual([...anchors("# 5.3 앱별 빌드/패키징 (WBS 9.2)\n## `aip` 명령\n## 같은 제목\n## 같은 제목")], ["53-앱별-빌드패키징-wbs-92", "aip-명령", "같은-제목", "같은-제목-1"]);
});

test("every relative link, anchor and repo-rooted path in the docs exists", () => {
  const failures = [];
  const stillPending = [];
  let checked = 0;
  const pathRule = /`((?:product|spec|docs|plan-docs|crates|spikes|scripts|prototype|examples|\.github)\/[A-Za-z0-9_./@-]+)`/g;
  for (const doc of docs) {
    const { prose } = scan(text(doc));
    for (const { line, text: content } of prose) {
      for (const m of content.matchAll(/\]\(([^)\s]+)\)/g)) {
        if (/^(?:[a-z][a-z0-9+.-]*:|#)/i.test(m[1]) && !m[1].startsWith("#")) continue;
        const [target, anchor] = m[1].split("#");
        const file = target ? resolve(root, dirname(doc), target) : join(root, doc);
        checked += 1;
        const key = `${doc} -> ${target}`;
        if (!existsSync(file)) {
          if (PENDING_LINKS.has(key)) { continue; }
          failures.push(`${doc}:${line}: link ${m[1]} does not exist`);
          continue;
        }
        if (PENDING_LINKS.has(key)) stillPending.push(key);
        if (anchor && file.endsWith(".md") && !anchors(readFileSync(file, "utf8")).has(decodeURIComponent(anchor).toLowerCase())) {
          failures.push(`${doc}:${line}: ${m[1]} has no such heading`);
        }
      }
      for (const m of content.matchAll(pathRule)) {
        const path = m[1];
        if (path.includes("..") || path.endsWith("/") || /(?:^|\/)target(?:\/|$)/.test(path)) continue;
        checked += 1;
        if (!existsSync(join(root, path))) failures.push(`${doc}:${line}: path ${path} does not exist`);
      }
    }
  }
  assert.ok(checked >= 500, `only ${checked} references found; the extractor stopped matching`);
  assert.deepEqual(stillPending, [], "these links now resolve: remove them from PENDING_LINKS");
  assert.deepEqual(failures, []);
});

test("every repo path a documented shell command names exists", () => {
  const failures = [];
  let checked = 0;
  for (const doc of docs) {
    for (const { line, text: command } of shellCommands(scan(text(doc)).fenced)) {
      for (const token of command.split(/\s+/)) {
        const path = token.replace(/^["'`(]+|["'`);,]+$/g, "").replace(/^\.\//, "");
        if (!/^(?:product|spec|docs|plan-docs|crates|spikes|scripts|prototype|examples|\.github)\/[A-Za-z0-9_./@-]+$/.test(path)) continue; // `tools/` is relative to a packaged bundle, not the repo
        if (path.endsWith("/") || /(?:^|\/)(?:target|node_modules)(?:\/|$)/.test(path)) continue;
        // Arguments that name something the command creates (--out, a new directory) are not inputs.
        if (/\s(?:--out|--mapping-out|--pack-destination|-w)\s+\S*$/.test(command.slice(0, command.indexOf(token) + token.length))) continue;
        checked += 1;
        if (!existsSync(join(root, path))) failures.push(`${doc}:${line}: ${path} does not exist`);
      }
    }
  }
  assert.ok(checked >= 30, `only ${checked} paths found; the extractor stopped matching`);
  assert.deepEqual(failures, []);
});

test("every error code the docs mention is in the code table", () => {
  const listing = spawnSync(bin, ["diagnostics", "--json"], { encoding: "utf8", maxBuffer: 1 << 26 });
  assert.equal(listing.status, 0, listing.stderr);
  const known = new Set(JSON.parse(listing.stdout).map((entry) => entry.code));
  assert.ok(known.has("WIRE.BAD_VALUE") && known.has("DEF.UNKNOWN_FIELD") && known.has("CLIENT.PROTOCOL_ERROR"));
  const failures = [];
  let checked = 0;
  for (const doc of docs) {
    text(doc).split(/\r?\n/).forEach((line, index) => {
      for (const m of line.matchAll(/\b((?:WIRE|DEF|CLIENT)\.[A-Z][A-Z0-9_]*)(\*?)/g)) {
        // `WIRE.ERASE_*` names a family, not one code.
        if (m[2] === "*" || m[1].endsWith("_")) continue;
        checked += 1;
        if (!known.has(m[1]) && !FOREIGN_CODES.has(`${doc} ${m[1]}`)) failures.push(`${doc}:${index + 1}: ${m[1]}`);
      }
    });
  }
  assert.ok(checked >= 100, `only ${checked} codes found`);
  assert.deepEqual(failures, []);
});


/** Current support claims, not the historical November audit, must agree across entry points. */
export function supportClaimProblems(readme, support) {
  const problems = [];
  const rows = [...support.matchAll(/^\|\s*(\d+)\s*\|[^\n|]+\|\s*(지원|조건부|제외)\s*\|([^\n]+)$/gm)];
  if (rows.length !== 19 || new Set(rows.map(row => row[1])).size !== 19 ||
      rows.some(row => Number(row[1]) < 1 || Number(row[1]) > 19)) {
    problems.push("support table must contain the 19 distinct current capability rows");
  }
  const counts = ["지원", "조건부", "제외"].map(status => rows.filter(row => row[2] === status).length);
  const summary = `지원 ${counts[0]}, 조건부 ${counts[1]}, 제외 ${counts[2]}`;
  const readmeSummaries = [...readme.matchAll(/지원 \d+, 조건부 \d+, 제외 \d+/g)].map(match => match[0]);
  if (readmeSummaries.length !== 2 || readmeSummaries.some(value => value !== summary)) {
    problems.push("README support summaries disagree with the current support table");
  }
  if (!support.includes(`현재 **${summary}**`)) problems.push("SUPPORT current summary disagrees with its rows");
  const tenant = rows.find(row => row[1] === "13");
  const tenantClaim = readme.split(/\r?\n/).find(line => line.includes("tenant 자동 격리는"));
  if (tenant?.[2] === "조건부" && !(tenantClaim?.includes("조건부 지원") && tenantClaim.includes("PostgreSQL") && tenantClaim.includes("활성화"))) {
    problems.push("README must state the conditional PostgreSQL opt-in tenant boundary");
  }
  const policy = rows.find(row => row[1] === "9")?.[3] ?? "";
  if (!policy.includes("기본 `count`는 `rows read`를 적용") || !policy.includes("`release count public`은 명시적 예외") ||
      !support.includes("`release count`는 `sourceAccess`와 `where`가 고른 모집단 중 호출자가 읽을 수 있는 행")) {
    problems.push("support policy row must agree with the detailed private-by-default count contract");
  }
  return problems;
}

test("current support claims agree across README and SUPPORT", () => {
  const readme = text("README.md");
  const support = text("product/SUPPORT.md");
  assert.deepEqual(supportClaimProblems(readme, support), []);
  assert.ok(supportClaimProblems(readme.replace("지원 11, 조건부 8, 제외 0", "지원 11, 조건부 7, 제외 1"), support).length);
  assert.ok(supportClaimProblems(readme.replace("조건부 지원이다", "제외한다"), support).length);
  assert.ok(supportClaimProblems(readme, support.replace("기본 `count`는 `rows read`를 적용", "`count`는 `rows read`를 상속하지 않음")).length);
  assert.ok(supportClaimProblems(readme, support.replace(/^\| 13 \|[^\n]+\n/m, "")).length);
});
