// FINAL-16 세트 2 후속 결함(트랙 M)의 회귀. 공식 CLI(`aip service serve`)로 띄운 실제 서비스(PostgreSQL 17)에 HTTP로 묻는다.
// 근거 문서: plan-docs/final-1.0/evidence/FINAL-16-set2-gap-fixes.md. 환경: AIP_BIN, AIP_TEST_DATABASE_URL(`product/test-support/postgres-guard.mjs`).
import assert from "node:assert/strict";
import { after, test } from "node:test";
import { copyFileSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { cleanupTemp, startFixture } from "../test-support/service-fixture.mjs";

after(() => cleanupTemp());

/** 서버 stderr의 요청 로그(JSON 한 줄)에서 requestId로 줄을 찾는다. 로그는 비동기 채널이라 잠시 기다린다. */
async function logLine(fixture, requestId) {
  for (let attempt = 0; attempt < 50; attempt++) {
    for (const line of fixture.stderr.split("\n")) {
      if (!line.startsWith("{")) continue;
      try {
        const entry = JSON.parse(line);
        if (entry.event === "request" && entry.requestId === requestId) return entry;
      } catch { /* 다른 로그 줄 */ }
    }
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  assert.fail(`no request log line for ${requestId}:\n${fixture.stderr}`);
}

const VALUE_DEFINITION = `
resource Member { fields { id: Id } rows read when true }
actor Member
resource Sample {
  fields { id: Id; owner: Member; qty: Int(1..100); label: Text(1..10); at: Time? }
  rows read when owner = actor
  expose read { select id, qty, label; sort id; budget { rows 20; depth 1; deadline 1s; cost 100 } }
  expose create { allow owner = actor; fields owner, qty, label, at }
  extension write make {
    input { qty: Int; label: Text }
    output { id: Text(0..40) }
    access create.Sample
    effect db
    deadline 3s
    implementation "samples.make"
  }
}`;
const VALUE_WORKER = `
export async function make(input, ctx) {
  const id = await ctx.data.create("Sample", { owner: ctx.actor.id, qty: input.qty, label: input.label });
  return { id: String(id) };
}`;

test("item 6: a refused value names its field, on the public create path and on an extension's ctx.data.create", { timeout: 180_000 }, async () => {
  const f = await startFixture({
    definition: VALUE_DEFINITION,
    actors: { user: 1 },
    seed: "INSERT INTO ${S}.member(id) VALUES (1)",
    extensions: { "samples.mjs": VALUE_WORKER },
    config: { developer_diagnostics: true },
  });
  try {
    let n = 0;
    const create = async (values) => (await f.post("/apply", { key: `v-${++n}`, request: { atomic: [{ create: "Sample", values: { owner: "1", ...values } }] } })).body;

    const tooBig = await create({ qty: 987654, label: "ok" });
    assert.equal(tooBig.code, "WIRE.BAD_VALUE", JSON.stringify(tooBig));
    assert.match(tooBig.msg, /`qty`/u, tooBig.msg);
    assert.match(tooBig.msg, /1\.\.100/u, "the declared range is part of the message");
    assert.ok(!tooBig.msg.includes("987654"), "the caller's value is never echoed");

    const tooLong = await create({ qty: 5, label: "x".repeat(11) });
    assert.equal(tooLong.code, "WIRE.BAD_VALUE");
    assert.match(tooLong.msg, /`label`/u, tooLong.msg);
    assert.match(tooLong.msg, /길이 1\.\.10/u, tooLong.msg);

    const wrongType = await create({ qty: "many", label: "ok" });
    assert.equal(wrongType.code, "WIRE.BAD_VALUE");
    assert.match(wrongType.msg, /`qty`/u, wrongType.msg);

    const badTime = await create({ qty: 5, label: "ok", at: "yesterday" });
    assert.equal(badTime.code, "WIRE.BAD_VALUE");
    assert.match(badTime.msg, /`at`/u, badTime.msg);

    assert.equal((await create({ qty: 5, label: "ok" })).ok, true, "a valid value is unchanged");

    // 같은 거절이 확장의 ctx.data.create에서는 개발 모드 detail과 로그 cause로 나온다.
    const viaExtension = (await f.post("/apply", { key: "v-ext", request: { extension: "Sample.make", input: { qty: 987654, label: "ok" } } })).body;
    assert.equal(viaExtension.code, "WIRE.EXTENSION_ERROR", JSON.stringify(viaExtension));
    assert.equal(viaExtension.cause, "ctx.create.bad_value");
    assert.match(viaExtension.detail, /`qty`/u, viaExtension.detail);
    const logged = await logLine(f, viaExtension.requestId);
    assert.equal(logged.cause, "ctx.create.bad_value");
  } finally {
    await f.stop();
  }
});

const AUTH_DEFINITION = `
resource Member { fields { id: Id } rows read when true }
actor Member
resource Note {
  fields { id: Id; owner: Member }
  rows read when owner = actor
  expose read { select id; sort id; budget { rows 20; depth 1; deadline 1s; cost 100 } }
}`;

// 인증 실패는 호출자에게 구분하지 않는다(위조자에게 어느 검사에서 막혔는지 알려 주지 않기 위해서). 원인은 서버 로그에 항상, 응답에는 개발 모드에서만 남는다.
const AUTH_CASES = [
  // [이름, 토큰을 만드는 함수, 응답 code, 로그 cause]
  ["a token whose subject is not bound to a principal", (f) => f.tokens.stranger, "WIRE.UNAUTHENTICATED", "auth.principal_unbound"],
  ["a token signed by another key", (f, forgeKey) => f.forge({ sub: "user" }, { key: forgeKey }), "WIRE.UNAUTHENTICATED", "auth.bad_signature"],
  ["a token from another issuer", (f) => f.forge({ sub: "user", iss: "https://evil.example" }), "WIRE.UNAUTHENTICATED", "auth.issuer_mismatch"],
  ["a token for another audience", (f) => f.forge({ sub: "user", aud: "another-api" }), "WIRE.UNAUTHENTICATED", "auth.audience_mismatch"],
  ["an expired token", (f) => f.forge({ sub: "user", iat: 1000, nbf: 1000, exp: 1900 }), "WIRE.TOKEN_EXPIRED", "auth.expired"],
  ["a token naming a kid the JWKS does not have", (f) => f.forge({ sub: "user" }, { header: { kid: "no-such-key" } }), "WIRE.UNAUTHENTICATED", "auth.unknown_kid"],
  ["a token with another algorithm header", (f) => f.forge({ sub: "user" }, { header: { alg: "HS256" } }), "WIRE.UNAUTHENTICATED", "auth.algorithm"],
  ["a token that is not a JWT", () => "not.a.jwt", "WIRE.UNAUTHENTICATED", "auth.malformed"],
  ["a token whose lifetime exceeds the profile", (f) => f.forge({ sub: "user", exp: Math.floor(Date.now() / 1000) + 3600 }), "WIRE.UNAUTHENTICATED", "auth.claims_invalid"],
];

for (const developer of [false, true]) {
  test(`items 1 and 5: refused tokens look the same to the caller and name their cause in the log (developer_diagnostics=${developer})`, { timeout: 180_000 }, async () => {
    const { generateKeyPairSync } = await import("node:crypto");
    const otherKey = generateKeyPairSync("rsa", { modulusLength: 2048 }).privateKey;
    const f = await startFixture({
      definition: AUTH_DEFINITION,
      actors: { user: 1 },
      unboundSubjects: ["stranger"],
      seed: "INSERT INTO ${S}.member(id) VALUES (1)",
      config: developer ? { developer_diagnostics: true } : {},
    });
    try {
      // 바인딩된 사용자는 /capabilities와 /read를 쓴다.
      const ok = await f.post("/capabilities", {}, { token: "user", contract: null });
      assert.equal(ok.body.ok, true, JSON.stringify(ok.body));
      // 토큰 없는 /capabilities는 별개의 거부다(검증된 세션이 필요함).
      const anonymous = await f.post("/capabilities", {}, { token: "", contract: null });
      assert.equal(anonymous.body.code, "WIRE.UNAUTHENTICATED");
      assert.match(anonymous.body.msg, /검증된 세션/u);

      const bodies = [];
      for (const [name, make, code, cause] of AUTH_CASES) {
        for (const path of ["/capabilities", "/read"]) {
          const body = path === "/read" ? { query: { read: "Note", select: ["id"] } } : {};
          const reply = await f.post(path, body, { token: make(f, otherKey), contract: path === "/read" ? f.fingerprint : null });
          assert.equal(reply.body.code, code, `${name} on ${path}: ${JSON.stringify(reply.body)}`);
          const logged = await logLine(f, reply.body.requestId);
          assert.equal(logged.cause, cause, `${name} on ${path}: the log line names the cause`);
          assert.equal(logged.code, code);
          assert.ok(!JSON.stringify(logged).includes("evil.example"), "the log never carries a token value");
          if (developer && code === "WIRE.UNAUTHENTICATED") {
            assert.equal(reply.body.cause, cause, `${name}: development mode puts the cause in the response`);
            assert.equal(typeof reply.body.detail, "string");
            assert.ok(!reply.body.detail.includes("evil.example"), "the detail is static text, not a token value");
          } else {
            assert.equal(reply.body.cause, undefined, `${name}: a production response has no cause`);
            assert.equal(reply.body.detail, undefined);
          }
          bodies.push([code, reply.body.msg]);
        }
      }
      // 운영 응답은 원인과 무관하게 같은 code와 msg다.
      const refused = bodies.filter(([code]) => code === "WIRE.UNAUTHENTICATED");
      assert.equal(new Set(refused.map(([, msg]) => msg)).size, 1, "every refused token gets the same message");
    } finally {
      await f.stop();
    }
  });
}

// 항목 2: window의 참조 partition. `refIds`로 원시 id를 이미 공개한 참조만 묶음 키가 된다.
const WINDOW_DEFINITION = (refIds) => `
resource Member { fields { id: Id } rows read when true }
actor Member
resource Project {
  fields { id: Id; owner: Member; name: Text(1..20) }
  rows read when owner = actor
  expose read { select id, name; sort id; budget { rows 20; depth 1; deadline 1s; cost 100 } }
}
resource Sample {
  fields { id: Id; owner: Member; project: Project; qty: Int(0..1000) }
  rows read when owner = actor
  expose read {
    select id, project, qty
    ${refIds ? "refIds project" : ""}
    sort id
    window seq = rowNumber partition project order qty
    window running = sum qty partition project order qty rows unbounded preceding
    budget { rows 20; depth 1; deadline 1s; cost 1000; windowRows 100 }
  }
}`;

test("item 2: a window partitions by a reference only when refIds already publishes its raw id", { timeout: 180_000 }, async () => {
  // refIds 없이 partition에 참조를 쓰면 정의 검사가 이유와 고치는 법을 말한다(원시 id를 가린 참조는 묶음으로 숨은 대상이 드러난다).
  const refused = await startFixture({ definition: WINDOW_DEFINITION(false), serve: false, allowCheckFailure: true });
  try {
    assert.equal(refused.checked, false);
    const report = JSON.parse(refused.check.stdout || refused.check.stderr);
    const message = report.diagnostics.find((d) => d.code === "DEF.UNSUPPORTED")?.message ?? "";
    assert.match(message, /refIds/u, message);
  } finally {
    await refused.stop();
  }

  const f = await startFixture({
    definition: WINDOW_DEFINITION(true),
    actors: { user: 1 },
    seed: "INSERT INTO ${S}.member(id) VALUES (1),(2); INSERT INTO ${S}.project(id, owner_id, name) VALUES (1,1,'a'),(2,1,'b'),(3,2,'hidden'); " +
      "INSERT INTO ${S}.sample(id, owner_id, project_id, qty) VALUES (1,1,1,10),(2,1,1,20),(3,1,2,5),(4,2,3,7)",
  });
  try {
    const read = async (query) => (await f.post("/read", { query })).body;
    const all = await read({ read: "Sample", window: ["seq", "running"], select: ["id", "project"] });
    assert.equal(all.ok, true, JSON.stringify(all));
    // 순번은 프로젝트마다 1부터, 다른 사용자의 행(4번)은 순번에도 합계에도 영향이 없다.
    assert.deepEqual(all.rows.map((r) => [r.id, r.project, r.seq, r.running]), [["1", "1", 1, "10"], ["2", "1", 2, "30"], ["3", "2", 1, "5"]]);
    const one = await read({ read: "Sample", window: ["seq"], select: ["id"], partition: { project: "1" } });
    assert.deepEqual(one.rows, [{ id: "1", seq: 1 }, { id: "2", seq: 2 }]);
    const bad = await read({ read: "Sample", window: ["seq"], partition: { project: "x1" } });
    assert.equal(bad.code, "WIRE.BAD_VALUE");
    assert.match(bad.msg, /`project`/u, bad.msg);
    // 생성 binding의 partition 타입은 Id다. 값을 줄 수 없는 키는 타입이 없다.
    const { readFileSync } = await import("node:fs");
    const { join } = await import("node:path");
    const ts = readFileSync(join(f.dir, "binding.ts"), "utf8");
    assert.match(ts, /partition: \{\s*project: Id<"Project">;/u, "the TypeScript contract types the reference partition as an id");
  } finally {
    await f.stop();
  }
});

// 항목 4: access guard가 막은 집계는 오류가 아니라 null(행별), 단독 집계는 WIRE.ACCESS_DENIED다. 의도된 동작이며 문서에 적었다.
const GUARD_DEFINITION = `
resource Member { fields { id: Id; suspended: Bool } rows read when true }
actor Member
access workingOnly(a: Member) = not a.suspended
resource Project {
  fields { id: Id; owner: Member }
  rows read when owner = actor
  expose read { select id, total; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
  aggregate total: Int { source Sample; sourceAccess workingOnly(actor); groupKey project; callerFilter none; rowOutput none; release count public }
}
resource Sample {
  fields { id: Id; project: Project; owner: Member; volume: Int(0..1000) }
  rows read when owner = actor
  aggregate totalVolume: Int { source Sample; sourceAccess workingOnly(actor); where volume >= 0; callerFilter none; rowOutput none; release sum(volume) }
  expose aggregate totalVolume
  expose read { select id; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}`;

test("item 4: a blocked access guard answers null per row and ACCESS_DENIED for a standalone aggregate", { timeout: 180_000 }, async () => {
  const f = await startFixture({
    definition: GUARD_DEFINITION,
    actors: { bob: 2 },
    seed: "INSERT INTO ${S}.member(id, suspended) VALUES (1,false),(2,true); INSERT INTO ${S}.project(id, owner_id) VALUES (1,2); " +
      "INSERT INTO ${S}.sample(id, project_id, owner_id, volume) VALUES (1,1,2,30)",
  });
  try {
    const perRow = (await f.post("/read", { query: { read: "Project", select: ["id", "total"] } }, { token: "bob" })).body;
    assert.deepEqual(perRow.rows, [{ id: "1", total: null }], JSON.stringify(perRow));
    const standalone = (await f.post("/read", { query: { aggregate: "Sample.totalVolume" } }, { token: "bob" })).body;
    assert.equal(standalone.code, "WIRE.ACCESS_DENIED");
    assert.match(standalone.msg, /집계 접근 권한 없음/u);
    // guard가 열리면 같은 요청이 값을 준다. null은 0이 아니라 "알려 주지 않음"이다.
    f.sql("UPDATE ${S}.member SET suspended = false WHERE id = 2");
    const open = (await f.post("/read", { query: { read: "Project", select: ["id", "total"] } }, { token: "bob" })).body;
    assert.deepEqual(open.rows, [{ id: "1", total: 1 }], JSON.stringify(open));
    const value = (await f.post("/read", { query: { aggregate: "Sample.totalVolume" } }, { token: "bob" })).body;
    assert.equal(value.ok, true, JSON.stringify(value));
  } finally {
    await f.stop();
  }
});

// 항목 7: 문서가 말한 읽기 한도와 cursor 모양이 실제와 같다.
test("item 7: limit above budget rows is ROWS_EXCEEDED and after needs every sort field plus id", { timeout: 180_000 }, async () => {
  const f = await startFixture({
    definition: `
resource Member { fields { id: Id } rows read when true }
actor Member
resource Item {
  fields { id: Id; owner: Member; rank: Int(0..1000) }
  rows read when owner = actor
  expose read { select id, rank; sort id, rank; budget { rows 3; depth 1; deadline 1s; cost 100; cursor } }
}`,
    actors: { user: 1 },
    seed: "INSERT INTO ${S}.member(id) VALUES (1); INSERT INTO ${S}.item(id, owner_id, rank) VALUES (1,1,10),(2,1,20),(3,1,30),(4,1,40),(5,1,50)",
  });
  try {
    const read = async (query) => (await f.post("/read", { query: { read: "Item", select: ["id", "rank"], ...query } })).body;
    const tooMany = await read({ limit: 4 });
    assert.equal(tooMany.code, "WIRE.ROWS_EXCEEDED");
    assert.match(tooMany.msg, /limit 4 > budget rows 3/u, tooMany.msg);
    assert.equal((await read({})).rows.length, 3, "no limit means budget rows");
    const sort = [{ field: "rank", dir: "asc" }];
    const next = await read({ sort, after: { rank: 30, id: "3" } });
    assert.deepEqual(next.rows.map((r) => r.id), ["4", "5"], JSON.stringify(next));
    assert.equal((await read({ sort, after: { id: "3" } })).code, "WIRE.BAD_CURSOR");
    assert.equal((await read({ after: { rank: 30, id: "3" } })).code, "WIRE.BAD_CURSOR");
    const plain = await read({ after: { id: "3" } });
    assert.deepEqual(plain.rows.map((r) => r.id), ["4", "5"], JSON.stringify(plain));
  } finally {
    await f.stop();
  }
});

// 항목 7: GETTING-STARTED의 "시험에서 사용자마다 토큰 만들기" 예제를 문서에서 그대로 꺼내 실행하고, 그 토큰이 실제 서비스에서 사용자별로 통하는지 본다.
test("item 7: the documented per-user token snippet mints tokens a real service accepts", { timeout: 180_000 }, async () => {
  const guide = readFileSync(join(dirname(fileURLToPath(import.meta.url)), "../GETTING-STARTED.md"), "utf8");
  const block = guide.match(/```js\n(\/\/ make-test-tokens\.mjs\n[\s\S]*?)```/u)?.[1];
  assert.ok(block, "GETTING-STARTED.md carries the make-test-tokens.mjs example");
  const work = mkdtempSync(join(tmpdir(), "aip-doc-tokens-"));
  const program = `${block.replace("https://issuer.example.com", "https://issuer.example")}\nconsole.log(JSON.stringify({ alice: tokenFor("alice"), bob: tokenFor("bob"), expired: tokenFor("alice", -1) }));\n`;
  writeFileSync(join(work, "make-test-tokens.mjs"), program);
  const ran = spawnSync(process.execPath, ["make-test-tokens.mjs"], { cwd: work, encoding: "utf8" });
  assert.equal(ran.status, 0, ran.stderr);
  const tokens = JSON.parse(ran.stdout);
  const f = await startFixture({
    definition: VALUE_DEFINITION,
    actors: { alice: 1, bob: 2 },
    // 문서 예제가 쓴 JWKS로 서비스의 JWKS를 바꿔 끼운다(서버는 시작할 때 읽는다).
    beforeServe: ({ dir }) => copyFileSync(join(work, "jwks.json"), join(dir, "jwks.json")),
    seed: "INSERT INTO ${S}.member(id) VALUES (1),(2); INSERT INTO ${S}.sample(id, owner_id, qty, label) VALUES (1,1,5,'a'),(2,2,6,'b'),(3,2,7,'c')",
  });
  try {
    const rows = async (token) => (await f.post("/read", { query: { read: "Sample", select: ["id"] } }, { token })).body;
    assert.deepEqual((await rows(tokens.alice)).rows, [{ id: "1" }]);
    assert.deepEqual((await rows(tokens.bob)).rows, [{ id: "2" }, { id: "3" }]);
    assert.equal((await rows(tokens.expired)).code, "WIRE.TOKEN_EXPIRED");
  } finally {
    await f.stop();
  }
});
