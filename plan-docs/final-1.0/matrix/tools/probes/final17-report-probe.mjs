// FINAL-17 탐침: 제품 경로에서 다중 그룹 보고서(값 + 월 버킷), NULL 그룹, 정렬, 상한을 읽는다.
import { startFixture, cleanupTemp } from "../../../../../product/test-support/service-fixture.mjs";
const PRE = `resource Member { fields { id: Id } rows read when id = actor }\nactor Member\n`;
const def = PRE + `resource Sale {
  fields { id: Id; category: Text?; occurred: Time; calendar: Date?; amount: Decimal(8,2) }
  rows read when true
  expose read { select id, category, occurred, amount; sort id; report category.value, occurred.month; reportSum amount; budget { rows 10; depth 1; deadline 2s; cost 200 } }
}`;
const seed = "INSERT INTO ${S}.member(id) VALUES (1); INSERT INTO ${S}.sale(id,category,occurred,amount) VALUES (1,'a','2026-01-31T23:30:00Z',10),(2,'a','2026-02-01T00:30:00Z',5),(3,NULL,'2026-02-10T00:00:00Z',7),(4,'a','2026-02-20T00:00:00Z',1),(5,'b','2026-01-02T00:00:00Z',100);";
const f = await startFixture({ definition: def, seed, python: false });
try {
  const r = await f.post("/read", { query: { read: "Sale", report: true, order: "sumDesc", limit: 10 } }, { token: "user" });
  console.log("report", JSON.stringify(r.body.rows ?? r.body));
  console.log("oracle", f.sql("SELECT string_agg(concat_ws('|',c,m,n,s),' ; ' ORDER BY s DESC) FROM (SELECT coalesce(category,'~null') c, to_char(date_trunc('month',occurred AT TIME ZONE 'UTC'),'YYYY-MM') m, count(*) n, sum(amount) s FROM ${S}.sale GROUP BY 1,2) t"));
} finally { await f.stop(); cleanupTemp(); }
