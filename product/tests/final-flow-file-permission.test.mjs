// FINAL-09 시나리오 3: 파일 등록 → 처리 Job → 권한 변경 → 결과 조회(권한 철회 후 거부).
// 공식 CLI 서비스, 서버가 띄운 Node worker, 생성 TypeScript binding(제품 SDK 소스), 공식 Python SDK만 쓴다.
//   cargo build -p aip-cli && AIP_BIN=<aip> AIP_TEST_DATABASE_URL=... node --test product/tests/final-flow-file-permission.test.mjs
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { binary, cleanupTemp, run, startFixture } from "../test-support/service-fixture.mjs";
import { pythonRun, sdkEntry, sseSubscribe, tsClient, until } from "./final-support.mjs";

const definition = `
actor Member
resource Member { fields { id: Id } rows read when true }
predicate sharedWith(d: Document, m: Member) = exists Share where doc = d and member = m
resource Document {
  fields { id: Id; owner: Member; title: Text(1..40); fileId: Text(1..80); status: Text(1..10); lines: Int? }
  rows read when owner = actor or sharedWith(this, actor)
  expose create { allow owner = actor; fields owner, title, fileId, status }
  transition record { allow owner = actor; from status = "NEW"; patch lines; to status = "READY" }
  expose read { select id, title, status, lines; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
  expose apply record { target id; bulk maxRows 1; internal }
}
resource Share {
  fields { id: Id; doc: Document; member: Member }
  rows read when member = actor or doc.owner = actor
  expose create { allow true; fields doc, member }
  transition revoke { allow true; from true; delete }
  expose apply revoke { target id; bulk maxRows 1 }
}
operation job analyze {
  input { doc: Document.Id; fileId: Text(1..80) }
  output { lines: Int }
  allow actor != null
  access read.Document, Document.record, files.docs, events.analyzed
  effect managed
  deadline 20s
  implementation "docs.analyze"
}
`;
const extension = `
export async function analyze(input, ctx) {
  const file = await ctx.files.get("docs", input.fileId);
  const text = Buffer.from(file.base64, "base64").toString("utf8");
  const lines = text.split("\\n").filter((l) => l.length > 0).length;
  await ctx.data.apply("Document", "record", [input.doc], "record-" + input.doc, { lines });
  await ctx.events.publish("analyzed", "analyzed-" + input.doc, { doc: String(input.doc), lines });
  return { lines };
}
`;

let f;
before(async () => {
  f = await startFixture({
    definition, actors: { alice: 1, bob: 2 }, extensions: { "docs.mjs": extension }, sdkImport: sdkEntry,
    seed: "INSERT INTO ${S}.member(id) VALUES (1),(2);",
    workersConfig: { enable_file_uploads: true },
  });
});
after(async () => { await f?.stop(); cleanupTemp(); });

test("upload → job → share → revoke: access follows the permission at every later read; a revoked principal loses jobs, files and events", { timeout: 240_000 }, async () => {
  const alice = await tsClient(f, "alice");
  const bob = await tsClient(f, "bob");

  const file = await alice.files.put("docs", "notes.txt", new TextEncoder().encode("one\ntwo\nthree\n"), "text/plain");
  const made = await alice.bundle((b) => { b.create("Document", { owner: "1", title: "notes", fileId: file.id, status: "NEW" }); }, { key: "doc-1" });
  const doc = made.created[0].id;
  const job = await alice.jobs.enqueue("analyze", { doc, fileId: file.id }, { key: "analyze-1" });
  await until("analysis", async () => {
    const s = await alice.jobs.status(job.id);
    assert.notEqual(s.status, "FAILED", JSON.stringify(s));
    return s.status === "SUCCEEDED";
  });
  assert.deepEqual(await alice.jobs.result(job.id, "analyze"), { lines: 3 });
  assert.deepEqual((await alice.read({ read: "Document", select: ["id", "status", "lines"] })).rows, [{ id: doc, status: "READY", lines: 3 }]);

  // Before any share the file, the document and the job are the owner's alone.
  assert.deepEqual((await bob.read({ read: "Document", select: ["id"] })).rows, []);
  await assert.rejects(() => bob.files.get(file.id), (e) => /NOT_FOUND|FORBIDDEN/u.test(e.code));
  await assert.rejects(() => bob.jobs.result(job.id, "analyze"), (e) => /NOT_FOUND/u.test(e.code));

  // Permission change 1: the owner shares the document. Bob reads it, and a read subscription of Bob starts with it.
  const shared = await alice.bundle((b) => { b.create("Share", { doc, member: "2" }); }, { key: "share-1" });
  assert.equal(shared.ok, true, JSON.stringify(shared));
  const shareId = shared.created[0].id;
  const bobRows = await bob.read({ read: "Document", select: ["id", "status", "lines"] });
  assert.deepEqual(bobRows.rows, [{ id: doc, status: "READY", lines: 3 }]);
  const subscription = await sseSubscribe(f, "bob", undefined, {
    body: { query: { read: "Document", select: ["id", "lines"], sort: [{ field: "id" }] }, contractFingerprint: f.fingerprint },
  });
  assert.equal(subscription.seen.status, 200, JSON.stringify(subscription.seen));
  await until("bob's snapshot", () => subscription.seen.events.length >= 1);
  assert.deepEqual(subscription.seen.events[0].data.rows, [{ id: doc, lines: 3 }]);

  // The share is not a grant on the file or the job: those stay with the owner's principal.
  await assert.rejects(() => bob.files.get(file.id), (e) => /NOT_FOUND|FORBIDDEN/u.test(e.code));
  await assert.rejects(() => bob.jobs.result(job.id, "analyze"), (e) => /NOT_FOUND/u.test(e.code));

  // Permission change 2: the share is withdrawn. The next read is empty and the subscription's next snapshot drops the row.
  const withdrawn = await alice.apply({ apply: "Share.revoke", target: { ids: [shareId] } }, { key: "unshare-1" });
  assert.equal(withdrawn.ok, true, JSON.stringify(withdrawn));
  assert.deepEqual((await bob.read({ read: "Document", select: ["id"] })).rows, []);
  await until("bob's subscription to drop the row", () => subscription.seen.events.some((e) => e.data.rows?.length === 0), { tries: 120 });
  subscription.close();
  assert.equal((await alice.read({ read: "Document", select: ["id"] })).rows.length, 1, "the owner keeps the document");

  // Permission change 3: the operator revokes the owner's principal. Every managed route refuses the old token at once.
  run(binary, ["service", "principal", "--config", f.configPath, "revoke", "--subject", "alice"]);
  for (const call of [
    () => alice.jobs.status(job.id), () => alice.jobs.result(job.id, "analyze"), () => alice.files.get(file.id),
    () => alice.events.read("analyzed", { after: "0" }), () => alice.read({ read: "Document", select: ["id", "title"] }),
  ]) await assert.rejects(call, (e) => /UNAUTHENTICATED/u.test(e.code), String(call));
  // SDK read cache: a result cached before the revocation may be served until its server-declared maxAgeMs (at most 1 s); it is the
  // only path that still answers, it never reaches the server, and it expires on its own.
  const stale = await alice.read({ read: "Document", select: ["id"] }).then((r) => ({ cached: r.cached }), (e) => ({ code: e.code }));
  assert.ok(stale.cached === true || /UNAUTHENTICATED/u.test(stale.code), JSON.stringify(stale));
  await new Promise((resolve) => setTimeout(resolve, 1200));
  await assert.rejects(() => alice.read({ read: "Document", select: ["id"] }), (e) => /UNAUTHENTICATED/u.test(e.code));
  const py = pythonRun(f, `
from aip_sdk import AipError
try:
    client.jobs.status(${JSON.stringify(job.id)})
    out = "allowed"
except AipError as e:
    out = e.code
print(json.dumps(out))
`, { token: "alice" });
  assert.equal(py, "WIRE.UNAUTHENTICATED");

  // Re-binding the same subject does not resurrect the revoked token: revocation raised the principal's minimum issue time.
  run(binary, ["service", "principal", "--config", f.configPath, "bind", "--subject", "alice", "--actor", "1"]);
  const again = await tsClient(f, "alice");
  await assert.rejects(() => again.jobs.status(job.id), (e) => /UNAUTHENTICATED/u.test(e.code));
  await assert.rejects(() => again.read({ read: "Document", select: ["id", "status"] }), (e) => /UNAUTHENTICATED/u.test(e.code));
  // The business data stayed: another principal of the same actor would still own it, and the share holder never gained anything.
  assert.equal(f.sql("SELECT count(*) FROM ${S}.document"), "1");
});
