// A generic notification service against a test-owned HTTP mail submission sink.
// This is a provider-interface integration test, NOT SMTP/MIME or an external
// mailbox delivery test. No network destination or email address leaves the fixture.
// Run with AIP_BIN, AIP_TEST_DATABASE_URL and the official Node SDK environment.
import assert from "node:assert/strict";
import { test } from "node:test";
import { cleanupTemp, startFixture } from "../test-support/service-fixture.mjs";
import { fakeProvider, sdkEntry, tsClient, until } from "./final-support.mjs";

const definition = `
actor Operator
resource Operator { fields { id: Id } rows read when id = actor }
resource Dispatch {
  fields { id: Id; operator: Operator; subject: Text(1..80); body: Text(1..200); delivered: Bool }
  rows read when operator = actor
  expose create { allow operator = actor; fields operator, subject, body, delivered }
  transition delivered { allow operator = actor; from delivered = false; to delivered = true }
  expose read { select id, subject, body, delivered; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
  expose apply delivered { target id; bulk maxRows 1; internal }
}
operation job submit {
  input { dispatch: Dispatch.Id; attempt: Int(1..10) }
  output { accepted: Bool }
  allow actor != null
  access read.Dispatch, Dispatch.delivered, http.mailbox
  effect managed
  deadline 30s
  implementation "notification.submit"
}
`;

const extension = `
export async function submit(input, ctx) {
  const page = await ctx.data.read({ read: "Dispatch", select: ["id", "subject", "body", "delivered"] });
  const row = page.rows.find((item) => String(item.id) === String(input.dispatch));
  if (!row) throw new Error("dispatch not found");
  if (row.delivered) return { accepted: true };
  const reply = await ctx.http.call("mailbox", {
    message: String(row.id), recipient: "fixture@notifications.invalid",
    subject: row.subject, body: row.body
  }, "mail-" + row.id + "-" + input.attempt);
  if (reply.status !== 202) return { accepted: false };
  await ctx.data.apply("Dispatch", "delivered", [row.id], "delivered-" + row.id);
  return { accepted: true };
}
`;

test("ordinary notification submission recovers after a temporary sink outage and persists exactly one delivery", { timeout: 120_000 }, async () => {
  let fixture;
  let sink;
  try {
    const delivered = [];
    let accepting = false;
    sink = await fakeProvider((request) => {
      if (request.method !== "POST" || request.url !== "/submit") return { status: 404 };
      if (!accepting) return { status: 503, body: { accepted: false } };
      delivered.push(JSON.parse(request.body));
      return { status: 202, body: { accepted: true } };
    });
    fixture = await startFixture({
      definition,
      actors: { operator: 1 },
      seed: "INSERT INTO ${S}.operator(id) VALUES (1);",
      extensions: { "notification.mjs": extension },
      sdkImport: sdkEntry,
      workersConfig: { integrations: [{
        name: "mailbox", url: sink.url + "/submit", method: "POST",
        timeout_ms: 3000, max_request_bytes: 4096, max_response_bytes: 1024, allow_loopback: true,
      }] },
    });
    let client = await tsClient(fixture, "operator");
    const create = await client.bundle((b) => b.create("Dispatch", {
      operator: "1", subject: "Monthly report ready", body: "The synthetic report can now be reviewed.", delivered: false,
    }), { key: "dispatch-create" });
    const [{ id }] = create.created;
    const state = async () => (await client.read({ read: "Dispatch", select: ["id", "delivered"] })).rows;
    const run = async (attempt) => {
      const job = await client.jobs.enqueue("submit", { dispatch: id, attempt }, { key: "submission-" + attempt });
      const terminal = await until("notification " + job.id, async () => {
        const status = await client.jobs.status(job.id);
        return ["SUCCEEDED", "FAILED", "CANCELLED"].includes(status.status) ? status : null;
      }, { tries: 300 });
      assert.equal(terminal.status, "SUCCEEDED", JSON.stringify(terminal));
      return { id: job.id, result: await client.jobs.result(job.id, "submit") };
    };

    const failed = await run(1);
    assert.deepEqual(failed.result, { accepted: false });
    assert.equal(delivered.length, 0);
    assert.equal(fixture.sql("SELECT delivered FROM ${S}.dispatch"), "f");

    accepting = true;
    const recovered = await run(2);
    assert.deepEqual(recovered.result, { accepted: true });
    assert.equal(delivered.length, 1);
    assert.deepEqual(delivered[0], {
      message: id, recipient: "fixture@notifications.invalid",
      subject: "Monthly report ready", body: "The synthetic report can now be reviewed.",
    });
    assert.equal(fixture.sql("SELECT delivered FROM ${S}.dispatch"), "t");
    assert.deepEqual(await state(), [{ id, delivered: true }]);

    await fixture.restart();
    client = await tsClient(fixture, "operator");
    assert.deepEqual(await state(), [{ id, delivered: true }], "delivery survives service restart");
    assert.deepEqual(await run(2), recovered, "same job key returns its original receipt after restart");
    assert.deepEqual((await run(3)).result, { accepted: true }, "already delivered dispatch needs no new submission");
    assert.equal(sink.requests.length, 2, "only the unavailable call and successful submit reached the sink");
    assert.equal(delivered.length, 1);
  } finally {
    try { await fixture?.stop(); } finally {
      try { await sink?.close(); } finally { cleanupTemp(); }
    }
  }
});
