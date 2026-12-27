// FINAL-17 T1 probes as a test: the product path (aip binary, PostgreSQL, HTTP) answers the same as a SQL oracle.
// plan-docs/final-1.0/matrix/tools/probes/ holds the original print-and-compare scripts; this file asserts what they only printed, so a
// regression in aggregates (DATA-01..06), the multi-group report, window functions, the nullable cursor, full-text, the nested filter
// tree (DATA-12) or concurrent public upsert (DATA-21) fails a required gate instead of waiting for someone to read a log.
//
//   cargo build -p aip-cli && node --test --test-concurrency=1 product/tests/final17-t1-probes.test.mjs
import assert from "node:assert/strict";
import { after, test } from "node:test";
import { startFixture, cleanupTemp } from "../test-support/service-fixture.mjs";

const fixtures = [];
after(async () => {
  for (const f of fixtures) await f.stop();
  cleanupTemp();
});
const start = async (spec) => {
  const f = await startFixture({ python: false, ...spec });
  fixtures.push(f);
  return f;
};
const post = async (f, query, token = "user") => (await f.post("/read", { query }, { token })).body;

const MEMBER = `resource Member { fields { id: Id } rows read when id = actor }\nactor Member\n`;

test("aggregate release functions avg, countDistinct and sumProduct equal the SQL oracle, an empty group answers null and zero", { timeout: 300_000 }, async () => {
  const definition = MEMBER + `access everyone(a: Member) = true
resource G { fields { id: Id; owner: Member } rows read when true
  aggregate mean: Decimal(10,2)? { source V; sourceAccess everyone(actor); groupKey g; callerFilter none; rowOutput none; release avg(amt) }
  aggregate uniq: Int { source V; sourceAccess everyone(actor); groupKey g; callerFilter none; rowOutput none; release countDistinct(n) }
  aggregate rev: Decimal(14,4) { source V; sourceAccess everyone(actor); groupKey g; callerFilter none; rowOutput none; release sumProduct(amt, qty) }
  expose read { select id, mean, uniq, rev; sort id; budget { rows 5; depth 1; deadline 1s; cost 100 } } }
resource V { fields { id: Id; g: G; amt: Decimal(10,2); qty: Decimal(4,2); n: Int(0..100) } rows read when true }`;
  const seed = "INSERT INTO ${S}.member(id) VALUES (1); INSERT INTO ${S}.g(id,owner_id) VALUES (1,1),(2,1); INSERT INTO ${S}.v(id,g_id,amt,qty,n) VALUES (1,1,'1.10','2.00',5),(2,1,'2.25','1.50',5),(3,1,'3.00','1.00',7);";
  const f = await start({ definition, seed });
  const body = await post(f, { read: "G", select: ["id", "mean", "uniq", "rev"] });
  assert.equal(body.ok, true, JSON.stringify(body));
  const oracle = f.sql("SELECT avg(amt)::numeric(10,2) || '|' || count(distinct n) || '|' || sum(amt*qty)::numeric(14,4) FROM ${S}.v WHERE g_id=1");
  const [first, empty] = body.rows;
  assert.equal(`${first.mean}|${first.uniq}|${first.rev}`, oracle);
  assert.deepEqual([first.mean, first.uniq, first.rev], ["2.12", 2, "8.5750"]);
  assert.deepEqual([empty.mean, empty.uniq, empty.rev], [null, 0, "0.0000"]);
});

test("a two-key report (value and month) groups, keeps the null group, sums and orders like the SQL oracle", { timeout: 300_000 }, async () => {
  const definition = MEMBER + `resource Sale {
  fields { id: Id; category: Text?; occurred: Time; calendar: Date?; amount: Decimal(8,2) }
  rows read when true
  expose read { select id, category, occurred, amount; sort id; report category.value, occurred.month; reportSum amount; budget { rows 10; depth 1; deadline 2s; cost 200 } }
}`;
  const seed = "INSERT INTO ${S}.member(id) VALUES (1); INSERT INTO ${S}.sale(id,category,occurred,amount) VALUES (1,'a','2026-01-31T23:30:00Z',10),(2,'a','2026-02-01T00:30:00Z',5),(3,NULL,'2026-02-10T00:00:00Z',7),(4,'a','2026-02-20T00:00:00Z',1),(5,'b','2026-01-02T00:00:00Z',100);";
  const f = await start({ definition, seed });
  const body = await post(f, { read: "Sale", report: true, order: "sumDesc", limit: 10 });
  assert.equal(body.ok, true, JSON.stringify(body));
  const served = body.rows.map((r) => [r.group0 ?? "~null", String(r.group1).slice(0, 7), r.count, r.sum].join("|")).join(" ; ");
  const oracle = f.sql("SELECT string_agg(concat_ws('|',c,m,n,s),' ; ' ORDER BY s DESC) FROM (SELECT coalesce(category,'~null') c, to_char(date_trunc('month',occurred AT TIME ZONE 'UTC'),'YYYY-MM') m, count(*) n, sum(amount) s FROM ${S}.sale GROUP BY 1,2) t");
  assert.equal(served, oracle);
  assert.equal(body.rows.length, 4);
});

test("window, report, nullable cursor, full-text and nested filter tree answer like the SQL oracle", { timeout: 300_000 }, async () => {
  const definition = MEMBER + `resource Trade {
  fields { id: Id; market: Text; volume: Int; score: Int?; body: Text }
  rows read when true
  expose read {
    select id, market, volume, score, body
    sort score, id
    filter body.fullText, market.eq, volume.gte
    window top = rank partition market order volume desc
    window run = sum volume partition market order volume rows unbounded preceding
    report market.value; reportSum volume
    budget { rows 4; depth 1; deadline 2s; cost 1000; cursor; nullableCursor; booleanFilter; windowRows 20 }
  }
}`;
  const seed = "INSERT INTO ${S}.member(id) VALUES (1); INSERT INTO ${S}.trade(id,market,volume,score,body) VALUES (1,'a',10,NULL,'red apple pie'),(2,'a',30,5,'green apple'),(3,'a',30,NULL,'blue sky'),(4,'b',7,5,'apple tart'),(5,'b',9,1,'night'),(6,'b',1,NULL,'apple');";
  const f = await start({ definition, seed });
  const ids = (body) => body.rows.map((r) => r.id);
  const column = (statement) => f.sql(statement).split(",");

  // window: rank and running sum per row against window functions in SQL (ties broken by id, the product's stable order).
  const window = await post(f, { read: "Trade", select: ["id", "market", "volume"], window: ["top", "run"] });
  assert.equal(window.ok, true, JSON.stringify(window));
  const oracleWindow = new Map(f.sql("SELECT string_agg(concat_ws('|',id,top,run),',') FROM (SELECT id, rank() OVER (PARTITION BY market ORDER BY volume DESC) top, sum(volume) OVER (PARTITION BY market ORDER BY volume, id ROWS UNBOUNDED PRECEDING) run FROM ${S}.trade) t")
    .split(",").map((entry) => { const [id, top, run] = entry.split("|"); return [id, `${top}|${run}`]; }));
  assert.ok(window.rows.length > 0);
  for (const row of window.rows) assert.equal(`${row.top}|${row.run}`, oracleWindow.get(String(row.id)), `window row ${row.id}`);

  // report: per market count and sum.
  const report = await post(f, { read: "Trade", report: true, order: "sumDesc" });
  const grouped = f.sql("SELECT string_agg(m||'|'||n||'|'||s, ',' ORDER BY s DESC) FROM (SELECT market m, count(*) n, sum(volume) s FROM ${S}.trade GROUP BY market) t");
  assert.equal(report.rows.map((r) => `${r.group0}|${r.count}|${r.sum}`).join(","), grouped);

  // nullable cursor: walking pages of 2 returns every row once, in the order SQL gives with NULLS LAST.
  const order = column("SELECT string_agg(id::text, ',' ORDER BY score NULLS LAST, id) FROM ${S}.trade");
  const walked = [];
  let after;
  for (let page = 0; page < 10; page++) {
    const body = await post(f, { read: "Trade", select: ["id", "score"], sort: [{ field: "score" }, { field: "id" }], limit: 2, ...(after ? { after } : {}) });
    assert.equal(body.ok, true, JSON.stringify(body));
    walked.push(...ids(body));
    if (body.rows.length < 2) break;
    const last = body.rows.at(-1);
    after = { score: last.score, id: last.id };
  }
  assert.deepEqual(walked, order);

  // full-text: the same rows as the SQL text search, in the same sort.
  const text = await post(f, { read: "Trade", select: ["id"], filter: [{ field: "body", op: "fullText", value: "apple" }], sort: [{ field: "score" }, { field: "id" }], limit: 4 });
  assert.deepEqual(ids(text), column("SELECT string_agg(id::text, ',' ORDER BY score NULLS LAST, id) FROM ${S}.trade WHERE to_tsvector('simple', body) @@ plainto_tsquery('simple','apple')"));

  // nested AND/OR/NOT tree (DATA-12).
  const tree = await post(f, { read: "Trade", select: ["id"], filterTree: { or: [
    { and: [{ field: "market", op: "eq", value: "a" }, { field: "volume", op: "gte", value: 30 }] },
    { and: [{ field: "market", op: "eq", value: "b" }, { not: { field: "volume", op: "gte", value: 8 } }] },
  ] }, sort: [{ field: "id" }], limit: 4 });
  assert.deepEqual(ids(tree), column("SELECT string_agg(id::text, ',' ORDER BY id) FROM ${S}.trade WHERE (market='a' AND volume>=30) OR (market='b' AND NOT volume>=8)"));
});

test("24 concurrent public upserts on one key leave one row, count every success once and never leak to another principal", { timeout: 300_000 }, async () => {
  const definition = `resource Member { fields { id: Id } rows read when id = actor }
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
  const f = await start({ definition, actors: { alice: 1, bob: 2 }, seed: "INSERT INTO ${S}.member(id) VALUES (1),(2);" });
  const call = (n, token = "alice", owner = "1") => f.post("/apply", { key: `up-${token}-${n}-0001`, request: { upsert: "Counter", values: { owner, code: "sku", hits: 0 } } }, { token });
  const results = [];
  for (let round = 0; round < 3; round++) results.push(...(await Promise.all(Array.from({ length: 8 }, (_, i) => call(round * 8 + i)))));
  const succeeded = results.filter((r) => r.body.ok).length;
  const unexpected = results.filter((r) => !r.body.ok && r.body.code !== "WIRE.CONFLICT").map((r) => r.body.code);
  assert.deepEqual(unexpected, [], "the only allowed failure is the retryable WIRE.CONFLICT");
  assert.ok(succeeded >= 1, "at least one upsert succeeds");
  assert.equal(f.sql("SELECT count(*) FROM ${S}.counter WHERE owner_id=1 AND code='sku'"), "1");
  assert.equal(f.sql("SELECT hits FROM ${S}.counter WHERE owner_id=1 AND code='sku'"), String(succeeded - 1), "the first success creates, every later success bumps once");
  const foreign = await call(99, "bob", "1");
  assert.equal(foreign.body.ok, false, "another principal cannot upsert into alice's row");
  assert.equal(f.sql("SELECT hits FROM ${S}.counter WHERE owner_id=1 AND code='sku'"), String(succeeded - 1));
});
