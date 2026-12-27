// FINAL-17 탐침: 제품 경로(aip 바이너리 + PostgreSQL + HTTP)에서 실제로 읽어 본다. 실행: AIP_BIN=<aip 바이너리> AIP_TEST_DATABASE_URL=<시험 DB> node <이 파일>
import { startFixture, cleanupTemp } from "../../../../../product/test-support/service-fixture.mjs";
const PRE = `resource Member { fields { id: Id } rows read when id = actor }\nactor Member\n`;
const def = PRE + `resource Trade {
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
const f = await startFixture({ definition: def, seed, python: false });
const out = {};
try {
  const post = async (q) => (await f.post("/read", { query: q }, { token: "user" })).body;
  out.window = (await post({ read: "Trade", select: ["id", "market", "volume"], window: ["top", "run"] }));
  out.report = (await post({ read: "Trade", report: true, order: "sumDesc" }));
  // nullable cursor: 페이지 크기 2로 끝까지 걸어 한 번에 읽은 결과와 비교한다.
  const full = await post({ read: "Trade", select: ["id", "score"], sort: [{ field: "score" }, { field: "id" }], limit: 4 });
  out.fullFirstPage = full.rows?.map(r => r.id);
  const walked = []; let after;
  for (let i = 0; i < 10; i++) {
    const page = await post({ read: "Trade", select: ["id", "score"], sort: [{ field: "score" }, { field: "id" }], limit: 2, ...(after ? { after } : {}) });
    if (!page.ok) { out.walkError = page; break; }
    walked.push(...page.rows.map(r => r.id));
    if (page.rows.length < 2) break; const last = page.rows.at(-1); after = { score: last.score, id: last.id };
  }
  out.walked = walked;
  out.fullText = (await post({ read: "Trade", select: ["id"], filter: [{ field: "body", op: "fullText", value: "apple" }], sort: [{ field: "score" }, { field: "id" }], limit: 4 }));
  // DATA-12: AND/OR/NOT 중첩 조건 트리(market = a 이고 volume >= 30 이거나 market = b 이고 not volume >= 8)
  out.filterTree = await post({ read: "Trade", select: ["id"], filterTree: { or: [ { and: [ { field: "market", op: "eq", value: "a" }, { field: "volume", op: "gte", value: 30 } ] }, { and: [ { field: "market", op: "eq", value: "b" }, { not: { field: "volume", op: "gte", value: 8 } } ] } ] }, sort: [{ field: "id" }], limit: 4 });
  out.filterTreeOracle = f.sql("SELECT string_agg(id::text, ',' ORDER BY id) FROM ${S}.trade WHERE (market='a' AND volume>=30) OR (market='b' AND NOT volume>=8)");
  out.oracleOrder = f.sql("SELECT string_agg(id::text, ',' ORDER BY score NULLS LAST, id) FROM ${S}.trade");
} finally { await f.stop(); cleanupTemp(); }
for (const [k, v] of Object.entries(out)) console.log(k, JSON.stringify(v).slice(0, 420));
