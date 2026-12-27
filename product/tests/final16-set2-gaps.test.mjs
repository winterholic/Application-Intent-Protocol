// FINAL-16 세트 2 후속 결함(트랙 M)의 회귀. 공식 CLI(`aip service serve`)로 띄운 실제 서비스(PostgreSQL 17)에 HTTP로 묻는다.
// 근거 문서: plan-docs/final-1.0/evidence/FINAL-16-set2-gap-fixes.md. 환경: AIP_BIN, AIP_TEST_DATABASE_URL(`product/test-support/postgres-guard.mjs`).
import assert from "node:assert/strict";
import { after, test } from "node:test";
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
