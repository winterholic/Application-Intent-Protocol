import { test } from "node:test";
import assert from "node:assert/strict";
import { connectTyped, connectTypedExtensions } from "../../sdk/transport/typed.ts";
import { validScalar, validResultId } from "../../sdk/transport/transport.ts";

const fingerprint = "a".repeat(64);
const binding = {
  fingerprint,
  readDescriptors: {
    Person: {
      root: true,
      maxRows: 10,
      fields: {
        email: { type: "Email" },
        date: { type: "Date" },
        time: { type: "Time" },
      },
      traverse: {},
    },
  },
} as any;

function clientFor(row: unknown) {
  return connectTyped("https://api.example.test", null, binding, async (input) => {
    const url = String(input);
    const body = url.endsWith("/session")
      ? { ok: true, principal: { actorId: null }, remainingMs: null }
      : { ok: true, contractFingerprint: fingerprint, deps: [], rows: [row], maxAgeMs: 0 };
    return new Response(JSON.stringify(body), { status: 200, headers: { "content-type": "application/json" } });
  });
}

const decimalBinding = {
  fingerprint,
  readDescriptors: {
    Invoice: {
      root: true,
      maxRows: 10,
      fields: { amount: { type: "Decimal<5,2>" } },
      traverse: {},
    },
  },
} as any;

function decimalClientFor(amount: unknown) {
  return connectTyped("https://api.example.test", null, decimalBinding, async (input) => {
    const url = String(input);
    const body = url.endsWith("/session")
      ? { ok: true, principal: { actorId: null }, remainingMs: null }
      : { ok: true, contractFingerprint: fingerprint, deps: [], rows: [{ amount }], maxAgeMs: 0 };
    return new Response(JSON.stringify(body), { status: 200, headers: { "content-type": "application/json" } });
  });
}

test("typed read accepts canonical Email and Date scalar output", async () => {
  const client = clientFor({ email: "person@example.test", date: "2024-02-29" });
  const result = await client.read({ read: "Person", select: ["email", "date"] } as any);
  assert.deepEqual(result.rows, [{ email: "person@example.test", date: "2024-02-29" }]);
});

test("typed read rejects invalid Email and Date scalar output", async () => {
  for (const row of [
    { email: "not-an-email", date: "2024-02-29" },
    { email: "person@sub@@example.test", date: "2024-02-29" },
    { email: "person@example.test ", date: "2024-02-29" },
    { email: "person\u0085@example.test", date: "2024-02-29" },
    { email: "person@example.test", date: "0000-01-01" },
    { email: "person@example.test", date: "2026-02-29" },
    { email: "person@example.test", date: "2026-2-1" },
    { email: "person@example.test", date: "2024-02-29\n" },
    { email: "person@example.test", date: "2024-02-29\r\n" },
  ]) {
    const client = clientFor(row);
    await assert.rejects(client.read({ read: "Person", select: ["email", "date"] } as any), (error: any) => error.code === "CLIENT.PROTOCOL_ERROR", JSON.stringify(row));
  }
});

test("typed read rejects malformed Time scalar output", async () => {
  const client = clientFor({ time: "not-a-time" });
  await assert.rejects(
    client.read({ read: "Person", select: ["time"] } as any),
    (error: any) => error.code === "CLIENT.PROTOCOL_ERROR",
  );
});

test("typed read accepts exact decimal strings and rejects values outside Decimal(p,s)", async () => {
  const client = decimalClientFor("999.99");
  assert.deepEqual((await client.read({ read: "Invoice", select: ["amount"] } as any)).rows, [{ amount: "999.99" }]);

  for (const invalid of ["1000.00", "1.001", "NaN", "Infinity", "1e3", "+1", "01.00", "1.", ".5", "12.30\n", "12.30\r\n", 12.5]) {
    const client = decimalClientFor(invalid);
    await assert.rejects(client.read({ read: "Invoice", select: ["amount"] } as any), (error: any) => error.code === "CLIENT.PROTOCOL_ERROR");
  }
});

test("typed extension output uses the same exact Decimal(p,s) decoder as read rows", async () => {
  const extensions = {
    "Billing.quote": {
      input: {},
      output: { amount: { type: "Decimal<5,2>", nullable: false } },
    },
  };
  const clientForAmount = (amount: unknown) => connectTypedExtensions("https://api.example.test", null, {
    fingerprint,
    idWire: "safe-number-v13",
    readDescriptors: binding.readDescriptors,
    extensions,
  } as any, async (input) => {
    const url = String(input);
    const body = url.endsWith("/session")
      ? { ok: true, principal: { actorId: null }, remainingMs: null }
      : { ok: true, contractFingerprint: fingerprint, output: { amount } };
    return new Response(JSON.stringify(body), { status: 200, headers: { "content-type": "application/json" } });
  });

  assert.deepEqual(await (clientForAmount("12.30") as any).extension("Billing.quote", {}), { amount: "12.30" });
  await assert.rejects((clientForAmount("1.234") as any).extension("Billing.quote", {}), (error: any) => error.code === "CLIENT.PROTOCOL_ERROR");
});

test("typed reads accept PostgreSQL UTC normalization across the RFC3339 year boundaries", async () => {
  for (const time of ["10000-01-01T13:59:59+00:00", "0001-12-31T10:00:00+00:00 BC"]) {
    assert.deepEqual((await clientFor({ time }).read({ read: "Person", select: ["time"] } as any)).rows, [{ time }]);
  }
  for (const time of ["0000-12-31T10:00:00+00:00", "10000-02-30T00:00:00+00:00", "10000-01-01T00:00:00+00:00 BC", "0001-12-31T25:00:00+00:00 BC", "0001-12-31T10:00:00+01:00 BC"]) {
    await assert.rejects(clientFor({ time }).read({ read: "Person", select: ["time"] } as any), { code: "CLIENT.PROTOCOL_ERROR" });
  }
});

test("typed extension validates list, nested record, and numeric output together", async () => {
  const output = {
    exact: { type: "Int64" },
    approx: { type: "Float", nullable: true },
    items: { type: "List<Int,2>" },
    detail: { type: "Record", fields: {
      name: { type: "Text", nullable: true },
      note: { type: "Text", optional: true },
      labels: { type: "List<Text,2>" },
    } },
  };
  const good = { exact: "9223372036854775807", approx: null, items: [-9007199254740991, 9007199254740991],
    detail: { name: null, labels: ["가".repeat(1365) + "a", "😀"] } };
  for (const idWire of ["legacy", "safe-number-v13", "decimal-string-v13"]) {
    const client = (value: unknown) => connectTypedExtensions("https://api.example.test", null, {
      fingerprint, idWire, readDescriptors: binding.readDescriptors,
      extensions: { "Data.inspect": { input: {}, output } },
    } as any, async (input) => {
      const body = String(input).endsWith("/session")
        ? { ok: true, principal: { actorId: null }, remainingMs: null }
        : { ok: true, contractFingerprint: fingerprint, output: value };
      return new Response(JSON.stringify(body), { status: 200, headers: { "content-type": "application/json" } });
    });
    assert.deepEqual(await (client(good) as any).extension("Data.inspect", {}), good);
    for (const value of [
      { ...good, exact: "9223372036854775808" },
      { ...good, exact: 1 },
      { ...good, approx: "Infinity" },
      { ...good, items: [9007199254740992] },
      { ...good, items: [null] },
      { ...good, items: [1, 2, 3] },
      { ...good, detail: { labels: [] } },
      { ...good, detail: { ...good.detail, note: null } },
      { ...good, detail: { ...good.detail, extra: true } },
      { ...good, detail: { name: null, labels: ["가".repeat(1366)] } },
      { ...good, detail: { name: null, labels: ["\u0000"] } },
      { ...good, detail: { name: null, labels: ["\uD800"] } },
    ]) {
      await assert.rejects((client(value) as any).extension("Data.inspect", {}), { code: "CLIENT.PROTOCOL_ERROR" });
    }
  }
});


test("nullable and omitted record values cannot bypass bounded descriptor validation", async () => {
  const leaf = { type: "Text", optional: true };
  const valid = { type: "Record", nullable: true, fields: { note: leaf } };
  const invalid = [
    { ...valid, fields: { note: { type: "List<Text,9>", optional: true } } },
    { ...valid, fields: { note: { type: "Float", optional: true } } },
    { ...valid, fields: { "note\n": leaf } },
    { ...valid, fields: { note: { type: "Record", optional: true, fields: { deeper: { type: "Record", optional: true, fields: { leaf } } } } } },
    { ...valid, fields: Object.fromEntries(Array.from({length: 9}, (_, i) => [`k${i}`, leaf])) },
  ];
  for (const idWire of ["legacy", "safe-number-v13", "decimal-string-v13"]) {
    for (const value of [null, {}]) {
      const client = (descriptor: unknown) => connectTypedExtensions("https://api.example.test", null, {
        fingerprint, idWire, readDescriptors: binding.readDescriptors,
        extensions: { "Data.inspect": { input: {}, output: { data: descriptor } } },
      } as any, async (input) => new Response(JSON.stringify(String(input).endsWith("/session")
        ? { ok: true, principal: { actorId: null }, remainingMs: null }
        : { ok: true, contractFingerprint: fingerprint, output: { data: value } })));
      assert.deepEqual(await (client(valid) as any).extension("Data.inspect", {}), { data: value });
      for (const descriptor of invalid) {
        await assert.rejects((client(descriptor) as any).extension("Data.inspect", {}), { code: "CLIENT.PROTOCOL_ERROR" });
      }
    }
  }
});

test("shared scalar decoder rejects isolated surrogates in strings and JSON keys/values", async () => {
  for (const [type, valid, invalid] of [
    ["Text", "가😀", "\uD800"],
    ["Url", "https://example.test/😀", "https://example.test/\uDFFF"],
    ["Email", "😀@example.test", "\uD800@example.test"],
    ["Json", { "😀": ["가", null] }, { "\uD800": "x" }],
    ["Json", ["😀"], { nested: ["\uDFFF"] }],
    ["List<Text,2>", ["😀"], ["\uD800"]],
  ] as const) {
    const fields = { value: { type, nullable: false } };
    assert.equal(validScalar(valid, fields.value, "safe-number-v13"), true, type);
    assert.equal(validScalar(invalid, fields.value, "safe-number-v13"), false, type);
    let sent = 0;
    const client = connectTypedExtensions("https://api.example.test", null, {
      fingerprint, idWire: "safe-number-v13", readDescriptors: {},
      extensions: { "Data.inspect": { input: fields, output: fields } },
    } as any, async (input) => {
      if (String(input).endsWith("/session")) return new Response(JSON.stringify({ ok: true, principal: { actorId: null }, remainingMs: null }));
      sent++;
      return new Response(JSON.stringify({ ok: true, contractFingerprint: fingerprint, output: { value: invalid } }));
    });
    await assert.rejects((client as any).extension("Data.inspect", { value: invalid }), { code: "WIRE.BAD_VALUE" });
    assert.equal(sent, 0);
    await assert.rejects((client as any).extension("Data.inspect", { value: valid }), { code: "CLIENT.PROTOCOL_ERROR" });
    assert.equal(sent, 1);
  }
});

test("Json cannot silently serialize sparse or decorated arrays as different values", () => {
  const descriptor = { type: "Json", nullable: false };
  const disguised = Object.assign(Array(1), { extra: 1 });
  const cycle: unknown[] = [];
  cycle.push(cycle);
  const shared = { x: "😀" };
  for (const value of [disguised, Array(1), Object.assign([1], { extra: 2 }), cycle]) {
    assert.equal(validScalar(value, descriptor, "safe-number-v13"), false);
  }
  assert.equal(validScalar([shared, shared], descriptor, "safe-number-v13"), true);
  assert.equal(validScalar([null, 1], descriptor, "safe-number-v13"), true);
});

test("identity scalar and result decoders reject trailing line endings", () => {
  const uuid = "01234567-89ab-cdef-0123-456789abcdef";
  for (const suffix of ["\n", "\r", "\r\n"]) {
    assert.equal(validResultId(uuid + suffix, "legacy", "uuid"), false);
    assert.equal(validResultId("42" + suffix, "decimal-string-v13"), false);
    assert.equal(validScalar(uuid + suffix, { type: "Uuid" }, "legacy"), false);
    assert.equal(validScalar("42" + suffix, { type: "Id" }, "legacy"), false);
  }
  assert.equal(validResultId(uuid, "legacy", "uuid"), true);
  assert.equal(validResultId("9223372036854775807", "decimal-string-v13"), true);
  assert.equal(validResultId("9223372036854775808", "decimal-string-v13"), false);
});
