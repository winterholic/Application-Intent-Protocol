import { test } from "node:test";
import assert from "node:assert/strict";
import { connect, WriteUnsettled } from "../../../product/sdk/index.ts";

const fingerprint = "d".repeat(64);
type Base = { root: true; maxRows: 5; fields: {}; traverse: {}; filterFields: {}; filter: never; sort: never };
type Contract = { Counter: Base };
type Apply = { "Counter.bump": { idInput: string; idOutput: string; targets: "id"; where: {}; maxRows: 1 } };
type Create = { Counter: { idOutput: string; fields: { owner: string; code: string; hits: number }; optional: never; upsert: { onConflict: "Counter.bump" } } };

function clientFor(replies: unknown[], seen: any[] = []) {
  const binding = { fingerprint, idWire: "decimal-string-v13" as const, readDescriptors: { Counter: { root: true, maxRows: 5, fields: {}, traverse: {} } } };
  return connect<Contract, Apply, {}, {}, {}, Create, {}>("https://api.example.test", null, binding as any, async (input, init) => {
    let body: unknown;
    if (String(input).endsWith("/session")) body = { ok: true, principal: { actorId: null }, remainingMs: null };
    else {
      seen.push(JSON.parse(String((init as RequestInit).body)));
      body = replies.shift() ?? { ok: false, code: "WIRE.INTERNAL" };
    }
    return new Response(JSON.stringify(body), { status: 200, headers: { "content-type": "application/json" } });
  });
}

const candidate = { owner: "1", code: "sku", hits: 0 };

test("upsert sends only the candidate and the update input and validates the receipt", async () => {
  const seen: any[] = [];
  const client: any = clientFor([
    { ok: true, outcome: "created", id: "5", created: "5", tags: ["Counter"], contractFingerprint: fingerprint },
    { ok: true, outcome: "updated", id: "5", changed: ["5"], unchanged: [], tags: ["Counter"], contractFingerprint: fingerprint },
  ], seen);
  const first = await client.upsert({ upsert: "Counter", values: candidate }, { key: "u1" });
  assert.equal(first.ok && first.outcome, "created");
  const second = await client.upsert({ upsert: "Counter", values: candidate, update: {} }, { key: "u2" });
  assert.equal(second.ok && second.outcome, "updated");
  assert.deepEqual(seen[0], { request: { upsert: "Counter", values: candidate }, key: "u1" });
  assert.deepEqual(seen[1].request.update, {});
});

test("a malformed upsert receipt never settles the write", async () => {
  for (const bad of [
    { ok: true, outcome: "created", id: "5", created: "6", tags: ["Counter"] },
    { ok: true, outcome: "created", id: "5", created: "5", changed: ["5"], unchanged: [], tags: ["Counter"] },
    { ok: true, outcome: "updated", id: "5", changed: ["6"], unchanged: [], tags: ["Counter"] },
    { ok: true, outcome: "updated", id: "5", changed: ["5"], unchanged: ["5"], tags: ["Counter"] },
    { ok: true, outcome: "updated", id: "5", created: "5", changed: ["5"], unchanged: [], tags: ["Counter"] },
    { ok: true, outcome: "merged", id: "5", changed: ["5"], unchanged: [], tags: ["Counter"] },
    { ok: true, id: "5", changed: ["5"], unchanged: [], tags: ["Counter"] },
    { ok: true, outcome: "created", id: 5.5, created: 5.5, tags: ["Counter"] },
    { ok: true, outcome: "created", id: "5", created: "5", applied: [], tags: ["Counter"] },
  ]) {
    const client: any = clientFor([bad, bad, bad, bad]);
    await assert.rejects(client.upsert({ upsert: "Counter", values: candidate }, { key: "bad", retries: 1 }), WriteUnsettled, JSON.stringify(bad));
  }
});

test("a business refusal is final and carries the server code", async () => {
  const client: any = clientFor([{ ok: false, code: "WIRE.ALREADY_EXISTS" }]);
  const result = await client.upsert({ upsert: "Counter", values: candidate }, { key: "refused" });
  assert.deepEqual([result.ok, result.code], [false, "WIRE.ALREADY_EXISTS"]);
});

export async function upsertTypeCases() {
  const client = clientFor([]);
  await client.upsert({ upsert: "Counter", values: candidate });
  // @ts-expect-error callers cannot choose the conflict key
  await client.upsert({ upsert: "Counter", values: candidate, key: ["code"] });
  // @ts-expect-error callers cannot choose the conflict transition
  await client.upsert({ upsert: "Counter", values: candidate, onConflict: "bump" });
  // @ts-expect-error values are typed like a create
  await client.upsert({ upsert: "Counter", values: { ...candidate, code: 5 } });
}
