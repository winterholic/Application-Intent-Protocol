// The account client keeps the typed client's type: `accounts.connect(binding)` resolves to what `connect(...)` returns, results are
// typed, and the compiler rejects what the runtime would refuse. Runs the pinned product SDK toolchain under --strict.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { test } from "node:test";

const root = resolve(import.meta.dirname, "../..");
const tsc = process.env.AIP_TSC || join(root, "product/sdk-toolchain/node_modules/.bin/tsc");
const typeRoots = join(root, "product/sdk-toolchain/node_modules/@types");
const sdk = join(root, "product/sdk/index.ts");

const header = `import { connect, createAccounts, AccountError, memoryCookieStore, type Accounts, type AccountErrorKind } from ${JSON.stringify(sdk)};
declare const binding: Parameters<typeof connect>[2];
const accounts: Accounts = createAccounts({ base: "https://api.example.test", cookies: memoryCookieStore() });
`;
const good = header + `
export async function main(): Promise<AccountErrorKind | number> {
  const session = await accounts.logIn({ email: "a@b.co", password: "x" });
  const expiresAt: number = session.expiresAt;
  const client = await accounts.connect(binding);
  const same: Awaited<ReturnType<typeof connect>> = client;
  void same;
  const reset: { resetToken: string } = await accounts.confirmPasswordReset({ code: "123456" });
  void reset;
  await accounts.requestPasswordRecovery({ email: "a@b.co" });
  const recovered: { resetToken: string } = await accounts.verifyRecoveryCode({ email: "a@b.co", code: "12345678" });
  await accounts.recoverPassword({ email: "a@b.co", resetToken: recovered.resetToken, newPassword: "x" });
  await accounts.signUp({ email: "a@b.co", password: "x" });
  try { await accounts.logOut(); } catch (error) { if (error instanceof AccountError) return error.kind; }
  const mode: "session" | "apiKey" = accounts.mode;
  void mode;
  const sessions: "token" | "cookie" = createAccounts({ base: "https://api.example.test", session: "cookie", cookies: memoryCookieStore() }).sessionMode;
  void sessions;
  return expiresAt;
}
`;
const inside = body => header + `export async function main() {\n${body}\n}\n`;
// Each case names the compiler error it must fail with, so an unrelated error (a broken import, a module setting) cannot pass for it.
const bad = [
  ["a password is a string", inside(`await accounts.logIn({ email: "a@b.co", password: 5 });`), "TS2322"],
  ["cookies are a store or \"browser\"", inside(`createAccounts({ base: "x", cookies: 5 });`), "TS2322"],
  ["the reset token is a string", inside(`await accounts.changePassword({ resetToken: 1, newPassword: "x" });`), "TS2322"],
  ["the recovery code is a string", inside(`await accounts.verifyRecoveryCode({ email: "a@b.co", code: 12345678 });`), "TS2322"],
  ["the session mode is token or cookie", inside(`createAccounts({ base: "x", session: "server" });`), "TS2322"],
  ["recovery needs the address", inside(`await accounts.recoverPassword({ resetToken: "t", newPassword: "x" });`), "TS2741"],
  ["an unknown error kind", inside(`const kind: AccountErrorKind = "made-up"; void kind;`), "TS2322"],
  ["results carry no token", inside(`const session = await accounts.logIn({ email: "a", password: "b" }); void session.accessToken;`), "TS2339"],
];

function compile(source) {
  const dir = mkdtempSync(join(tmpdir(), "aip-accounts-types-"));
  try {
    writeFileSync(join(dir, "case.ts"), source);
    return spawnSync(tsc, ["--noEmit", "--strict", "--target", "esnext", "--module", "nodenext", "--moduleResolution", "nodenext", "--allowImportingTsExtensions",
      "--skipLibCheck", "--pretty", "false", "--typeRoots", typeRoots, join(dir, "case.ts")], { encoding: "utf8", cwd: dir });
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

test("a typed consumer compiles under --strict", () => {
  const result = compile(good);
  assert.equal(result.status, 0, result.stdout + result.stderr);
});

for (const [name, source, code] of bad) {
  test(`the compiler rejects: ${name}`, () => {
    const result = compile(source);
    assert.notEqual(result.status, 0, "this must not type-check");
    const errors = [...result.stdout.matchAll(/error (TS\d+)/g)].map(match => match[1]);
    assert.deepEqual([...new Set(errors)], [code], result.stdout);
  });
}
