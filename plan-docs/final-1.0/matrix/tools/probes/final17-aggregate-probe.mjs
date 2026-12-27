// FINAL-17 탐침: 제품 경로(aip 바이너리 + PostgreSQL + HTTP)에서 실제로 읽어 본다. 실행: AIP_BIN=<aip 바이너리> AIP_TEST_DATABASE_URL=<시험 DB> node <이 파일>
import { startFixture, cleanupTemp } from "../../../../../product/test-support/service-fixture.mjs";
const PRE = `resource Member { fields { id: Id } rows read when id = actor }\nactor Member\naccess everyone(a: Member) = true\n`;
const def = PRE + `resource G { fields { id: Id; owner: Member } rows read when true
  aggregate mean: Decimal(10,2)? { source V; sourceAccess everyone(actor); groupKey g; callerFilter none; rowOutput none; release avg(amt) }
  aggregate uniq: Int { source V; sourceAccess everyone(actor); groupKey g; callerFilter none; rowOutput none; release countDistinct(n) }
  aggregate rev: Decimal(14,4) { source V; sourceAccess everyone(actor); groupKey g; callerFilter none; rowOutput none; release sumProduct(amt, qty) }
  expose read { select id, mean, uniq, rev; sort id; budget { rows 5; depth 1; deadline 1s; cost 100 } } }
resource V { fields { id: Id; g: G; amt: Decimal(10,2); qty: Decimal(4,2); n: Int(0..100) } rows read when true }`;
const seed = "INSERT INTO ${S}.member(id) VALUES (1); INSERT INTO ${S}.g(id,owner_id) VALUES (1,1),(2,1); INSERT INTO ${S}.v(id,g_id,amt,qty,n) VALUES (1,1,'1.10','2.00',5),(2,1,'2.25','1.50',5),(3,1,'3.00','1.00',7);";
const f = await startFixture({ definition: def, seed, python: false });
try {
  const r = await f.post("/read", { query: { read: "G", select: ["id", "mean", "uniq", "rev"] } }, { token: "user" });
  console.log(JSON.stringify(r.body));
  const oracle = f.sql("SELECT avg(amt)::numeric(10,2), count(distinct n), sum(amt*qty) FROM ${S}.v WHERE g_id=1");
  console.log("SQL oracle (g=1):", oracle);
} finally { await f.stop(); cleanupTemp(); }
