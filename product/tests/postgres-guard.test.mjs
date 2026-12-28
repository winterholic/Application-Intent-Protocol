import assert from "node:assert/strict";
import {test} from "node:test";
import {validateTestDsn} from "../test-support/postgres-guard.mjs";

test("accepts explicit isolated URI and keyword DSNs", () => {
  assert.equal(validateTestDsn("postgresql://runner@127.0.0.1:55432/aip_test_run").port, 55432);
  assert.equal(validateTestDsn("host='127.0.0.1' port=55432 dbname=aip_test_run user=runner").dbname, "aip_test_run");
});

test("rejects missing fields, shared endpoints and libpq service fallback", () => {
  for (const dsn of [
    "host=localhost dbname=postgres",
    "host=127.0.0.1 port=5432 dbname=aip_test_run user=runner",
    "host=127.0.0.1 port=55432 dbname=postgres user=runner",
    "postgresql://runner@localhost/aip_test_run",
    "host=127.0.0.1 port=55432 dbname=aip_test_run service=test",
  ]) assert.throws(() => validateTestDsn(dsn));
});

test("rejects non-fixture connection inputs: hostaddr, partial DSN, service fallback", () => {
  for (const dsn of [
    "host=db.example hostaddr=127.0.0.1 port=5432 dbname=postgres user=synthetic",
    "host=db.example hostaddr=127.0.0.1 port=55432 dbname=aip_test_run user=synthetic",
    "postgresql://synthetic@db.example:55432/aip_test_run?hostaddr=127.0.0.1",
    "host=127.0.0.1",
    "service=synthetic_fixture",
    "host=127.0.0.1 port=55432 dbname=aip_test_run user=runner service=synthetic_fixture",
    "postgresql://runner@127.0.0.1:55432/aip_test_run?service=synthetic_fixture",
  ]) assert.throws(() => validateTestDsn(dsn));
});

test("rejects upper-case and mixed-case identity parameters like the Rust guard", () => {
  for (const key of ["HOSTADDR", "HOST", "SERVICE", "SERVICEFILE", "Port", "USER", "DbName"]) {
    assert.throws(() => validateTestDsn(`postgresql://runner@127.0.0.1:55432/aip_test_run?${key}=x`), /identity parameters/);
  }
  for (const key of ["HOSTADDR", "HOST", "SERVICE", "SERVICEFILE"]) {
    assert.throws(() => validateTestDsn(`host=127.0.0.1 port=55432 dbname=aip_test_run user=runner ${key}=x`));
  }
});


test("URI identity checks decode libpq components without normalizing database paths", () => {
  for (const dsn of [
    "postgresql://runner@%2Fvar%2Frun%2Fpostgresql:55432/aip_test_run",
    "postgresql://runner@host%2Cother:55432/aip_test_run",
    "postgresql://runner@127.0.0.1:55432/postgres/../aip_test_run",
    "postgresql://runner@127.0.0.1:55432/aip_test_run%2Fother",
    "postgresql://runner@127.0.0.1:55432/aip_test_run%00",
    "postgresql://runner%00@127.0.0.1:55432/aip_test_run",
    "postgresql://runner@127.0.0.1:55432/aip_test_run?%68ostaddr=127.0.0.1",
    "postgresql://runner@127.0.0.1:55432/aip_test_run?sslmode=require&sslmode=disable",
    "postgresql://runner@127.0.0.1:55432/aip_test_run#fragment",
    "postgresql://runner@127.0.0.1:55432/aip_test_run?sslmode=%00",
  ]) assert.throws(() => validateTestDsn(dsn));
  const accepted = validateTestDsn("postgresql://run%6Eer:p%40ss@[::1]:55432/aip%5Ftest_run?sslmode=disable");
  assert.equal(accepted.user, "runner");
  assert.equal(accepted.dbname, "aip_test_run");
  assert.equal(accepted.host, "[::1]");
});

test("keyword and URI ports must be decimal TCP high ports and hosts must not be socket paths", () => {
  for (const port of ["65536", "1e4", "0xD888", "+55432", "'55432\\n'"]) {
    assert.throws(() => validateTestDsn("host=localhost port=" + port + " dbname=aip_test_run user=runner"));
  }
  for (const host of ["/tmp/postgres", "@socket", "host,other", "'localhost '" ]) {
    assert.throws(() => validateTestDsn("host=" + host + " port=55432 dbname=aip_test_run user=runner"));
  }
  assert.throws(() => validateTestDsn("postgresql://runner@localhost:65536/aip_test_run"));
  assert.equal(validateTestDsn("host=::1 port=65535 dbname=aip_test_run user=runner").port,65535);
  assert.equal(validateTestDsn("host=db.example port=55432 dbname=aip_test_run user=runner").host,"db.example");
});

test("malformed keyword escaping and NUL values are rejected without echoing the DSN", () => {
  for (const dsn of [
    "host=localhost port=55432 dbname=aip_test_run user=runner password=MARKER\\",
    "host=localhost port=55432 dbname=aip_test_run user=runner password=MARKER\0",
    "host=localhost port=55432 dbname=aip_test_run user=runner bad-key=MARKER",
  ]) assert.throws(() => validateTestDsn(dsn), error => !error.message.includes("MARKER"));
});

test("keyword whitespace cannot hide required connection identity from libpq", () => {
  for (const separator of ["\u00a0", "\u2003", "\u2028", "\ufeff"]) {
    assert.throws(() => validateTestDsn("password=fixture" + separator + "host=localhost port=55432 dbname=aip_test_run user=runner"), /ambiguous whitespace/);
  }
  assert.equal(validateTestDsn("host=localhost\tport=55432\n dbname=aip_test_run user=runner").host, "localhost");
});
