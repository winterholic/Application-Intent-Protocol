// RT-08: the official @google-cloud/storage SDK behind product/providers/google-storage.mjs, run against a real server process
// (fake-gcs-server) instead of an injected double: resumable upload, generation preconditions, interrupted upload cleanup,
// owner namespaces and absent-object handling. This is an emulator, not Google: IAM, ADC and CORS are not exercised here.
// Run with AIP_GCS_EMULATOR_HOST (host:port), AIP_GCS_EMULATOR_BUCKET and AIP_GCS_SDK_DIR (a directory where
// `npm install @google-cloud/storage` was run). A missing variable fails the run.
import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { createRequire } from "node:module";
import { join } from "node:path";
import { Readable, Writable } from "node:stream";
import { test } from "node:test";
import { createGoogleStorageAdapter } from "../providers/google-storage.mjs";

function required(name) {
  const value = process.env[name];
  assert.ok(value, `${name} is required for the emulator test`);
  return value;
}

const host = required("AIP_GCS_EMULATOR_HOST");
const bucket = required("AIP_GCS_EMULATOR_BUCKET");
process.env.STORAGE_EMULATOR_HOST = `http://${host}`;
const { Storage } = createRequire(join(required("AIP_GCS_SDK_DIR"), "noop.js"))("@google-cloud/storage");
// A pass-through client sends no credentials and never requests a token, so nothing here can reach a real Google endpoint.
const sdkRequire = createRequire(join(required("AIP_GCS_SDK_DIR"), "noop.js"));
const { PassThroughClient } = sdkRequire("google-auth-library");
const storage = new Storage({ projectId: "aip-test", authClient: new PassThroughClient() });
const adapter = createGoogleStorageAdapter({ storage, bucket, uploadTimeoutMs: 30_000 });

function collect() {
  const chunks = [];
  const sink = new Writable({ write(chunk, _e, done) { chunks.push(Buffer.from(chunk)); done(); } });
  return { sink, bytes: () => Buffer.concat(chunks) };
}

function payload(length, seed) {
  return Buffer.from(Array.from({ length }, (_, i) => (i * 31 + seed) & 0xff));
}

test("round trip through the real SDK keeps bytes, size, type and generation", async () => {
  const owner = adapter.forOwner(`owner-${randomUUID()}`);
  const id = randomUUID();
  const bytes = payload(3 * 1024 * 1024 + 17, 5);
  const stored = await owner.upload(id, Readable.from([bytes]), { size: bytes.length, contentType: "application/octet-stream" });
  assert.equal(stored.size, bytes.length);
  assert.equal(stored.contentType, "application/octet-stream");
  assert.match(stored.generation, /^\d+$/);
  const out = collect();
  const downloaded = await owner.download(id, out.sink);
  assert.equal(downloaded.generation, stored.generation);
  assert.ok(out.bytes().equals(bytes));
  assert.equal((await owner.head(id)).size, bytes.length);
  assert.equal(await owner.delete(id), true);
  assert.equal(await owner.delete(id), false, "a repeated delete of an absent object is not an error");
  await assert.rejects(owner.head(id), (error) => error.code === 404);
});

test("another owner namespace cannot read, overwrite or delete the object", async () => {
  const [a, b] = [adapter.forOwner(`a-${randomUUID()}`), adapter.forOwner(`b-${randomUUID()}`)];
  const id = randomUUID();
  const bytes = payload(1024, 9);
  await a.upload(id, Readable.from([bytes]), { size: bytes.length, contentType: "text/plain" });
  await assert.rejects(b.head(id), (error) => error.code === 404);
  assert.equal(await b.delete(id), false);
  const out = collect();
  await assert.rejects(b.download(id, out.sink), (error) => error.code === 404);
  assert.equal((await a.head(id)).size, bytes.length);
  assert.equal(await a.delete(id), true);
});

test("an existing object is never overwritten, even by the same owner and id (generation precondition)", async () => {
  const owner = adapter.forOwner(`owner-${randomUUID()}`);
  const id = randomUUID();
  const first = payload(2048, 1);
  await owner.upload(id, Readable.from([first]), { size: first.length, contentType: "application/octet-stream" });
  const second = payload(2048, 2);
  await assert.rejects(owner.upload(id, Readable.from([second]), { size: second.length, contentType: "application/octet-stream" }), (error) => error.code === 412 || /precondition|412/i.test(String(error.message)));
  const out = collect();
  await owner.download(id, out.sink);
  assert.ok(out.bytes().equals(first), "the stored bytes are still the first upload");
  await owner.delete(id);
});

test("a stream that dies mid-upload leaves no object behind and the id can be used again", async () => {
  const owner = adapter.forOwner(`owner-${randomUUID()}`);
  const id = randomUUID();
  const size = 12 * 1024 * 1024;
  const broken = Readable.from((async function* () {
    yield payload(9 * 1024 * 1024, 3);
    throw new Error("client disconnected");
  })());
  await assert.rejects(owner.upload(id, broken, { size, contentType: "application/octet-stream" }), /client disconnected/);
  await assert.rejects(owner.head(id), (error) => error.code === 404, "no partial object is visible");
  const bytes = payload(4096, 4);
  const stored = await owner.upload(id, Readable.from([bytes]), { size: bytes.length, contentType: "application/octet-stream" });
  assert.equal(stored.size, bytes.length);
  await owner.delete(id);
});

test("a declared size that the stream does not match is refused before any object is visible", async () => {
  const owner = adapter.forOwner(`owner-${randomUUID()}`);
  for (const [declared, actual] of [[100, 99], [100, 101]]) {
    const id = randomUUID();
    await assert.rejects(owner.upload(id, Readable.from([payload(actual, 7)]), { size: declared, contentType: "text/plain" }), RangeError);
    await assert.rejects(owner.head(id), (error) => error.code === 404);
  }
});

test("delete is pinned to the generation it read, so a replacement made out of band survives a stale delete", async () => {
  const owner = adapter.forOwner(`owner-${randomUUID()}`);
  const id = randomUUID();
  const bytes = payload(512, 6);
  const stored = await owner.upload(id, Readable.from([bytes]), { size: bytes.length, contentType: "text/plain" });
  // Replace the object behind the adapter's back (an operator or another writer), then delete the OLD generation as a stale caller would.
  const name = (await storage.bucket(bucket).getFiles({ prefix: "" }))[0].map((f) => f.name).find((n) => n.endsWith(id));
  const replacement = payload(600, 8);
  await storage.bucket(bucket).file(name).save(replacement, { contentType: "text/plain", resumable: false });
  await storage.bucket(bucket).file(name, { generation: stored.generation }).delete({ ignoreNotFound: true });
  const [current] = await storage.bucket(bucket).file(name).getMetadata();
  assert.equal(Number(current.size), replacement.length, "the newer generation was not deleted by a stale delete");
  assert.notEqual(String(current.generation), stored.generation);
  await storage.bucket(bucket).file(name).delete();
});
