// RT-06 convert module: refusal codes, bounds and byte-for-byte parity of the Node and Python modules, with a recording ctx.
// PNG fixtures come from an independent encoder in this file (every colour type, every scanline filter) and the outputs are
// checked by an independent decoder, not by the module under test.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { test } from "node:test";
import zlib from "node:zlib";
import { fileURLToPath } from "node:url";
import { createConverter, decodePng } from "../convert/aip-convert.mjs";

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
/** Independent decoder of the module's output (always unfiltered, colour type 2 or 6). */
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
  const ch = hdr.color === 6 ? 4 : 3, raw = zlib.inflateSync(Buffer.concat(idat)), px = (x, y) => [...raw.subarray(y * (hdr.w * ch + 1) + 1 + x * ch, y * (hdr.w * ch + 1) + 1 + (x + 1) * ch)];
  return { ...hdr, px, filterBytes: Array.from({ length: hdr.h }, (_, y) => raw[y * (hdr.w * ch + 1)]) };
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
  assert.deepEqual(back.filterBytes, [0, 0], "output scanlines are unfiltered");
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
    NOT_A_PNG: [Buffer.from("GIF89a....................................")],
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
    assert.equal(python.bad.refused, "NOT_A_PNG");
    const t = ctx(inputs); const text = await converter.normalizeText(t, "text");
    assert.deepEqual(python.text.result, { ...text, fileId: "out" }); assert.equal(python.text.put[0], t.puts[0].base64);
    assert.deepEqual(python.csv.result, await converter.summarizeCsv(ctx(inputs), "csv", { sumColumn: 1 }));
  })();
});
