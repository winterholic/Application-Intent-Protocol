// RT-06 convert module: refusal codes, bounds and decoded-pixel parity of the Node and Python modules, with a recording ctx.
// PNG fixtures come from an independent encoder in this file (every colour type, every scanline filter) and the outputs are
// checked by an independent decoder, not by the module under test. JPEG and WebP fixtures are decoded by libjpeg and libwebp
// (see fixtures/convert/make_fixtures.py), GIF by the LZW encoder of that script (cross-checked with macOS sips), PDF by construction.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { test } from "node:test";
import zlib from "node:zlib";
import { fileURLToPath } from "node:url";
import crypto from "node:crypto";
import fs from "node:fs";
import { createConverter, decodeImage, decodePng } from "../convert/aip-convert.mjs";

const PY_MODULE = fileURLToPath(new URL("../convert/aip_convert.py", import.meta.url));

class Rejected extends Error {
  constructor(code, message) { super(message); this.appCode = code; }
}
function ctx(files) {
  const puts = [];
  return {
    puts,
    reject: (code, message) => new Rejected(code, message),
    files: {
      get: async (bucket, id) => {
        assert.equal(bucket, "uploads");
        if (!(id in files)) throw new Rejected("NOT_FOUND", "missing");
        return { base64: Buffer.from(files[id]).toString("base64") };
      },
      put: async (bucket, file, key) => { puts.push({ bucket, key, ...file, bytes: Buffer.from(file.base64, "base64") }); return { id: `out-${puts.length}` }; },
    },
  };
}
const converter = createConverter({ source: "uploads", output: "thumbs" });
const refuses = (promise, code) => assert.rejects(promise, (error) => error.appCode === code, code);

const crcTable = new Uint32Array(256).map((_, n) => { let c = n; for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1; return c >>> 0; });
const crc = (buf) => { let c = 0xffffffff; for (const b of buf) c = crcTable[(c ^ b) & 0xff] ^ (c >>> 8); return (c ^ 0xffffffff) >>> 0; };
function chunk(type, data, badCrc = false) {
  const head = Buffer.alloc(4); head.writeUInt32BE(data.length);
  const body = Buffer.concat([Buffer.from(type, "latin1"), data]);
  const tail = Buffer.alloc(4); tail.writeUInt32BE((crc(body) ^ (badCrc ? 1 : 0)) >>> 0);
  return Buffer.concat([head, body, tail]);
}
const SIG = Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]);
function ihdr(w, h, depth, color, interlace = 0) {
  const b = Buffer.alloc(13); b.writeUInt32BE(w, 0); b.writeUInt32BE(h, 4); b[8] = depth; b[9] = color; b[12] = interlace; return b;
}
const paeth = (a, b, c) => { const p = a + b - c, pa = Math.abs(p - a), pb = Math.abs(p - b), pc = Math.abs(p - c); return pa <= pb && pa <= pc ? a : pb <= pc ? b : c; };
/** Independent encoder: `pixel(x, y)` returns the channel bytes; scanline y uses filter y % 5. */
function png({ w, h, color = 2, channels = { 0: 1, 2: 3, 3: 1, 4: 2, 6: 4 }[color], pixel, palette, extra = [], depth = 8, interlace = 0, filters = [0, 1, 2, 3, 4] }) {
  const stride = w * channels, rows = [];
  for (let y = 0; y < h; y++) rows.push(Buffer.from(Array.from({ length: stride }, (_, i) => pixel(Math.floor(i / channels), y)[i % channels])));
  const scan = Buffer.alloc((stride + 1) * h);
  for (let y = 0; y < h; y++) {
    const f = filters[y % filters.length]; scan[y * (stride + 1)] = f;
    for (let i = 0; i < stride; i++) {
      const left = i >= channels ? rows[y][i - channels] : 0, up = y ? rows[y - 1][i] : 0, ul = y && i >= channels ? rows[y - 1][i - channels] : 0;
      const pred = [0, left, up, (left + up) >> 1, paeth(left, up, ul)][f];
      scan[y * (stride + 1) + 1 + i] = (rows[y][i] - pred) & 0xff;
    }
  }
  return Buffer.concat([SIG, chunk("IHDR", ihdr(w, h, depth, color, interlace)), ...(palette ? [chunk("PLTE", palette)] : []), ...extra, chunk("IDAT", zlib.deflateSync(scan)), chunk("IEND", Buffer.alloc(0))]);
}
/** Independent decoder of the module's output (colour type 2 or 6, filters None/Sub/Up/Average/Paeth). */
function readBack(bytes) {
  assert.deepEqual([...bytes.subarray(0, 8)], [...SIG]);
  let off = 8, hdr, idat = [];
  while (off < bytes.length) {
    const len = bytes.readUInt32BE(off), type = bytes.toString("latin1", off + 4, off + 8), data = bytes.subarray(off + 8, off + 8 + len);
    assert.equal(bytes.readUInt32BE(off + 8 + len), crc(bytes.subarray(off + 4, off + 8 + len)), "crc");
    if (type === "IHDR") hdr = { w: data.readUInt32BE(0), h: data.readUInt32BE(4), color: data[9], depth: data[8] };
    if (type === "IDAT") idat.push(data);
    off += 12 + len;
  }
  const ch = hdr.color === 6 ? 4 : 3, stride = hdr.w * ch, raw = zlib.inflateSync(Buffer.concat(idat)), rows = [], filterBytes = [];
  assert.equal(raw.length, (stride + 1) * hdr.h, "inflated size");
  for (let y = 0; y < hdr.h; y++) {
    const f = raw[y * (stride + 1)], row = Buffer.from(raw.subarray(y * (stride + 1) + 1, (y + 1) * (stride + 1)));
    filterBytes.push(f);
    for (let i = 0; i < stride; i++) {
      const l = i >= ch ? row[i - ch] : 0, u = y ? rows[y - 1][i] : 0, ul = y && i >= ch ? rows[y - 1][i - ch] : 0;
      row[i] = (row[i] + [0, l, u, (l + u) >> 1, paeth(l, u, ul)][f]) & 0xff;
    }
    rows.push(row);
  }
  const px = (x, y) => [...rows[y].subarray(x * ch, (x + 1) * ch)];
  return { ...hdr, px, filterBytes, rgba: () => Buffer.concat(rows.map((row) => { const out = Buffer.alloc(hdr.w * 4); for (let x = 0; x < hdr.w; x++) { for (let c = 0; c < 3; c++) out[x * 4 + c] = row[x * ch + c]; out[x * 4 + 3] = ch === 4 ? row[x * ch + 3] : 255; } return out; })) };
}
const quadrants = (x, y) => [x < 8 ? (y < 4 ? 255 : 0) : 0, x >= 8 && y < 4 ? 255 : 0, x < 8 && y >= 4 ? 255 : 0];

test("thumbnail averages exactly and writes a fresh unfiltered PNG under the declared bucket and key", async () => {
  const c = ctx({ a: png({ w: 16, h: 8, pixel: quadrants }) });
  const out = await converter.thumbnail(c, "a", { maxSide: 4, name: "t.png", key: "k1" });
  assert.deepEqual([out.width, out.height, out.sourceWidth, out.sourceHeight], [4, 2, 16, 8]);
  assert.equal(c.puts.length, 1);
  assert.deepEqual([c.puts[0].bucket, c.puts[0].key, c.puts[0].name, c.puts[0].mediaType], ["thumbs", "k1", "t.png", "image/png"]);
  const back = readBack(c.puts[0].bytes);
  assert.deepEqual([back.w, back.h, back.color, back.depth], [4, 2, 2, 8]);
  assert.deepEqual(back.px(0, 0), [255, 0, 0]); assert.deepEqual(back.px(3, 0), [0, 255, 0]); assert.deepEqual(back.px(1, 1), [0, 0, 255]); assert.deepEqual(back.px(3, 1), [0, 0, 0]);
  assert.ok(back.filterBytes.every((f) => f <= 2), "output scanlines use the None, Sub or Up filter");
  assert.equal(out.bytes, c.puts[0].bytes.length);
});

test("every colour type and every scanline filter decodes to the same pixels", async () => {
  const w = 7, h = 10, rgb = (x, y) => [(x * 37 + y * 11) & 255, (x * 5 + y * 71) & 255, (x * 101 + y * 3) & 255];
  const variants = {
    rgb: png({ w, h, color: 2, pixel: rgb }),
    rgbaOpaque: png({ w, h, color: 6, pixel: (x, y) => [...rgb(x, y), 255] }),
    rgbFilter4: png({ w, h, color: 2, pixel: rgb, filters: [4] }),
    rgbFilter3: png({ w, h, color: 2, pixel: rgb, filters: [3] }),
  };
  const reference = (await (async () => { const c = ctx(variants); await converter.thumbnail(c, "rgb", { maxSide: 1024 }); return readBack(c.puts[0].bytes); })());
  for (const name of ["rgbFilter4", "rgbFilter3", "rgbaOpaque"]) {
    const c = ctx(variants); await converter.thumbnail(c, name, { maxSide: 1024 }); const back = readBack(c.puts[0].bytes);
    for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) assert.deepEqual(back.px(x, y).slice(0, 3), reference.px(x, y), `${name} ${x},${y}`);
    assert.equal(back.color, name === "rgbaOpaque" ? 6 : 2, "alpha is kept only when the source had it");
  }
  const gray = ctx({ g: png({ w, h, color: 0, pixel: (x, y) => [(x * 30 + y) & 255] }) });
  await converter.thumbnail(gray, "g", { maxSide: 1024 });
  assert.deepEqual(readBack(gray.puts[0].bytes).px(2, 3), [63, 63, 63]);
  const ga = ctx({ g: png({ w, h, color: 4, pixel: (x, y) => [x * 30, 128] }) });
  await converter.thumbnail(ga, "g", { maxSide: 1024 });
  assert.deepEqual(readBack(ga.puts[0].bytes).px(2, 3), [60, 60, 60, 128]);
  const palette = Buffer.from([10, 20, 30, 40, 50, 60]);
  const pal = ctx({ p: png({ w: 2, h: 1, color: 3, palette, pixel: (x) => [x] }) });
  await converter.thumbnail(pal, "p", { maxSide: 1024 });
  assert.deepEqual([readBack(pal.puts[0].bytes).px(0, 0), readBack(pal.puts[0].bytes).px(1, 0)], [[10, 20, 30], [40, 50, 60]]);
  await refuses(converter.thumbnail(ctx({ p: png({ w: 2, h: 1, color: 3, palette, pixel: (x) => [x + 1] }) }), "p"), "CORRUPT_PNG");
});

test("ancillary metadata chunks are dropped from the output", async () => {
  const meta = chunk("tEXt", Buffer.from("Comment\0secret-location 37.5,127.0"));
  const c = ctx({ a: png({ w: 4, h: 4, pixel: () => [1, 2, 3], extra: [meta] }) });
  await converter.thumbnail(c, "a", { maxSide: 4 });
  assert.ok(!c.puts[0].bytes.includes(Buffer.from("secret-location")));
});

test("malformed, hostile and unsupported images are refused with a stable code and nothing is written", async () => {
  const good = png({ w: 4, h: 4, pixel: () => [1, 2, 3] });
  const bombIdat = zlib.deflateSync(Buffer.alloc(60 * 1024 * 1024));
  const bomb = Buffer.concat([SIG, chunk("IHDR", ihdr(1000, 1000, 8, 2)), chunk("IDAT", bombIdat), chunk("IEND", Buffer.alloc(0))]);
  const cases = {
    NOT_AN_IMAGE: [Buffer.from("this is plain text, not an image at all......"), Buffer.alloc(40), Buffer.from("<svg xmlns='http://www.w3.org/2000/svg' onload='alert(1)'/>")],
    CORRUPT_GIF: [Buffer.concat([Buffer.from("GIF89a"), Buffer.from([10, 0, 10, 0, 0, 0, 0, 0x3b])])],
    CORRUPT_PNG: [
      Buffer.concat([good.subarray(0, good.length - 20)]),
      Buffer.concat([SIG, chunk("IHDR", ihdr(4, 4, 8, 2), true), chunk("IEND", Buffer.alloc(0))]),
      bomb,
      Buffer.concat([SIG, chunk("IHDR", ihdr(4, 4, 8, 2)), chunk("IDAT", zlib.deflateSync(Buffer.alloc(10))), chunk("IEND", Buffer.alloc(0))]),
      Buffer.concat([SIG, chunk("IHDR", ihdr(4, 4, 8, 2)), chunk("IDAT", zlib.deflateSync(Buffer.alloc(52, 9))), chunk("IEND", Buffer.alloc(0))]),
      Buffer.concat([SIG, chunk("IEND", Buffer.alloc(0)), chunk("IHDR", ihdr(1, 1, 8, 2))]),
    ],
    UNSUPPORTED_PNG: [png({ w: 4, h: 4, pixel: () => [1, 2, 3], interlace: 1 }), Buffer.concat([SIG, chunk("IHDR", ihdr(2, 2, 16, 2)), chunk("IDAT", zlib.deflateSync(Buffer.alloc(26))), chunk("IEND", Buffer.alloc(0))]), png({ w: 2, h: 2, pixel: () => [1, 2, 3], extra: [chunk("XXXX", Buffer.alloc(1))] })],
    IMAGE_TOO_LARGE: [Buffer.concat([SIG, chunk("IHDR", ihdr(40000, 40000, 8, 2)), chunk("IDAT", zlib.deflateSync(Buffer.alloc(10))), chunk("IEND", Buffer.alloc(0))]), Buffer.concat([SIG, chunk("IHDR", ihdr(0, 5, 8, 2)), chunk("IDAT", zlib.deflateSync(Buffer.alloc(10))), chunk("IEND", Buffer.alloc(0))])],
    INPUT_TOO_LARGE: [Buffer.alloc(1024 * 1024 + 1)],
  };
  for (const [code, inputs] of Object.entries(cases)) {
    for (const [i, input] of inputs.entries()) {
      const c = ctx({ a: input });
      await refuses(converter.thumbnail(c, "a"), code);
      assert.equal(c.puts.length, 0, `${code} #${i} wrote output`);
    }
  }
  await refuses(converter.thumbnail(ctx({ a: good }), "a", { maxSide: 0 }), "BAD_OPTION");
  await refuses(converter.thumbnail(ctx({ a: good }), "a", { maxSide: 5000 }), "BAD_OPTION");
  assert.throws(() => createConverter({ limits: { maxPixels: 0 } }));
});

test("normalizeText unifies line endings, strips a BOM and refuses non-text", async () => {
  const c = ctx({ a: Buffer.from("\ufeffone\r\ntwo\rthree\n안녕\n"), b: Buffer.from([0x61, 0xff, 0x62]), c: Buffer.from("a\u0000b"), d: Buffer.from("\ufeff\ufeffx"), e: Buffer.alloc(0) });
  const out = await converter.normalizeText(c, "a");
  assert.equal(c.puts[0].bytes.toString("utf8"), "one\ntwo\nthree\n안녕\n");
  assert.deepEqual([out.lines, c.puts[0].mediaType, c.puts[0].name, c.puts[0].key], [4, "text/plain", "normalized.txt", "text-v1"]);
  await refuses(converter.normalizeText(c, "b"), "NOT_UTF8_TEXT");
  await refuses(converter.normalizeText(c, "c"), "NOT_UTF8_TEXT");
  assert.equal((await converter.normalizeText(c, "e")).lines, 0);
  await converter.normalizeText(c, "d");
  assert.equal(c.puts.at(-1).bytes.toString("utf8"), "\ufeffx", "only one leading BOM is stripped");
});

test("summarizeCsv parses quoted fields and refuses ragged or unbalanced input", async () => {
  const c = ctx({
    ok: Buffer.from('name,qty\r\n"a,b",2\r\n"say ""hi""",5\r\n"multi\nline",1\r\n'),
    ragged: Buffer.from("a,b\n1\n"), open: Buffer.from('a,b\n"x,1\n'), junk: Buffer.from('a,b\n"x"y,1\n'), mid: Buffer.from('a,b\nx"y",1\n'), empty: Buffer.alloc(0),
  });
  assert.deepEqual(await converter.summarizeCsv(c, "ok", { sumColumn: 1 }), { rows: 3, columns: 2, total: 8 });
  assert.deepEqual(await converter.summarizeCsv(c, "ok"), { rows: 3, columns: 2, total: 0 });
  for (const id of ["ragged", "open", "junk", "mid", "empty"]) await refuses(converter.summarizeCsv(c, id), "MALFORMED_CSV");
  await refuses(converter.summarizeCsv(c, "ok", { sumColumn: 2 }), "BAD_OPTION");
  await refuses(converter.summarizeCsv(ctx({ a: Buffer.from("a\n" + "1\n".repeat(100_002)) }), "a"), "INPUT_TOO_LARGE");
});

test("the Python module produces identical thumbnail pixels, byte-identical text and summaries and the same refusals", () => {
  const w = 33, h = 21;
  const inputs = {
    rgb: png({ w, h, color: 2, pixel: (x, y) => [(x * 7) & 255, (y * 13) & 255, (x * y) & 255] }),
    rgba: png({ w, h, color: 6, pixel: (x, y) => [(x * 7) & 255, (y * 13) & 255, (x * y) & 255, (x * 9 + y) & 255] }),
    gray: png({ w, h, color: 0, pixel: (x, y) => [(x * 3 + y) & 255] }),
    palette: png({ w: 5, h: 3, color: 3, palette: Buffer.from([1, 2, 3, 4, 5, 6, 7, 8, 9]), pixel: (x, y) => [(x + y) % 3] }),
    bad: Buffer.from("not a png at all, just text.................."),
    text: Buffer.from("\ufeffa\r\nb\rc\n"),
    csv: Buffer.from('h,n\n"x,y",4\nz,5\n'),
  };
  const driver = `
import asyncio, base64, importlib.util, json, sys
spec = importlib.util.spec_from_file_location("aip_convert", sys.argv[1]); m = importlib.util.module_from_spec(spec); spec.loader.exec_module(m)
inputs = json.load(sys.stdin)
class Rej(Exception):
    def __init__(self, code, message): super().__init__(message); self.app_code = code
class Files:
    def __init__(self): self.puts = []
    async def get(self, bucket, id): return {"base64": inputs[id]}
    async def put(self, bucket, f, key): self.puts.append(f["base64"]); return {"id": "out"}
class Ctx:
    def __init__(self): self.files = Files()
    def reject(self, code, message): return Rej(code, message)
async def run():
    conv = m.create_converter("uploads", "thumbs"); out = {}
    for name, call in [("rgb", lambda c: conv.thumbnail(c, "rgb", max_side=8)), ("rgba", lambda c: conv.thumbnail(c, "rgba", max_side=10)), ("gray", lambda c: conv.thumbnail(c, "gray", max_side=64)),
                       ("palette", lambda c: conv.thumbnail(c, "palette", max_side=2)), ("bad", lambda c: conv.thumbnail(c, "bad")),
                       ("text", lambda c: conv.normalize_text(c, "text")), ("csv", lambda c: conv.summarize_csv(c, "csv", sum_column=1))]:
        c = Ctx()
        try: result = await call(c); out[name] = {"result": result, "put": c.files.puts}
        except Rej as e: out[name] = {"refused": e.app_code, "put": c.files.puts}
    print(json.dumps(out))
asyncio.run(run())`;
  const run = spawnSync("python3", ["-I", "-c", driver, PY_MODULE], { input: JSON.stringify(Object.fromEntries(Object.entries(inputs).map(([k, v]) => [k, v.toString("base64")]))), encoding: "utf8" });
  assert.equal(run.status, 0, run.stderr);
  const python = JSON.parse(run.stdout);
  const calls = { rgb: [8], rgba: [10], gray: [64], palette: [2] };
  return (async () => {
    for (const [name, [side]] of Object.entries(calls)) {
      const c = ctx(inputs); const result = await converter.thumbnail(c, name, { maxSide: side });
      // The compressed bytes depend on each runtime's zlib build; the decoded pixels and the metadata are specified exactly.
      const { bytes: _node, ...nodeResult } = result;
      const { bytes: _python, ...pythonResult } = python[name].result;
      assert.deepEqual(pythonResult, { ...nodeResult, fileId: "out" }, name);
      const nodeImage = decodePng(Buffer.from(c.puts[0].base64, "base64"), c);
      const pythonImage = decodePng(Buffer.from(python[name].put[0], "base64"), c);
      assert.deepEqual([pythonImage.width, pythonImage.height, pythonImage.alpha, Buffer.from(pythonImage.pixels).toString("hex")],
        [nodeImage.width, nodeImage.height, nodeImage.alpha, Buffer.from(nodeImage.pixels).toString("hex")], `${name}: the two modules must write identical pixels`);
    }
    assert.equal(python.bad.refused, "NOT_AN_IMAGE");
    const t = ctx(inputs); const text = await converter.normalizeText(t, "text");
    assert.deepEqual(python.text.result, { ...text, fileId: "out" }); assert.equal(python.text.put[0], t.puts[0].base64);
    assert.deepEqual(python.csv.result, await converter.summarizeCsv(ctx(inputs), "csv", { sumColumn: 1 }));
  })();
});

// ---------------------------------------------------------------------------------------------------------------------
// RT-06 follow-up: JPEG, GIF and lossless WebP input, PDF page count and text, compressed thumbnails under the output limit.
// ---------------------------------------------------------------------------------------------------------------------
const FIXTURES = new URL("./fixtures/convert/", import.meta.url);
const fixture = (name) => fs.readFileSync(new URL(name, FIXTURES));
const expected = JSON.parse(fs.readFileSync(new URL("expected.json", FIXTURES), "utf8"));
const sha256 = (buffer) => crypto.createHash("sha256").update(buffer).digest("hex");
const imageFixtures = Object.entries(expected).filter(([name]) => !name.endsWith(".pdf"));
const pdfFixtures = Object.entries(expected).filter(([name]) => name.endsWith(".pdf"));
const textOf = (c, index = 0) => Buffer.from(c.puts[index].base64, "base64").toString("utf8");

/** Runs the Python module on a list of {fixture|data, op, args} jobs and returns {name: {result, put} | {refused}}. */
function pythonRun(jobs, limits = {}) {
  const driver = `
import asyncio, base64, hashlib, importlib.util, json, sys
spec = importlib.util.spec_from_file_location("aip_convert", sys.argv[1]); m = importlib.util.module_from_spec(spec); spec.loader.exec_module(m)
payload = json.load(sys.stdin)
class Rej(Exception):
    def __init__(self, code, message): super().__init__(message); self.app_code = code
class Files:
    def __init__(self, data): self.data, self.puts = data, []
    async def get(self, bucket, id): return {"base64": base64.b64encode(self.data).decode()}
    async def put(self, bucket, f, key): self.puts.append(f["base64"]); return {"id": "out"}
class Ctx:
    def __init__(self, data): self.files = Files(data)
    def reject(self, code, message): return Rej(code, message)
async def main():
    out = {}
    conv = m.create_converter("uploads", "thumbs", **payload["limits"])
    for job in payload["jobs"]:
        c = Ctx(base64.b64decode(job["data"]))
        try:
            if job["op"] == "thumbnail": result = await conv.thumbnail(c, "f", max_side=job.get("maxSide", 128))
            elif job["op"] == "image": 
                w, h, rgba, alpha, fmt = m.decode_image(c.files.data, c); result = {"width": w, "height": h, "alpha": alpha, "format": fmt, "sha": hashlib.sha256(rgba).hexdigest()}
            elif job["op"] == "pdfInfo": result = await conv.pdf_info(c, "f")
            elif job["op"] == "pdfText": result = await conv.extract_pdf_text(c, "f", max_pages=job.get("maxPages", 50))
            out[job["name"]] = {"result": result, "put": c.files.puts}
        except Rej as e: out[job["name"]] = {"refused": e.app_code}
    print(json.dumps(out))
asyncio.run(main())`;
  const run = spawnSync("python3", ["-I", "-c", driver, PY_MODULE], { input: JSON.stringify({ limits, jobs: jobs.map((j) => ({ ...j, data: j.data.toString("base64") })) }), encoding: "utf8", maxBuffer: 1 << 28 });
  assert.equal(run.status, 0, run.stderr);
  return JSON.parse(run.stdout);
}
const pixelsOfPut = (c, index = 0) => readBack(c.puts[index].bytes).rgba();
const pixelsOfBase64 = (b64) => readBack(Buffer.from(b64, "base64")).rgba();

test("every JPEG, GIF and WebP fixture decodes to the pixels libjpeg, libwebp and the fixture writer define", () => {
  const c = ctx({});
  for (const [name, want] of imageFixtures) {
    if (name === "webp-lossy.webp") continue;
    const image = decodeImage(fixture(name), c);
    assert.deepEqual([image.width, image.height, image.alpha, image.format], [want.width, want.height, want.alpha, want.format], name);
    assert.equal(sha256(image.pixels), want.rgbaSha256, `${name}: decoded pixels differ from the reference decoder`);
  }
  assert.ok(imageFixtures.length >= 24, "the fixture set was not silently emptied");
});

test("a thumbnail of every fixture keeps the decoded pixels exactly and is a compressed PNG without metadata", async () => {
  for (const [name, want] of imageFixtures) {
    if (name === "webp-lossy.webp") continue;
    if (want.outputTooLarge) {
      // 115 KB of JPEG that decodes to 1.2 MB of incompressible pixels: refused in both languages, nothing written
      const big = ctx({ a: fixture(name) });
      await refuses(converter.thumbnail(big, "a", { maxSide: 1024 }), "OUTPUT_TOO_LARGE");
      assert.equal(big.puts.length, 0);
      assert.equal(pythonRun([{ name: "n", op: "thumbnail", maxSide: 1024, data: fixture(name) }]).n.refused, "OUTPUT_TOO_LARGE");
      const fits = ctx({ a: fixture(name) });
      assert.ok((await converter.thumbnail(fits, "a", { maxSide: 400 })).bytes < 1024 * 1024, "a smaller maxSide fits");
      continue;
    }
    const c = ctx({ a: fixture(name) });
    const out = await converter.thumbnail(c, "a", { maxSide: 1024 });
    assert.equal(out.sourceFormat, want.format);
    assert.equal(sha256(pixelsOfPut(c)), want.rgbaSha256, `${name}: the written PNG does not decode to the source pixels`);
    assert.ok(!c.puts[0].bytes.includes(Buffer.from("secret-location")), `${name}: metadata leaked into the thumbnail`);
    assert.ok(!["tEXt", "eXIf", "iCCP"].some((t) => c.puts[0].bytes.includes(Buffer.from(t))), name);
  }
  // the EXIF fixture really carries the text in the source
  assert.ok(fixture("jpeg-37-exif.jpg").includes(Buffer.from("secret-location")));
});

test("the Python module decodes every fixture to the same pixels as libjpeg, libwebp and the fixture writer", () => {
  const jobs = imageFixtures.filter(([name]) => name !== "webp-lossy.webp").map(([name]) => ({ name, op: "image", data: fixture(name) }));
  const python = pythonRun(jobs);
  for (const [name, want] of imageFixtures) {
    if (name === "webp-lossy.webp") continue;
    const got = python[name].result;
    assert.deepEqual([got.width, got.height, got.alpha, got.format, got.sha], [want.width, want.height, want.alpha, want.format, want.rgbaSha256], name);
  }
});

test("Node and Python write identical thumbnail pixels for resized JPEG, GIF and WebP", async () => {
  const names = ["jpeg-37-420.jpg", "jpeg-64-prog420.jpg", "jpeg-37-gray.jpg", "gif-transparent-offset.gif", "gif-interlaced.gif", "webp-37-alpha.webp", "webp-palette-13.webp"];
  const python = pythonRun(names.map((name) => ({ name, op: "thumbnail", maxSide: 9, data: fixture(name) })));
  for (const name of names) {
    const c = ctx({ a: fixture(name) });
    const result = await converter.thumbnail(c, "a", { maxSide: 9 });
    const { bytes: _n, ...node } = result;
    const { bytes: _p, ...py } = python[name].result;
    assert.deepEqual(py, { ...node, fileId: "out" }, name);
    assert.equal(sha256(pixelsOfBase64(python[name].put[0])), sha256(pixelsOfPut(c)), `${name}: resized pixels differ between the modules`);
    assert.ok(node.width <= 9 && node.height <= 9);
  }
});

test("hostile JPEG, GIF and WebP files are refused with a stable code, before a large allocation, and write nothing", async () => {
  const jpeg = fixture("jpeg-37-420.jpg"), prog = fixture("jpeg-37-prog420.jpg"), gif = fixture("gif-basic.gif"), webp = fixture("webp-64-lossless.webp");
  const sof = (data, edit) => { const copy = Buffer.from(data); const at = copy.indexOf(Buffer.from([0xff, 0xc0])) >= 0 ? copy.indexOf(Buffer.from([0xff, 0xc0])) : copy.indexOf(Buffer.from([0xff, 0xc2])); edit(copy, at); return copy; };
  const withoutMarker = (data, marker) => { const at = data.indexOf(Buffer.from([0xff, marker])); const len = data.readUInt16BE(at + 2); return Buffer.concat([data.subarray(0, at), data.subarray(at + 2 + len)]); };
  const riff = (chunks) => { const body = Buffer.concat([Buffer.from("WEBP"), ...chunks]); const head = Buffer.alloc(8); head.write("RIFF"); head.writeUInt32LE(body.length, 4); return Buffer.concat([head, body]); };
  const tag = (name, data) => { const head = Buffer.alloc(8); head.write(name); head.writeUInt32LE(data.length, 4); return Buffer.concat([head, data, Buffer.alloc(data.length & 1)]); };
  const lossless = webp.subarray(20, 20 + webp.readUInt32LE(16));
  const vp8l = (w, h) => { const hdr = Buffer.from(lossless); const v = ((w - 1) | ((h - 1) << 14)) >>> 0; hdr.writeUInt32LE(v, 1); return hdr; };
  const cases = {
    IMAGE_TOO_LARGE: [sof(jpeg, (b, at) => b.writeUInt16BE(65535, at + 5)), sof(prog, (b, at) => { b.writeUInt16BE(40000, at + 5); b.writeUInt16BE(40000, at + 7); }),
      Buffer.concat([gif.subarray(0, 6), Buffer.from([0xff, 0xff, 0xff, 0xff]), gif.subarray(10)]), riff([tag("VP8L", vp8l(16384, 16384))])],
    UNSUPPORTED_JPEG: [sof(jpeg, (b, at) => { b[at + 4] = 12; }), sof(jpeg, (b, at) => { b[at + 1] = 0xc9; }), sof(jpeg, (b, at) => { b[at + 1] = 0xc3; }), sof(jpeg, (b, at) => { b[at + 9] = 4; })],
    CORRUPT_JPEG: [jpeg.subarray(0, jpeg.length - 40), jpeg.subarray(0, 300), withoutMarker(jpeg, 0xdb), withoutMarker(jpeg, 0xc4), withoutMarker(jpeg, 0xc0),
      Buffer.concat([jpeg.subarray(0, 2), jpeg.subarray(jpeg.indexOf(Buffer.from([0xff, 0xda])))]), sof(jpeg, (b, at) => { b[at + 7] = 0; b[at + 8] = 0; })],
    CORRUPT_GIF: [gif.subarray(0, gif.length - 30), gif.subarray(0, 20), Buffer.concat([gif.subarray(0, 13), Buffer.from([0x2c, 0, 0, 0, 0, 200, 0, 200, 0, 0, 8, 1, 0, 0])])],
    CORRUPT_WEBP: [webp.subarray(0, webp.length - 100), Buffer.concat([webp.subarray(0, 4), Buffer.from([0xff, 0xff, 0xff, 0x7f]), webp.subarray(8)]), riff([tag("JUNK", Buffer.alloc(4))]),
      riff([tag("VP8L", Buffer.concat([Buffer.from([0x2f]), Buffer.alloc(40, 0xff)]))])],
    UNSUPPORTED_WEBP: [fixture("webp-lossy.webp"), riff([tag("VP8X", Buffer.from([0x02, 0, 0, 0, 1, 0, 0, 1, 0, 0])), tag("ANIM", Buffer.alloc(6))])],
  };
  for (const [code, inputs] of Object.entries(cases)) {
    for (const [i, input] of inputs.entries()) {
      const c = ctx({ a: input });
      await refuses(converter.thumbnail(c, "a"), code);
      assert.equal(c.puts.length, 0, `${code} #${i} wrote output`);
    }
  }
  const python = pythonRun(Object.entries(cases).flatMap(([code, inputs]) => inputs.map((data, i) => ({ name: `${code}#${i}`, op: "thumbnail", data }))));
  for (const [code, inputs] of Object.entries(cases)) for (let i = 0; i < inputs.length; i++) assert.equal(python[`${code}#${i}`].refused, code, `Python ${code} #${i}`);
});

test("mutated and truncated JPEG, GIF and WebP files never crash the decoder: each is decoded or refused with a code, in bounded time", () => {
  let seed = 12345;
  const rand = (n) => { seed = (Math.imul(seed, 1103515245) + 12345) >>> 0; return seed % n; };
  const c = ctx({});
  const names = ["jpeg-37-420.jpg", "jpeg-37-prog420.jpg", "jpeg-37-restart.jpg", "jpeg-37-gray.jpg", "gif-basic.gif", "gif-interlaced.gif", "webp-37-alpha.webp", "webp-palette-13.webp", "webp-64-lossless.webp"];
  const started = Date.now();
  let decoded = 0, refused = 0;
  const mutated = [];
  for (const name of names) {
    const original = fixture(name);
    for (let n = 0; n < 150; n++) {
      const copy = Buffer.from(original);
      const kind = rand(3);
      if (kind === 0) for (let k = 0; k <= rand(4); k++) copy[rand(copy.length)] = rand(256);
      else if (kind === 1) copy[rand(copy.length)] ^= 1 << rand(8);
      const data = kind === 2 ? copy.subarray(0, rand(copy.length)) : copy;
      mutated.push({ name: `${name}#${n}`, data });
      try { decodeImage(data, c); decoded++; } catch (error) {
        assert.ok(error.appCode, `${name}#${n}: a non-business error escaped: ${error.stack}`);
        refused++;
      }
    }
  }
  assert.ok(Date.now() - started < 60_000, "decoding the mutated files took too long");
  assert.ok(decoded > 0 && refused > 0, `${decoded} decoded, ${refused} refused`);
  // The Python module reaches the same verdict (decoded to the same pixels, or the same refusal code) for every mutated file.
  const python = pythonRun(mutated.map((m) => ({ name: m.name, op: "image", data: m.data })));
  for (const m of mutated) {
    let node;
    try { const image = decodeImage(m.data, c); node = { sha: sha256(image.pixels), width: image.width, height: image.height }; } catch (error) { node = { refused: error.appCode }; }
    const py = python[m.name];
    if (node.refused) assert.equal(py.refused, node.refused, m.name);
    else assert.deepEqual([py.result.sha, py.result.width, py.result.height], [node.sha, node.width, node.height], m.name);
  }
});

test("a smooth 1024-pixel image fits the output limit once compressed, a limit that cannot be met is refused, and both modules agree", async () => {
  const w = 1000, h = 800;
  const smooth = png({ w, h, color: 2, filters: [1, 2], pixel: (x, y) => [(x >> 2) & 255, (y >> 2) & 255, ((x + y) >> 3) & 255] });
  const c = ctx({ a: smooth });
  const out = await converter.thumbnail(c, "a", { maxSide: 1024 });
  assert.deepEqual([out.width, out.height], [w, h]);
  assert.ok(out.bytes < 1024 * 1024 && out.bytes === c.puts[0].bytes.length, `compressed thumbnail is ${out.bytes} bytes`);
  assert.ok(out.bytes < (w * h * 3) / 4, "real compression, not stored blocks");
  assert.equal(sha256(pixelsOfPut(c)), sha256(decodePng(smooth, c).pixels), "the compressed thumbnail decodes to the source pixels");
  // the same on a small limit in both languages (decoded pixels equal, the same refusal)
  const small = createConverter({ source: "uploads", output: "thumbs", limits: { maxOutputBytes: 6000 } });
  const photo = png({ w: 120, h: 90, color: 2, pixel: (x, y) => [(x * 2) & 255, (y * 3) & 255, ((x + y) * 5) & 255] });
  let lcg = 99; const next = () => { lcg = (Math.imul(lcg, 1664525) + 1013904223) >>> 0; return lcg >>> 24; };
  const rough = png({ w: 120, h: 90, color: 2, pixel: () => [next(), next(), next()] });
  const python = pythonRun([{ name: "photo", op: "thumbnail", maxSide: 1024, data: photo }, { name: "rough", op: "thumbnail", maxSide: 1024, data: rough }], { max_output_bytes: 6000 });
  const p = ctx({ a: photo });
  await small.thumbnail(p, "a", { maxSide: 1024 });
  assert.equal(sha256(pixelsOfBase64(python.photo.put[0])), sha256(pixelsOfPut(p)));
  await refuses(small.thumbnail(ctx({ a: rough }), "a", { maxSide: 1024 }), "OUTPUT_TOO_LARGE");
  assert.equal(python.rough.refused, "OUTPUT_TOO_LARGE");
});

test("PDF: page count and text of every fixture, in Node and in Python", async () => {
  const python = pythonRun(pdfFixtures.flatMap(([name]) => [{ name: name + "#text", op: "pdfText", data: fixture(name) }, { name: name + "#info", op: "pdfInfo", data: fixture(name) }]));
  for (const [name, want] of pdfFixtures) {
    const c = ctx({ a: fixture(name) });
    assert.deepEqual(await converter.pdfInfo(c, "a"), { pages: want.pages }, name);
    const result = await converter.extractPdfText(c, "a");
    assert.equal(textOf(c), want.text, name);
    assert.deepEqual([result.pages, result.extractedPages, result.truncated, result.chars, result.bytes], [want.pages, want.pages, false, [...want.text].length, Buffer.byteLength(want.text)], name);
    assert.deepEqual(c.puts.map((p) => [p.bucket, p.name, p.mediaType, p.key]), [["thumbs", "extracted.txt", "text/plain", "pdf-text-v1"]], name);
    assert.equal(python[name + "#info"].result.pages, want.pages, `Python page count of ${name}`);
    assert.equal(Buffer.from(python[name + "#text"].put[0], "base64").toString("utf8"), want.text, `Python text of ${name}`);
    const { fileId: _a, ...nodeResult } = result;
    const { fileId: _b, ...pythonResult } = python[name + "#text"].result;
    assert.deepEqual(pythonResult, nodeResult, name);
  }
});

test("PDF: hostile files are refused or bounded, never trusted", async () => {
  const bomb = ctx({ a: fixture("pdf-bomb.pdf") });
  assert.equal((await converter.pdfInfo(bomb, "a")).pages, 1, "page count does not inflate content streams");
  await refuses(converter.extractPdfText(bomb, "a"), "PDF_TOO_LARGE");
  assert.equal(bomb.puts.length, 0);
  const cases = [
    ["UNSUPPORTED_PDF", fixture("pdf-encrypted.pdf")], ["CORRUPT_PDF", fixture("pdf-truncated.pdf")], ["NOT_A_PDF", Buffer.from("just some text, no pdf header here ................")],
    ["CORRUPT_PDF", Buffer.from("%PDF-1.4\nhello world, no objects at all\n%%EOF\n")],
    ["PDF_TOO_LARGE", Buffer.from("%PDF-1.4\n" + "1 0 obj ".repeat(100_001))],
    ["CORRUPT_PDF", Buffer.from("%PDF-1.4\n1 0 obj\n<< /Type /Catalog /Pages [[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[ >>\nendobj\ntrailer\n<< /Root 1 0 R >>\n")],
    ["PDF_TOO_LARGE", (() => {
      const kids = Array.from({ length: 6000 }, (_, i) => `${i + 10} 0 R`).join(" ");
      const pages = Array.from({ length: 6000 }, (_, i) => `${i + 10} 0 obj\n<< /Type /Page /Parent 2 0 R >>\nendobj\n`).join("");
      return Buffer.from(`%PDF-1.4\n1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n2 0 obj\n<< /Type /Pages /Kids [${kids}] /Count 6000 >>\nendobj\n${pages}trailer\n<< /Root 1 0 R >>\n`);
    })()],
  ];
  const python = pythonRun(cases.map(([, data], i) => ({ name: `case${i}`, op: "pdfInfo", data })).concat([{ name: "bomb", op: "pdfText", data: fixture("pdf-bomb.pdf") }]));
  for (const [i, [code, data]] of cases.entries()) {
    await refuses(converter.pdfInfo(ctx({ a: data }), "a"), code);
    assert.equal(python[`case${i}`].refused, code, `Python case ${i}`);
  }
  assert.equal(python.bomb.refused, "PDF_TOO_LARGE");
  // a /Count that lies and a cyclic page tree do not matter: the tree is walked once and counted
  assert.deepEqual(await converter.pdfInfo(ctx({ a: fixture("pdf-loop.pdf") }), "a"), { pages: 1 });
  // options and limits
  const text = ctx({ a: fixture("pdf-text.pdf") });
  const first = await converter.extractPdfText(text, "a", { maxPages: 1 });
  assert.deepEqual([first.extractedPages, first.pages, first.truncated], [1, 2, true]);
  assert.equal(textOf(text), "Hello PDF world\nSecond line with (parens) and caf\u00e9");
  await refuses(converter.extractPdfText(text, "a", { maxPages: 0 }), "BAD_OPTION");
  const tiny = createConverter({ source: "uploads", output: "thumbs", limits: { maxPdfTextChars: 20 } });
  const cut = ctx({ a: fixture("pdf-text.pdf") });
  const r = await tiny.extractPdfText(cut, "a");
  assert.deepEqual([r.truncated, r.chars], [true, 20]);
  assert.equal(textOf(cut), "Hello PDF world\nSeco");
  assert.equal(pythonRun([{ name: "t", op: "pdfText", data: fixture("pdf-text.pdf") }], { max_pdf_text_chars: 20 }).t.result.truncated, true);
  assert.equal(pythonRun([{ name: "t", op: "pdfText", maxPages: 1, data: fixture("pdf-text.pdf") }]).t.result.truncated, true);
});
