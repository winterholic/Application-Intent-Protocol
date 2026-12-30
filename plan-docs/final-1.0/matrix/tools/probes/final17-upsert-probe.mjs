// FINAL-17 탐침: 제품 경로(aip 바이너리 + PostgreSQL + HTTP)에서 공개 upsert 동시 요청이 한 행으로 모이는지, 다른 주체가 막히는지 읽는다.
import { startFixture, cleanupTemp } from "../../../../../product/test-support/service-fixture.mjs";
const def = `resource Member { fields { id: Id } rows read when id = actor }
actor Member
resource Counter {
  fields { id: Id; owner: Member; code: Text(1..20); hits: Int(0..100) }
  rows read when owner = actor
  unique owner, code
  expose read { select id, owner, code, hits; sort id; budget { rows 10; depth 1; deadline 2s; cost 100 } }
  expose create { allow owner = actor; fields owner, code, hits }
  transition bump { from true; allow owner = actor; to hits = hits + 1 }
  expose apply bump { target id; bulk maxRows 1 }
  expose upsert { key owner, code; onConflict bump }
}`;
const f = await startFixture({ definition: def, actors: { alice: 1, bob: 2 }, seed: "INSERT INTO ${S}.member(id) VALUES (1),(2);", python: false });
try {
  const call = (n, token = "alice", owner = "1") => f.post("/apply", { key: `up-${token}-${n}-0001`, request: { upsert: "Counter", values: { owner, code: "sku", hits: 0 } } }, { token });
  const results = [];
  for (let round = 0; round < 3; round++) results.push(...await Promise.all(Array.from({ length: 8 }, (_, i) => call(round * 8 + i))));
  const retry = results.filter(r => r.body.code === "WIRE.CONFLICT").length;
  const bad = results.filter(r => !r.body.ok && r.body.code !== "WIRE.CONFLICT").map(r => r.body.code);
  const other = await call(99, "bob", "1");
  console.log("ok", results.filter(r => r.body.ok).length, "conflict(retryable)", retry, "other-errors", JSON.stringify(bad));
  console.log("rows", f.sql("SELECT count(*) FROM ${S}.counter WHERE owner_id=1 AND code='sku'"), "hits", f.sql("SELECT hits FROM ${S}.counter WHERE owner_id=1 AND code='sku'"), "okCount-1 expected hits");
  console.log("foreign-owner-upsert", other.body.ok, other.body.code);
} finally { await f.stop(); cleanupTemp(); }
