import assert from "node:assert/strict";
import { Readable, Writable } from "node:stream";
import { test } from "node:test";
import { createGoogleStorageAdapter, createGoogleStorageProvider } from "../providers/google-storage.mjs";

function fakeStorage() {
  const objects = new Map();
  const streamOptions = [];
  const selected = [];
  return {
    objects,
    streamOptions,
    selected,
    bucket(name) {
      assert.equal(name, "bucket-a");
      return {
        file(objectName, options = {}) {
          selected.push({ objectName, options });
          const record = objects.get(objectName);
          return {
            createWriteStream(writeOptions) {
              streamOptions.push(writeOptions);
              const chunks = [];
              return new Writable({
                write(chunk, _encoding, done) {
                  chunks.push(Buffer.from(chunk));
                  done();
                },
                final(done) {
                  const data = Buffer.concat(chunks);
                  objects.set(objectName, { data, contentType: writeOptions.metadata.contentType, generation: "7", etag: "etag-7" });
                  done();
                },
              });
            },
            createReadStream() {
              if (!record) return Readable.from((async function* () { throw Object.assign(new Error("missing"), { code: 404 }); })());
              return Readable.from([record.data]);
            },
            async getMetadata() {
              const current = objects.get(objectName);
              if (!current) throw Object.assign(new Error("missing"), { code: 404 });
              return [{ size: String(current.data.length), contentType: current.contentType, generation: current.generation, etag: current.etag }];
            },
            async delete(options) {
              assert.equal(options.ignoreNotFound, true);
              if (!objects.has(objectName)) return;
              objects.delete(objectName);
            },
          };
        },
      };
    },
  };
}

const uuid = "7de0de57-f817-43f6-9de0-715e92310acd";

test("streams bounded objects through official SDK options and generation-safe cleanup", async () => {
  const storage = fakeStorage();
  const provider = createGoogleStorageAdapter({ storage, bucket: "bucket-a", maxBytes: 1024 });
  const owner = provider.forOwner("tenant-a");
  const payload = Buffer.from("streamed bytes");
  const result = await owner.upload(uuid, Readable.from([payload.subarray(0, 4), payload.subarray(4)]), {
    size: payload.length,
    contentType: "application/octet-stream",
  });
  assert.equal(result.size, payload.length);
  assert.equal(storage.streamOptions[0].resumable, true);
  assert.equal(storage.streamOptions[0].chunkSize, 8 * 1024 * 1024);
  assert.equal(storage.streamOptions[0].preconditionOpts.ifGenerationMatch, 0);
  const objectName = storage.selected[0].objectName;
  assert.match(objectName, /^[a-f0-9]{64}\//);

  const output = [];
  await owner.download(uuid, new Writable({ write(chunk, _encoding, done) { output.push(Buffer.from(chunk)); done(); } }));
  assert.deepEqual(Buffer.concat(output), payload);
  assert.equal((await owner.head(uuid)).generation, "7");
  assert.equal(await owner.delete(uuid), true);
  assert.equal(await owner.delete(uuid), false);
  assert.ok(storage.selected.some(({ options }) => options.generation === "7"), "reads and deletes must target an inspected generation");
});

test("object HEAD distinguishes legitimate zero size from unavailable or malformed metadata", async () => {
  let size;
  const storage = { bucket: () => ({ file: () => ({ getMetadata: async () => [{ size, generation: "7", contentType: "text/plain", etag: "e" }] }) }) };
  const adapter = createGoogleStorageAdapter({ storage, bucket: "bucket-a", maxBytes: 1024 });
  for (const [raw, expected] of [[0, 0], ["0", 0], [9, 9], ["42", 42], [5 * 1024 ** 4, 5 * 1024 ** 4], [String(5 * 1024 ** 4), 5 * 1024 ** 4]]) {
    size = raw;
    assert.deepEqual(await adapter.head(uuid), { size: expected, contentType: "text/plain", generation: "7", etag: "e" });
  }
  for (const raw of [undefined, null, false, -1, 1.5, "1.5", "", " ", "7\n", 5 * 1024 ** 4 + 1]) {
    size = raw;
    await assert.rejects(adapter.head(uuid), { name: "RangeError", message: "object metadata has invalid size" });
  }
});

test("rejects invalid IDs and streams whose byte count violates declared size", async () => {
  const storage = fakeStorage();
  const provider = createGoogleStorageAdapter({ storage, bucket: "bucket-a", maxBytes: 1024 });
  await assert.rejects(provider.upload("../escape", Readable.from([Buffer.from("x")]), { size: 1, contentType: "text/plain" }), /object id/i);
  await assert.rejects(provider.upload(uuid, Readable.from([Buffer.from("too long")]), { size: 2, contentType: "text/plain" }), /size/i);
  await assert.rejects(provider.upload(uuid, Readable.from([Buffer.from("x")]), { size: 1025, contentType: "text/plain" }), /limit/i);
  assert.equal(storage.objects.size, 0);
});

test("a missing official SDK reports the optional package instead of a raw module error", async (t) => {
  const installed = await import("@google-cloud/storage").then(() => true, () => false);
  if (installed) return t.skip("official SDK is installed");
  await assert.rejects(createGoogleStorageProvider({ bucket: "bucket-a" }), { code: "PROVIDER_PACKAGE_MISSING" });
});

test("rejects malformed namespace scalars and full-string metadata before SDK calls", async () => {
  const storage = fakeStorage();
  assert.throws(() => createGoogleStorageAdapter({ storage, bucket: "bucket-a\n" }), /bucket/);
  const provider = createGoogleStorageAdapter({ storage, bucket: "bucket-a" });
  for (const malformed of ["tenant\ud800", "tenant\udfff"]) {
    assert.throws(() => provider.forOwner(malformed), /owner/);
  }
  await assert.rejects(provider.head(uuid + "\n"), /object id/);
  await assert.rejects(provider.upload(uuid, Readable.from([Buffer.from("x")]), {
    size: 1, contentType: "text/plain\n",
  }), /content type/);
  assert.equal(storage.selected.length, 0);
  const first = provider.forOwner("tenant\ufffd");
  const second = provider.forOwner("tenant🙂");
  await first.upload(uuid, Readable.from([Buffer.from("x")]), { size: 1, contentType: "text/plain" });
  await second.upload(uuid, Readable.from([Buffer.from("x")]), { size: 1, contentType: "text/plain" });
  assert.equal(storage.objects.size, 2);
});
