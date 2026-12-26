// AIP convert module (RT-06): PNG thumbnails, text normalisation and CSV summaries as bounded managed-job helpers.
//
// Copy this file into the worker directory (for example `lib/`) and call it from a job:
//
//   import { createConverter } from "./lib/aip-convert.mjs";
//   const convert = createConverter({ source: "uploads", output: "thumbnails" });
//   export async function thumbnail(input, ctx) { return convert.thumbnail(ctx, input.fileId, { maxSide: 128 }); }
//
// The job declares `access files.uploads, files.thumbnails`; the module reads and writes only through `ctx.files`, so the
// owner scoping, quota, file policy and effect journal of managed files apply unchanged. It never touches the filesystem or
// the network, so a worker sandbox that denies both costs it nothing. Dependency free (node:zlib only). Same contract and
// the same output bytes as aip_convert.py.
//
// Bounds (all refusals are `ctx.reject`, a business failure with an appCode, never a crash): input size, pixel count and
// the exact inflated size derived from the header are checked BEFORE any large allocation, so a 2 KiB file that claims
// 40000x40000 pixels or inflates to gigabytes is refused after reading its header. Supported: non-interlaced 8-bit PNG,
// colour types gray, RGB, palette, gray+alpha and RGBA, all five scanline filters. Interlaced and 16-bit images are refused
// as UNSUPPORTED_PNG. Output is a fresh RGB or RGBA PNG: ancillary chunks (text, EXIF-like metadata, ICC) are dropped.
import zlib from "node:zlib";

export const MODULE_ABI = "aip-convert/1";
const SIGNATURE = Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]);
const CHANNELS = { 0: 1, 2: 3, 3: 1, 4: 2, 6: 4 };
export const DEFAULT_LIMITS = Object.freeze({
  maxInputBytes: 1024 * 1024,
  maxPixels: 1_000_000,
  maxSide: 1024,
  maxChunks: 1000,
  maxCsvRows: 100_000,
  maxCsvFieldChars: 65_536,
  maxTextBytes: 1024 * 1024,
});

const CRC = new Uint32Array(256).map((_, n) => {
  let c = n;
  for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  return c >>> 0;
});
function crc32(buffer) {
  let c = 0xffffffff;
  for (const b of buffer) c = CRC[(c ^ b) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}
/** A zlib stream of stored (uncompressed) deflate blocks. zlib builds (Node's bundled fork, CPython's system zlib) pick different
 * matches for the same input, so compressing would break the byte parity with the Python module; stored blocks are the same everywhere. */
function zlibStored(data) {
  const parts = [Buffer.from([0x78, 0x01])];
  let offset = 0;
  for (;;) {
    const block = data.subarray(offset, offset + 65535);
    offset += block.length;
    const final = offset >= data.length;
    const header = Buffer.alloc(5);
    header[0] = final ? 1 : 0;
    header.writeUInt16LE(block.length, 1);
    header.writeUInt16LE(block.length ^ 0xffff, 3);
    parts.push(header, block);
    if (final) break;
  }
  let a = 1, b = 0;
  for (const byte of data) { a = (a + byte) % 65521; b = (b + a) % 65521; }
  const adler = Buffer.alloc(4);
  adler.writeUInt32BE(((b << 16) | a) >>> 0);
  parts.push(adler);
  return Buffer.concat(parts);
}

function chunk(type, data) {
  const head = Buffer.alloc(4);
  head.writeUInt32BE(data.length);
  const body = Buffer.concat([Buffer.from(type, "ascii"), data]);
  const tail = Buffer.alloc(4);
  tail.writeUInt32BE(crc32(body));
  return Buffer.concat([head, body, tail]);
}

function paeth(a, b, c) {
  const p = a + b - c, pa = Math.abs(p - a), pb = Math.abs(p - b), pc = Math.abs(p - c);
  return pa <= pb && pa <= pc ? a : pb <= pc ? b : c;
}

/** Decodes to 8-bit RGBA (`pixels`, 4 bytes each) and reports whether the source had an alpha channel. */
export function decodePng(bytes, ctx, limits = DEFAULT_LIMITS) {
  if (bytes.length > limits.maxInputBytes) throw ctx.reject("INPUT_TOO_LARGE", "input is larger than the converter accepts");
  if (bytes.length < 33 || !bytes.subarray(0, 8).equals(SIGNATURE)) throw ctx.reject("NOT_A_PNG", "not a PNG");
  let offset = 8, header = null, palette = null, ended = false, count = 0;
  const parts = [];
  while (offset + 12 <= bytes.length && !ended) {
    if (++count > limits.maxChunks) throw ctx.reject("CORRUPT_PNG", "too many chunks");
    const length = bytes.readUInt32BE(offset);
    if (length > bytes.length - offset - 12) throw ctx.reject("CORRUPT_PNG", "chunk exceeds the file");
    const type = bytes.toString("latin1", offset + 4, offset + 8);
    const body = bytes.subarray(offset + 8, offset + 8 + length);
    if (bytes.readUInt32BE(offset + 8 + length) !== crc32(bytes.subarray(offset + 4, offset + 8 + length))) throw ctx.reject("CORRUPT_PNG", "chunk checksum");
    if (type === "IHDR") {
      if (header || length !== 13 || count !== 1) throw ctx.reject("CORRUPT_PNG", "header");
      header = { width: body.readUInt32BE(0), height: body.readUInt32BE(4), depth: body[8], color: body[9], interlace: body[12], compression: body[10], filter: body[11] };
    } else if (!header) {
      throw ctx.reject("CORRUPT_PNG", "IHDR must come first");
    } else if (type === "PLTE") {
      if (length === 0 || length % 3 !== 0 || length > 768) throw ctx.reject("CORRUPT_PNG", "palette");
      palette = body;
    } else if (type === "IDAT") {
      parts.push(body);
    } else if (type === "IEND") {
      ended = true;
    } else if ((type.charCodeAt(0) & 0x20) === 0) {
      throw ctx.reject("UNSUPPORTED_PNG", "unknown critical chunk");
    }
    offset += 12 + length;
  }
  if (!header || !ended || parts.length === 0) throw ctx.reject("CORRUPT_PNG", "incomplete PNG");
  if (!(header.color in CHANNELS) || header.depth !== 8 || header.interlace !== 0 || header.compression !== 0 || header.filter !== 0) {
    throw ctx.reject("UNSUPPORTED_PNG", "only non-interlaced 8-bit PNG is supported");
  }
  if (header.color === 3 && !palette) throw ctx.reject("CORRUPT_PNG", "missing palette");
  const { width, height } = header;
  if (width === 0 || height === 0 || width > 0x7fffffff || height > 0x7fffffff || width * height > limits.maxPixels) {
    throw ctx.reject("IMAGE_TOO_LARGE", "pixel limit");
  }
  const channels = CHANNELS[header.color], stride = width * channels, expected = height * (stride + 1);
  let raw;
  try {
    raw = zlib.inflateSync(Buffer.concat(parts), { maxOutputLength: expected + 1 });
  } catch {
    throw ctx.reject("CORRUPT_PNG", "image data does not inflate to the size its header declares");
  }
  if (raw.length !== expected) throw ctx.reject("CORRUPT_PNG", "image data length");
  const rows = Buffer.alloc(stride * height);
  for (let y = 0; y < height; y++) {
    const filter = raw[y * (stride + 1)];
    const line = raw.subarray(y * (stride + 1) + 1, (y + 1) * (stride + 1));
    const out = rows.subarray(y * stride, (y + 1) * stride);
    const prior = y > 0 ? rows.subarray((y - 1) * stride, y * stride) : null;
    if (filter > 4) throw ctx.reject("CORRUPT_PNG", "scanline filter");
    for (let i = 0; i < stride; i++) {
      const left = i >= channels ? out[i - channels] : 0, up = prior ? prior[i] : 0, upLeft = prior && i >= channels ? prior[i - channels] : 0;
      const predictor = filter === 0 ? 0 : filter === 1 ? left : filter === 2 ? up : filter === 3 ? (left + up) >> 1 : paeth(left, up, upLeft);
      out[i] = (line[i] + predictor) & 0xff;
    }
  }
  const pixels = Buffer.alloc(width * height * 4);
  for (let p = 0; p < width * height; p++) {
    const s = p * channels, d = p * 4;
    if (header.color === 0) pixels.fill(rows[s], d, d + 3), (pixels[d + 3] = 255);
    else if (header.color === 2) (pixels[d] = rows[s]), (pixels[d + 1] = rows[s + 1]), (pixels[d + 2] = rows[s + 2]), (pixels[d + 3] = 255);
    else if (header.color === 3) {
      const index = rows[s];
      if (index * 3 + 2 >= palette.length) throw ctx.reject("CORRUPT_PNG", "palette index");
      (pixels[d] = palette[index * 3]), (pixels[d + 1] = palette[index * 3 + 1]), (pixels[d + 2] = palette[index * 3 + 2]), (pixels[d + 3] = 255);
    } else if (header.color === 4) pixels.fill(rows[s], d, d + 3), (pixels[d + 3] = rows[s + 1]);
    else rows.copy(pixels, d, s, s + 4);
  }
  return { width, height, pixels, alpha: header.color === 4 || header.color === 6 };
}

export function encodePng(width, height, pixels, alpha) {
  const channels = alpha ? 4 : 3;
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8;
  ihdr[9] = alpha ? 6 : 2;
  const scan = Buffer.alloc((width * channels + 1) * height);
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) for (let c = 0; c < channels; c++) scan[y * (width * channels + 1) + 1 + x * channels + c] = pixels[(y * width + x) * 4 + c];
  }
  return Buffer.concat([SIGNATURE, chunk("IHDR", ihdr), chunk("IDAT", zlibStored(scan)), chunk("IEND", Buffer.alloc(0))]);
}

/** Box filter to fit `maxSide`. Integer arithmetic with round-half-up so the Python module yields identical bytes. */
export function resize(image, maxSide) {
  const { width, height, pixels } = image;
  const longest = Math.max(width, height);
  const targetW = longest <= maxSide ? width : Math.max(1, Math.floor((width * maxSide) / longest));
  const targetH = longest <= maxSide ? height : Math.max(1, Math.floor((height * maxSide) / longest));
  const out = Buffer.alloc(targetW * targetH * 4);
  for (let ty = 0; ty < targetH; ty++) {
    const y0 = Math.floor((ty * height) / targetH), y1 = Math.max(y0 + 1, Math.floor(((ty + 1) * height) / targetH));
    for (let tx = 0; tx < targetW; tx++) {
      const x0 = Math.floor((tx * width) / targetW), x1 = Math.max(x0 + 1, Math.floor(((tx + 1) * width) / targetW));
      const sums = [0, 0, 0, 0], n = (y1 - y0) * (x1 - x0);
      for (let y = y0; y < y1; y++) for (let x = x0; x < x1; x++) for (let c = 0; c < 4; c++) sums[c] += pixels[(y * width + x) * 4 + c];
      for (let c = 0; c < 4; c++) out[(ty * targetW + tx) * 4 + c] = Math.floor((sums[c] + (n >> 1)) / n);
    }
  }
  return { width: targetW, height: targetH, pixels: out };
}

function parseCsv(text, ctx, limits) {
  const rows = [];
  let row = [], field = "", quoted = false, afterQuote = false, any = false;
  const endField = () => { row.push(field); field = ""; afterQuote = false; };
  const endRow = () => {
    endField();
    if (!(row.length === 1 && row[0] === "" && !any)) rows.push(row);
    if (rows.length > limits.maxCsvRows + 1) throw ctx.reject("INPUT_TOO_LARGE", "too many rows");
    row = []; any = false;
  };
  for (let i = 0; i < text.length; i++) {
    const ch = text[i];
    if (field.length > limits.maxCsvFieldChars) throw ctx.reject("INPUT_TOO_LARGE", "field too long");
    if (quoted) {
      if (ch === '"') { if (text[i + 1] === '"') { field += '"'; i++; } else { quoted = false; afterQuote = true; } }
      else field += ch;
    } else if (ch === '"') {
      if (field !== "" || afterQuote) throw ctx.reject("MALFORMED_CSV", "quote inside an unquoted field");
      quoted = true; any = true;
    } else if (ch === ",") { endField(); any = true; }
    else if (ch === "\n" || ch === "\r") { if (ch === "\r" && text[i + 1] === "\n") i++; endRow(); }
    else if (afterQuote) throw ctx.reject("MALFORMED_CSV", "text after a closing quote");
    else { field += ch; any = true; }
  }
  if (quoted) throw ctx.reject("MALFORMED_CSV", "unbalanced quote");
  if (field !== "" || row.length > 0 || any) endRow();
  return rows;
}

function decodeUtf8(bytes, ctx, limits) {
  if (bytes.length > limits.maxTextBytes) throw ctx.reject("INPUT_TOO_LARGE", "input is larger than the converter accepts");
  try {
    return new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes).replace(/^\ufeff/, "");
  } catch {
    throw ctx.reject("NOT_UTF8_TEXT", "not UTF-8 text");
  }
}

export function createConverter({ source = "uploads", output = "converted", limits = {} } = {}) {
  const bound = { ...DEFAULT_LIMITS, ...limits };
  for (const value of Object.values(bound)) if (!Number.isInteger(value) || value <= 0) throw new Error("converter limits must be positive integers");
  const read = async (ctx, fileId) => Buffer.from((await ctx.files.get(source, fileId)).base64, "base64");
  const store = async (ctx, name, mediaType, bytes, key) => ctx.files.put(output, { name, mediaType, base64: Buffer.from(bytes).toString("base64") }, key);
  return Object.freeze({
    async thumbnail(ctx, fileId, { maxSide = 128, name = "thumb.png", key = "thumb-v1" } = {}) {
      if (!Number.isInteger(maxSide) || maxSide < 1 || maxSide > bound.maxSide) throw ctx.reject("BAD_OPTION", "maxSide is out of range");
      const image = decodePng(await read(ctx, fileId), ctx, bound);
      const small = resize(image, maxSide);
      const png = encodePng(small.width, small.height, small.pixels, image.alpha);
      const file = await store(ctx, name, "image/png", png, key);
      return { fileId: file.id, width: small.width, height: small.height, sourceWidth: image.width, sourceHeight: image.height, bytes: png.length };
    },
    async normalizeText(ctx, fileId, { name = "normalized.txt", key = "text-v1" } = {}) {
      const text = decodeUtf8(await read(ctx, fileId), ctx, bound).replace(/\r\n?/g, "\n");
      if (/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f]/.test(text)) throw ctx.reject("NOT_UTF8_TEXT", "control characters");
      const bytes = Buffer.from(text, "utf8");
      const file = await store(ctx, name, "text/plain", bytes, key);
      return { fileId: file.id, bytes: bytes.length, lines: text === "" ? 0 : text.split("\n").length - (text.endsWith("\n") ? 1 : 0) };
    },
    async summarizeCsv(ctx, fileId, { sumColumn = null } = {}) {
      const rows = parseCsv(decodeUtf8(await read(ctx, fileId), ctx, bound), ctx, bound);
      if (rows.length === 0) throw ctx.reject("MALFORMED_CSV", "empty file");
      const columns = rows[0].length;
      if (rows.some((row) => row.length !== columns)) throw ctx.reject("MALFORMED_CSV", "ragged row");
      if (sumColumn !== null && !(Number.isInteger(sumColumn) && sumColumn >= 0 && sumColumn < columns)) throw ctx.reject("BAD_OPTION", "sumColumn is out of range");
      let total = 0;
      if (sumColumn !== null) for (const row of rows.slice(1)) { if (/^-?\d{1,15}$/.test(row[sumColumn])) total += Number(row[sumColumn]); }
      return { rows: rows.length - 1, columns, total };
    },
  });
}
