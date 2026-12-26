// AIP convert module (RT-06): image thumbnails (PNG, JPEG, GIF, WebP lossless), PDF page count and text extraction, text
// normalisation and CSV summaries as bounded managed-job helpers.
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
// the same decoded pixels / extracted text as aip_convert.py.
//
// Bounds (all refusals are `ctx.reject`, a business failure with an appCode, never a crash): the input size, the pixel count
// and every size derived from a header are checked BEFORE any large allocation, so a 2 KiB file that claims 40000x40000
// pixels or inflates to gigabytes is refused after reading its header. Every decoder reads at most the input bytes it was
// given and every loop is bounded by the declared (and already limited) image size or by the input length, so the work is
// bounded by the limits; CPU, memory and wall time of the process are the worker sandbox's (resource_limits, job deadline).
//
// Image input: PNG (non-interlaced 8-bit, all colour types and filters), JPEG (baseline, extended sequential and progressive
// Huffman, 8-bit gray and YCbCr/RGB, restart markers; CMYK, arithmetic, lossless and 12-bit are refused), GIF (the first
// frame, transparency, interlace) and WebP lossless (VP8L, also inside a VP8X container). WebP lossy (VP8), animated WebP and
// other formats are refused as UNSUPPORTED_*. The JPEG decoder follows libjpeg's integer IDCT, "fancy" upsampling and colour
// conversion, so its pixels equal libjpeg's. Output is a fresh RGB or RGBA PNG, deflate-compressed (adaptive None/Sub/Up
// filters), so ancillary chunks and EXIF/ICC/XMP metadata are dropped and the result stays under the managed-file limit.
// PDF: page count and text (see the section below); not rendering.
import zlib from "node:zlib";

export const MODULE_ABI = "aip-convert/2";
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
  maxOutputBytes: 1024 * 1024,
  maxPdfObjects: 100_000,
  maxPdfPages: 5000,
  maxPdfStreamBytes: 8 * 1024 * 1024,
  maxPdfInflatedBytes: 32 * 1024 * 1024,
  maxPdfTextChars: 1_000_000,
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

function tooLarge(bytes, ctx, limits) {
  if (bytes.length > limits.maxInputBytes) throw ctx.reject("INPUT_TOO_LARGE", "input is larger than the converter accepts");
}

/** Decodes to 8-bit RGBA (`pixels`, 4 bytes each) and reports whether the source had an alpha channel. */
export function decodePng(bytes, ctx, limits = DEFAULT_LIMITS) {
  tooLarge(bytes, ctx, limits);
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

/** Fresh RGB or RGBA PNG. Each scanline uses the filter (None, Sub or Up) with the smallest sum of absolute signed residuals (ties
 * to the lower number) and the data is deflated at level 6. The compressed bytes differ between zlib builds (Node's and CPython's);
 * the decoded pixels do not, and that is what the two modules specify. */
export function encodePng(width, height, pixels, alpha) {
  const channels = alpha ? 4 : 3, stride = width * channels;
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8;
  ihdr[9] = alpha ? 6 : 2;
  const scan = Buffer.alloc((stride + 1) * height);
  let prior = Buffer.alloc(stride), row = Buffer.alloc(stride);
  const sub = Buffer.alloc(stride), up = Buffer.alloc(stride);
  const cost = (line) => { let sum = 0; for (let i = 0; i < stride; i++) { const v = line[i]; sum += v < 128 ? v : 256 - v; } return sum; };
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) for (let c = 0; c < channels; c++) row[x * channels + c] = pixels[(y * width + x) * 4 + c];
    for (let i = 0; i < stride; i++) {
      sub[i] = (row[i] - (i >= channels ? row[i - channels] : 0)) & 0xff;
      up[i] = (row[i] - prior[i]) & 0xff;
    }
    const costs = [cost(row), cost(sub), cost(up)];
    const best = costs[1] < costs[0] && costs[1] <= costs[2] ? 1 : costs[2] < costs[0] && costs[2] < costs[1] ? 2 : 0;
    scan[y * (stride + 1)] = best;
    (best === 0 ? row : best === 1 ? sub : up).copy(scan, y * (stride + 1) + 1);
    [prior, row] = [row, prior];
  }
  return Buffer.concat([SIGNATURE, chunk("IHDR", ihdr), chunk("IDAT", zlib.deflateSync(scan, { level: 6 })), chunk("IEND", Buffer.alloc(0))]);
}

/** Box filter to fit `maxSide`. Integer arithmetic with round-half-up so the Python module yields identical pixels. */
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

// ---------------------------------------------------------------------------------------------------------------------
// GIF: the first frame, composited on a transparent logical screen. Transparent index -> alpha 0, interlace supported.
// ---------------------------------------------------------------------------------------------------------------------
export function decodeGif(bytes, ctx, limits = DEFAULT_LIMITS) {
  tooLarge(bytes, ctx, limits);
  const bad = (why) => ctx.reject("CORRUPT_GIF", why);
  const head = bytes.toString("latin1", 0, 6);
  if (bytes.length < 14 || (head !== "GIF87a" && head !== "GIF89a")) throw ctx.reject("NOT_AN_IMAGE", "not a GIF");
  const screenW = bytes.readUInt16LE(6), screenH = bytes.readUInt16LE(8), flags = bytes[10];
  if (screenW === 0 || screenH === 0 || screenW * screenH > limits.maxPixels) throw ctx.reject("IMAGE_TOO_LARGE", "pixel limit");
  let pos = 13, globalPalette = null;
  if (flags & 0x80) {
    const size = 3 << ((flags & 7) + 1);
    if (pos + size > bytes.length) throw bad("truncated palette");
    globalPalette = bytes.subarray(pos, pos + size);
    pos += size;
  }
  let transparent = -1, blocks = 0;
  const subBlocks = () => {
    const parts = [];
    for (;;) {
      if (pos >= bytes.length) throw bad("truncated data");
      const size = bytes[pos++];
      if (size === 0) return Buffer.concat(parts);
      if (pos + size > bytes.length) throw bad("truncated data");
      parts.push(bytes.subarray(pos, pos + size));
      pos += size;
    }
  };
  for (;;) {
    if (++blocks > limits.maxChunks) throw bad("too many blocks");
    if (pos >= bytes.length) throw bad("no image");
    const block = bytes[pos++];
    if (block === 0x21) {
      const label = bytes[pos++];
      const data = subBlocks();
      if (label === 0xf9 && data.length >= 4 && (data[0] & 1)) transparent = data[3];
    } else if (block === 0x2c) {
      if (pos + 9 > bytes.length) throw bad("truncated image descriptor");
      const left = bytes.readUInt16LE(pos), top = bytes.readUInt16LE(pos + 2), w = bytes.readUInt16LE(pos + 4), h = bytes.readUInt16LE(pos + 6), packed = bytes[pos + 8];
      pos += 9;
      if (w === 0 || h === 0 || left + w > screenW || top + h > screenH) throw bad("frame outside the screen");
      let palette = globalPalette;
      if (packed & 0x80) {
        const size = 3 << ((packed & 7) + 1);
        if (pos + size > bytes.length) throw bad("truncated palette");
        palette = bytes.subarray(pos, pos + size);
        pos += size;
      }
      if (!palette) throw bad("no palette");
      const minCode = bytes[pos++];
      if (!(minCode >= 2 && minCode <= 8)) throw bad("LZW code size");
      const data = subBlocks();
      const total = w * h, index = new Uint8Array(total);
      const clear = 1 << minCode, eoi = clear + 1;
      const prefix = new Int16Array(4096), suffix = new Uint8Array(4096), stack = new Uint8Array(4098);
      let codeSize = minCode + 1, next = eoi + 1, prev = -1, first = 0, op = 0, bitBuf = 0, bitCount = 0, at = 0;
      while (op < total) {
        while (bitCount < codeSize) {
          if (at >= data.length) throw bad("truncated image data");
          bitBuf |= data[at++] << bitCount;
          bitCount += 8;
        }
        const code = bitBuf & ((1 << codeSize) - 1);
        bitBuf >>>= codeSize;
        bitCount -= codeSize;
        if (code === clear) { codeSize = minCode + 1; next = eoi + 1; prev = -1; continue; }
        if (code === eoi) break;
        if (prev === -1) {
          if (code >= clear) throw bad("first code after a clear must be a literal");
          index[op++] = code; prev = code; first = code;
          continue;
        }
        let sp = 0, c;
        if (code < next) c = code;
        else if (code === next) { stack[sp++] = first; c = prev; }
        else throw bad("LZW code out of range");
        while (c >= clear) { stack[sp++] = suffix[c]; c = prefix[c]; }
        stack[sp++] = c;
        first = c;
        while (sp > 0 && op < total) index[op++] = stack[--sp];
        if (next < 4096) {
          prefix[next] = prev; suffix[next] = first; next++;
          if (next === (1 << codeSize) && codeSize < 12) codeSize++;
        }
        prev = code;
      }
      if (op < total) throw bad("image data ends before the frame is complete");
      const pixels = Buffer.alloc(screenW * screenH * 4);
      const colors = palette.length / 3;
      // Interlaced rows come in four passes: every 8th row from 0, every 8th from 4, every 4th from 2, every 2nd from 1.
      const rowOrder = [];
      if (packed & 0x40) for (const [start, step] of [[0, 8], [4, 8], [2, 4], [1, 2]]) for (let y = start; y < h; y += step) rowOrder.push(y);
      let alpha = screenW * screenH !== total;
      for (let r = 0; r < h; r++) {
        const y = rowOrder.length ? rowOrder[r] : r;
        for (let x = 0; x < w; x++) {
          const value = index[r * w + x];
          const d = ((top + y) * screenW + left + x) * 4;
          if (value === transparent) { alpha = true; continue; }
          if (value >= colors) throw bad("palette index");
          pixels[d] = palette[value * 3]; pixels[d + 1] = palette[value * 3 + 1]; pixels[d + 2] = palette[value * 3 + 2]; pixels[d + 3] = 255;
        }
      }
      return { width: screenW, height: screenH, pixels, alpha };
    } else {
      throw bad("unexpected block");
    }
  }
}

// ---------------------------------------------------------------------------------------------------------------------
// JPEG: baseline, extended sequential and progressive Huffman, 8-bit, 1 or 3 components. The arithmetic is libjpeg's:
// jidctint (the default "islow" IDCT), fancy h2v1/h2v2/h1v2 upsampling with libjpeg's edge rules and its fixed-point YCbCr
// conversion, so the pixels are the ones `djpeg` writes.
// ---------------------------------------------------------------------------------------------------------------------
const ZIGZAG = [0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63];
const FIXQ = (x) => Math.floor(x * 65536 + 0.5);
const CR_R = Int32Array.from({ length: 256 }, (_, i) => Math.floor((FIXQ(1.402) * (i - 128) + 32768) / 65536));
const CB_B = Int32Array.from({ length: 256 }, (_, i) => Math.floor((FIXQ(1.772) * (i - 128) + 32768) / 65536));
const CR_G = Int32Array.from({ length: 256 }, (_, i) => -FIXQ(0.71414) * (i - 128));
const CB_G = Int32Array.from({ length: 256 }, (_, i) => -FIXQ(0.34414) * (i - 128) + 32768);
const STORE_LIMIT = 1 << 20;
const clamp8 = (v) => (v < 0 ? 0 : v > 255 ? 255 : v);
const descale = (x, n) => Math.floor((x + (1 << (n - 1))) / (1 << n));

/** libjpeg jidctint: dequantised natural-order block in, 8x8 samples (level shifted and clamped) out. */
function idct(block, quant, out, outOffset, outStride, ws) {
  for (let c = 0; c < 8; c++) {
    const q = (i) => Math.max(-32768, Math.min(32767, block[c + i * 8] * quant[c + i * 8]));
    const i1 = q(1), i2 = q(2), i3 = q(3), i4 = q(4), i5 = q(5), i6 = q(6), i7 = q(7), i0 = q(0);
    if (i1 === 0 && i2 === 0 && i3 === 0 && i4 === 0 && i5 === 0 && i6 === 0 && i7 === 0) {
      const dc = i0 * 4;
      for (let r = 0; r < 8; r++) ws[c + r * 8] = dc;
      continue;
    }
    let z1 = (i2 + i6) * 4433;
    const t2 = z1 + i6 * -15137, t3 = z1 + i2 * 6270;
    const t0 = (i0 + i4) * 8192, t1 = (i0 - i4) * 8192;
    const t10 = t0 + t3, t13 = t0 - t3, t11 = t1 + t2, t12 = t1 - t2;
    let a0 = i7, a1 = i5, a2 = i3, a3 = i1;
    z1 = a0 + a3; let z2 = a1 + a2, z3 = a0 + a2, z4 = a1 + a3;
    const z5 = (z3 + z4) * 9633;
    a0 *= 2446; a1 *= 16819; a2 *= 25172; a3 *= 12299;
    z1 *= -7373; z2 *= -20995; z3 *= -16069; z4 *= -3196;
    z3 += z5; z4 += z5;
    a0 += z1 + z3; a1 += z2 + z4; a2 += z2 + z3; a3 += z1 + z4;
    ws[c] = descale(t10 + a3, 11); ws[c + 56] = descale(t10 - a3, 11);
    ws[c + 8] = descale(t11 + a2, 11); ws[c + 48] = descale(t11 - a2, 11);
    ws[c + 16] = descale(t12 + a1, 11); ws[c + 40] = descale(t12 - a1, 11);
    ws[c + 24] = descale(t13 + a0, 11); ws[c + 32] = descale(t13 - a0, 11);
  }
  for (let r = 0; r < 8; r++) {
    const w = r * 8, o = outOffset + r * outStride;
    let z1 = (ws[w + 2] + ws[w + 6]) * 4433;
    const t2 = z1 + ws[w + 6] * -15137, t3 = z1 + ws[w + 2] * 6270;
    const t0 = (ws[w] + ws[w + 4]) * 8192, t1 = (ws[w] - ws[w + 4]) * 8192;
    const t10 = t0 + t3, t13 = t0 - t3, t11 = t1 + t2, t12 = t1 - t2;
    let a0 = ws[w + 7], a1 = ws[w + 5], a2 = ws[w + 3], a3 = ws[w + 1];
    z1 = a0 + a3; let z2 = a1 + a2, z3 = a0 + a2, z4 = a1 + a3;
    const z5 = (z3 + z4) * 9633;
    a0 *= 2446; a1 *= 16819; a2 *= 25172; a3 *= 12299;
    z1 *= -7373; z2 *= -20995; z3 *= -16069; z4 *= -3196;
    z3 += z5; z4 += z5;
    a0 += z1 + z3; a1 += z2 + z4; a2 += z2 + z3; a3 += z1 + z4;
    out[o] = clamp8(descale(t10 + a3, 18) + 128); out[o + 7] = clamp8(descale(t10 - a3, 18) + 128);
    out[o + 1] = clamp8(descale(t11 + a2, 18) + 128); out[o + 6] = clamp8(descale(t11 - a2, 18) + 128);
    out[o + 2] = clamp8(descale(t12 + a1, 18) + 128); out[o + 5] = clamp8(descale(t12 - a1, 18) + 128);
    out[o + 3] = clamp8(descale(t13 + a0, 18) + 128); out[o + 4] = clamp8(descale(t13 - a0, 18) + 128);
  }
}

function huffmanTable(counts, symbols, bad) {
  const maxcode = new Int32Array(18).fill(-1), mincode = new Int32Array(17), valptr = new Int32Array(17);
  let code = 0, k = 0;
  for (let l = 1; l <= 16; l++) {
    valptr[l] = k; mincode[l] = code;
    code += counts[l - 1]; k += counts[l - 1];
    if (counts[l - 1] > 0) maxcode[l] = code - 1;
    if (code > 1 << l) throw bad("invalid Huffman table");
    code <<= 1;
  }
  return { maxcode, mincode, valptr, symbols };
}

export function decodeJpeg(bytes, ctx, limits = DEFAULT_LIMITS) {
  tooLarge(bytes, ctx, limits);
  const bad = (why) => ctx.reject("CORRUPT_JPEG", why);
  const unsupported = (why) => ctx.reject("UNSUPPORTED_JPEG", why);
  if (bytes.length < 4 || bytes[0] !== 0xff || bytes[1] !== 0xd8) throw ctx.reject("NOT_AN_IMAGE", "not a JPEG");
  const len = bytes.length;
  const quant = [null, null, null, null], dcTables = [null, null, null, null], acTables = [null, null, null, null];
  let frame = null, restartInterval = 0, adobe = -1, jfif = false, scans = 0, pos = 2, ended = false;
  while (pos < len && !ended) {
    if (bytes[pos] !== 0xff) throw bad("marker expected");
    while (pos < len && bytes[pos] === 0xff) pos++;
    const marker = bytes[pos++];
    if (marker === undefined || marker === 0) throw bad("bad marker");
    if (marker === 0xd9) { ended = true; break; }
    if ((marker >= 0xd0 && marker <= 0xd7) || marker === 0x01) continue;
    if (marker === 0xd8) throw bad("second SOI");
    if (pos + 2 > len) throw bad("truncated segment");
    const segLen = bytes.readUInt16BE(pos);
    if (segLen < 2 || pos + segLen > len) throw bad("truncated segment");
    const seg = bytes.subarray(pos + 2, pos + segLen);
    pos += segLen;
    if (marker === 0xdb) {
      let at = 0;
      while (at < seg.length) {
        const pq = seg[at] >> 4, tq = seg[at++] & 15;
        if (pq > 1 || tq > 3) throw bad("quantisation table");
        const size = pq ? 128 : 64;
        if (at + size > seg.length) throw bad("quantisation table");
        const table = new Int32Array(64);
        for (let i = 0; i < 64; i++) { table[ZIGZAG[i]] = pq ? seg.readUInt16BE(at + 2 * i) : seg[at + i]; }
        quant[tq] = table;
        at += size;
      }
    } else if (marker === 0xc4) {
      let at = 0;
      while (at < seg.length) {
        const tc = seg[at] >> 4, th = seg[at++] & 15;
        if (tc > 1 || th > 3 || at + 16 > seg.length) throw bad("Huffman table");
        const counts = Array.from(seg.subarray(at, at + 16));
        at += 16;
        const total = counts.reduce((a, b) => a + b, 0);
        if (total === 0 || total > 256 || at + total > seg.length) throw bad("Huffman table");
        const table = huffmanTable(counts, seg.subarray(at, at + total), bad);
        at += total;
        (tc ? acTables : dcTables)[th] = table;
      }
    } else if (marker === 0xdd) {
      if (seg.length !== 2) throw bad("restart interval");
      restartInterval = seg.readUInt16BE(0);
    } else if (marker === 0xe0) {
      if (seg.length >= 5 && seg.toString("latin1", 0, 5) === "JFIF\0") jfif = true;
    } else if (marker === 0xee) {
      if (seg.length >= 12 && seg.toString("latin1", 0, 5) === "Adobe") adobe = seg[11];
    } else if (marker === 0xc0 || marker === 0xc1 || marker === 0xc2) {
      if (frame) throw bad("second frame header");
      if (seg.length < 6) throw bad("frame header");
      if (seg[0] !== 8) throw unsupported("only 8-bit JPEG is supported");
      const height = seg.readUInt16BE(1), width = seg.readUInt16BE(3), count = seg[5];
      if (width === 0 || height === 0) throw bad("image size");
      if (count === 4) throw unsupported("CMYK JPEG is not supported");
      if (count !== 1 && count !== 3) throw unsupported("component count");
      if (seg.length !== 6 + 3 * count) throw bad("frame header");
      if (width * height > limits.maxPixels) throw ctx.reject("IMAGE_TOO_LARGE", "pixel limit");
      const components = [];
      for (let i = 0; i < count; i++) {
        const id = seg[6 + 3 * i], h = seg[7 + 3 * i] >> 4, v = seg[7 + 3 * i] & 15, tq = seg[8 + 3 * i];
        if (h < 1 || h > 4 || v < 1 || v > 4 || tq > 3 || components.some((c) => c.id === id)) throw bad("component");
        components.push({ id, h, v, tq, pred: 0 });
      }
      const hmax = Math.max(...components.map((c) => c.h)), vmax = Math.max(...components.map((c) => c.v));
      const mcusX = Math.ceil(width / (8 * hmax)), mcusY = Math.ceil(height / (8 * vmax));
      let samples = 0;
      for (const c of components) {
        if (hmax % c.h !== 0 || vmax % c.v !== 0) throw unsupported("sampling factors");
        c.width = Math.ceil((width * c.h) / hmax); c.height = Math.ceil((height * c.v) / vmax);
        c.blocksX = mcusX * c.h; c.blocksY = mcusY * c.v;
        samples += c.blocksX * c.blocksY * 64;
      }
      if (samples > 8 * limits.maxPixels + 100_000) throw ctx.reject("IMAGE_TOO_LARGE", "pixel limit");
      for (const c of components) c.coeffs = new Int32Array(c.blocksX * c.blocksY * 64);
      frame = { width, height, progressive: marker === 0xc2, components, hmax, vmax, mcusX, mcusY };
    } else if ((marker >= 0xc3 && marker <= 0xcf) && marker !== 0xc4 && marker !== 0xc8 && marker !== 0xcc) {
      throw unsupported("only Huffman-coded sequential and progressive JPEG is supported");
    } else if (marker === 0xda) {
      if (!frame) throw bad("scan before frame header");
      if (++scans > 32) throw bad("too many scans");
      pos = decodeScan(seg, pos);
    }
  }
  if (!ended || !frame || scans === 0) throw bad("incomplete JPEG");
  return reconstruct();

  function decodeScan(seg, start) {
    const ns = seg[0];
    if (!(ns >= 1 && ns <= frame.components.length) || seg.length !== 4 + 2 * ns) throw bad("scan header");
    const used = [];
    for (let i = 0; i < ns; i++) {
      const comp = frame.components.find((c) => c.id === seg[1 + 2 * i]);
      const td = seg[2 + 2 * i] >> 4, ta = seg[2 + 2 * i] & 15;
      if (!comp || used.includes(comp) || td > 3 || ta > 3) throw bad("scan component");
      used.push(comp);
      comp.td = td; comp.ta = ta;
    }
    const ss = seg[1 + 2 * ns], se = seg[2 + 2 * ns], ah = seg[3 + 2 * ns] >> 4, al = seg[3 + 2 * ns] & 15;
    const progressive = frame.progressive;
    if (!progressive) {
      if (ss !== 0 || se !== 63 || ah !== 0 || al !== 0) throw bad("sequential scan parameters");
    } else if (ss === 0) {
      if (se !== 0 || al > 13 || (ah !== 0 && ah !== al + 1)) throw bad("progressive DC scan parameters");
    } else if (ns !== 1 || ss > se || se > 63 || al > 13 || (ah !== 0 && ah !== al + 1)) {
      throw bad("progressive AC scan parameters");
    }
    if (ns > 1 && used.reduce((a, c) => a + c.h * c.v, 0) > 10) throw bad("too many blocks per MCU");
    const needDc = ss === 0 && ah === 0, needAc = ss > 0 || !progressive;
    for (const c of used) {
      if ((needDc && !dcTables[c.td]) || (needAc && !acTables[c.ta])) throw bad("missing Huffman table");
    }
    // ----- entropy-coded segment reader
    let at = start, bitBuf = 0, bitCount = 0, eobrun = 0;
    const readBit = () => {
      if (bitCount === 0) {
        if (at >= len) throw bad("truncated scan");
        let byte = bytes[at++];
        if (byte === 0xff) {
          const follow = bytes[at];
          if (follow === 0) at++;
          else throw bad("marker inside entropy-coded data");
        }
        bitBuf = byte; bitCount = 8;
      }
      bitCount--;
      return (bitBuf >> bitCount) & 1;
    };
    const receive = (n) => { let v = 0; for (let i = 0; i < n; i++) v = (v << 1) | readBit(); return v; };
    const extend = (v, n) => (v < 1 << (n - 1) ? v - (1 << n) + 1 : v);
    const st = (v) => (v < -STORE_LIMIT ? -STORE_LIMIT : v > STORE_LIMIT ? STORE_LIMIT : v);
    const decodeHuffman = (table) => {
      let code = 0;
      for (let l = 1; l <= 16; l++) {
        code = (code << 1) | readBit();
        if (table.maxcode[l] >= 0 && code <= table.maxcode[l] && code >= table.mincode[l]) return table.symbols[table.valptr[l] + code - table.mincode[l]];
      }
      throw bad("invalid Huffman code");
    };
    const natural = ZIGZAG;
    const p1 = 1 << al, m1 = -1 << al;
    const blockFn = (comp, offset) => {
      const block = comp.coeffs;
      if (!progressive) {
        const t = decodeHuffman(dcTables[comp.td]);
        if (t > 16) throw bad("DC category");
        comp.pred += t === 0 ? 0 : extend(receive(t), t);
        block[offset] = st(comp.pred);
        for (let k = 1; k < 64;) {
          const rs = decodeHuffman(acTables[comp.ta]), s = rs & 15, r = rs >> 4;
          if (s === 0) { if (r < 15) break; k += 16; continue; }
          k += r;
          if (k > 63) throw bad("coefficient index");
          block[offset + natural[k]] = st(extend(receive(s), s));
          k++;
        }
      } else if (ss === 0) {
        if (ah === 0) {
          const t = decodeHuffman(dcTables[comp.td]);
          if (t > 16) throw bad("DC category");
          comp.pred += t === 0 ? 0 : extend(receive(t), t);
          block[offset] = st(comp.pred * (1 << al));
        } else if (readBit()) block[offset] |= p1;
      } else if (ah === 0) {
        if (eobrun > 0) { eobrun--; return; }
        for (let k = ss; k <= se; k++) {
          const rs = decodeHuffman(acTables[comp.ta]), s = rs & 15, r = rs >> 4;
          if (s) {
            k += r;
            if (k > 63) throw bad("coefficient index");
            block[offset + natural[k]] = st(extend(receive(s), s) * (1 << al));
          } else if (r === 15) k += 15;
          else { eobrun = (1 << r) + (r ? receive(r) : 0) - 1; break; }
        }
      } else {
        let k = ss;
        if (eobrun === 0) {
          for (; k <= se; k++) {
            const rs = decodeHuffman(acTables[comp.ta]);
            let r = rs >> 4, s = rs & 15;
            if (s) {
              if (s !== 1) throw bad("refinement magnitude");
              s = readBit() ? p1 : m1;
            } else if (r !== 15) {
              eobrun = 1 << r;
              if (r) eobrun += receive(r);
              break;
            }
            for (; k <= se; k++) {
              const idx = offset + natural[k], value = block[idx];
              if (value !== 0) {
                if (readBit() && (value & p1) === 0) block[idx] = st(value + (value >= 0 ? p1 : m1));
              } else if (--r < 0) break;
            }
            if (s) {
              if (k > se) throw bad("coefficient index");
              block[offset + natural[k]] = s;
            }
          }
        }
        if (eobrun > 0) {
          for (; k <= se; k++) {
            const idx = offset + natural[k], value = block[idx];
            if (value !== 0 && readBit() && (value & p1) === 0) block[idx] = st(value + (value >= 0 ? p1 : m1));
          }
          eobrun--;
        }
      }
    };
    // ----- iterate blocks
    let units, mcuOf;
    if (ns === 1) {
      const c = used[0], perLine = Math.ceil(c.width / 8), perColumn = Math.ceil(c.height / 8);
      units = perLine * perColumn;
      mcuOf = (u) => blockFn(c, ((Math.floor(u / perLine)) * c.blocksX + (u % perLine)) * 64);
    } else {
      units = frame.mcusX * frame.mcusY;
      mcuOf = (u) => {
        const row = Math.floor(u / frame.mcusX), col = u % frame.mcusX;
        for (const c of used) for (let v = 0; v < c.v; v++) for (let h = 0; h < c.h; h++) blockFn(c, ((row * c.v + v) * c.blocksX + col * c.h + h) * 64);
      };
    }
    for (const c of frame.components) c.pred = 0;
    let restarts = 0;
    for (let u = 0; u < units; u++) {
      if (restartInterval && u > 0 && u % restartInterval === 0) {
        bitCount = 0; eobrun = 0;
        if (bytes[at] !== 0xff || bytes[at + 1] !== 0xd0 + (restarts & 7)) throw bad("restart marker expected");
        at += 2; restarts++;
        for (const c of frame.components) c.pred = 0;
      }
      mcuOf(u);
    }
    // the next marker follows the (byte aligned) entropy-coded data
    let next = at;
    while (next + 1 < len && !(bytes[next] === 0xff && bytes[next + 1] !== 0 && bytes[next + 1] !== 0xff && !(bytes[next + 1] >= 0xd0 && bytes[next + 1] <= 0xd7))) next++;
    if (next + 1 >= len) throw bad("missing end of image");
    return next;
  }

  function reconstruct() {
    const { width, height, components, hmax, vmax } = frame;
    const planes = components.map((c) => {
      const table = quant[c.tq];
      if (!table) throw bad("missing quantisation table");
      const stride = c.blocksX * 8, plane = new Uint8Array(stride * c.blocksY * 8), ws = new Float64Array(64);
      for (let by = 0; by < c.blocksY; by++) for (let bx = 0; bx < c.blocksX; bx++) {
        idct(c.coeffs.subarray((by * c.blocksX + bx) * 64, (by * c.blocksX + bx + 1) * 64), table, plane, by * 8 * stride + bx * 8, stride, ws);
      }
      return upsample(plane, stride, c);
    });
    const pixels = Buffer.alloc(width * height * 4);
    const rgbModel = components.length === 3 && (adobe === 0 || (adobe < 0 && !jfif && components.map((c) => c.id).join() === "82,71,66"));
    for (let i = 0, n = width * height; i < n; i++) {
      const d = i * 4;
      if (components.length === 1) { pixels[d] = pixels[d + 1] = pixels[d + 2] = planes[0][i]; }
      else if (rgbModel) { pixels[d] = planes[0][i]; pixels[d + 1] = planes[1][i]; pixels[d + 2] = planes[2][i]; }
      else {
        const y = planes[0][i], cb = planes[1][i], cr = planes[2][i];
        pixels[d] = clamp8(y + CR_R[cr]);
        pixels[d + 1] = clamp8(y + ((CB_G[cb] + CR_G[cr]) >> 16));
        pixels[d + 2] = clamp8(y + CB_B[cb]);
      }
      pixels[d + 3] = 255;
    }
    return { width, height, pixels, alpha: false };
  }

  /** One component to full resolution (width x height), libjpeg's methods and edge rules. */
  function upsample(plane, stride, c) {
    const { width, height, hmax, vmax } = frame;
    const fx = hmax / c.h, fy = vmax / c.v, out = new Uint8Array(width * height);
    const sample = (x, y) => plane[y * stride + x];
    const rowAt = (y) => (y < 0 ? 0 : y >= c.height ? c.height - 1 : y);
    if (fx === 1 && fy === 1) {
      for (let y = 0; y < height; y++) out.set(plane.subarray(y * stride, y * stride + width), y * width);
    } else if (fx === 2 && fy === 1 && c.width > 2) {
      for (let y = 0; y < height; y++) {
        const o = y * width, base = y * stride, dw = c.width, line = (x, v) => { if (x < width) out[o + x] = v; };
        line(0, plane[base]);
        line(1, (plane[base] * 3 + plane[base + 1] + 2) >> 2);
        for (let i = 1; i < dw - 1; i++) {
          const v = plane[base + i] * 3;
          line(2 * i, (v + plane[base + i - 1] + 1) >> 2);
          line(2 * i + 1, (v + plane[base + i + 1] + 2) >> 2);
        }
        line(2 * (dw - 1), (plane[base + dw - 1] * 3 + plane[base + dw - 2] + 1) >> 2);
        line(2 * (dw - 1) + 1, plane[base + dw - 1]);
      }
    } else if (fx === 2 && fy === 2 && c.width > 2) {
      const dw = c.width;
      for (let y = 0; y < height; y++) {
        const inRow = y >> 1, other = rowAt((y & 1) === 0 ? inRow - 1 : inRow + 1), o = y * width;
        const sum = (i) => plane[inRow * stride + i] * 3 + plane[other * stride + i];
        const line = (x, v) => { if (x < width) out[o + x] = v; };
        let last = 0, thisSum = sum(0), nextSum = sum(1);
        line(0, (thisSum * 4 + 8) >> 4);
        line(1, (thisSum * 3 + nextSum + 7) >> 4);
        last = thisSum; thisSum = nextSum;
        for (let i = 1; i < dw - 1; i++) {
          nextSum = sum(i + 1);
          line(2 * i, (thisSum * 3 + last + 8) >> 4);
          line(2 * i + 1, (thisSum * 3 + nextSum + 7) >> 4);
          last = thisSum; thisSum = nextSum;
        }
        line(2 * (dw - 1), (thisSum * 3 + last + 8) >> 4);
        line(2 * (dw - 1) + 1, (thisSum * 4 + 7) >> 4);
      }
    } else if (fx === 1 && fy === 2) {
      for (let y = 0; y < height; y++) {
        const inRow = y >> 1, other = rowAt((y & 1) === 0 ? inRow - 1 : inRow + 1), bias = (y & 1) === 0 ? 1 : 2;
        for (let x = 0; x < width; x++) out[y * width + x] = (sample(x, inRow) * 3 + sample(x, other) + bias) >> 2;
      }
    } else {
      for (let y = 0; y < height; y++) for (let x = 0; x < width; x++) out[y * width + x] = sample(Math.floor(x / fx), Math.floor(y / fy));
    }
    return out;
  }
}

// ---------------------------------------------------------------------------------------------------------------------
// WebP lossless (VP8L), also inside a VP8X container. Lossy (VP8) and animated files are refused.
// ---------------------------------------------------------------------------------------------------------------------
const DISTANCE_MAP = [
  [0, 1], [1, 0], [1, 1], [-1, 1], [0, 2], [2, 0], [1, 2], [-1, 2], [2, 1], [-2, 1], [2, 2], [-2, 2], [0, 3], [3, 0], [1, 3], [-1, 3],
  [3, 1], [-3, 1], [2, 3], [-2, 3], [3, 2], [-3, 2], [0, 4], [4, 0], [1, 4], [-1, 4], [4, 1], [-4, 1], [3, 3], [-3, 3], [2, 4], [-2, 4],
  [4, 2], [-4, 2], [0, 5], [3, 4], [-3, 4], [4, 3], [-4, 3], [5, 0], [1, 5], [-1, 5], [5, 1], [-5, 1], [2, 5], [-2, 5], [5, 2], [-5, 2],
  [4, 4], [-4, 4], [3, 5], [-3, 5], [5, 3], [-5, 3], [0, 6], [6, 0], [1, 6], [-1, 6], [6, 1], [-6, 1], [2, 6], [-2, 6], [6, 2], [-6, 2],
  [4, 5], [-4, 5], [5, 4], [-5, 4], [3, 6], [-3, 6], [6, 3], [-6, 3], [0, 7], [7, 0], [1, 7], [-1, 7], [5, 5], [-5, 5], [7, 1], [-7, 1],
  [4, 6], [-4, 6], [6, 4], [-6, 4], [2, 7], [-2, 7], [7, 2], [-7, 2], [3, 7], [-3, 7], [7, 3], [-7, 3], [5, 6], [-5, 6], [6, 5], [-6, 5],
  [8, 0], [4, 7], [-4, 7], [7, 4], [-7, 4], [8, 1], [8, 2], [6, 6], [-6, 6], [8, 3], [5, 7], [-5, 7], [7, 5], [-7, 5], [8, 4], [6, 7],
  [-6, 7], [7, 6], [-7, 6], [8, 5], [7, 7], [-7, 7], [8, 6], [8, 7],
];
const CODE_LENGTH_ORDER = [17, 18, 0, 1, 2, 3, 4, 5, 16, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
const px = {
  add: (a, b) => ((((a & 0xff00ff00) + (b & 0xff00ff00)) & 0xff00ff00) | (((a & 0x00ff00ff) + (b & 0x00ff00ff)) & 0x00ff00ff)) >>> 0,
  avg: (a, b) => ((((a ^ b) & 0xfefefefe) >>> 1) + (a & b)) >>> 0,
};
const sat = (v) => (v < 0 ? 0 : v > 255 ? 255 : v);
const ch = (p, s) => (p >>> s) & 0xff;
function select(L, T, TL) {
  let pl = 0, pt = 0;
  for (const s of [24, 16, 8, 0]) { pl += Math.abs(ch(T, s) - ch(TL, s)); pt += Math.abs(ch(L, s) - ch(TL, s)); }
  return pl < pt ? L : T;
}
function clampAddSubFull(a, b, c) {
  let out = 0;
  for (const s of [24, 16, 8, 0]) out |= sat(ch(a, s) + ch(b, s) - ch(c, s)) << s;
  return out >>> 0;
}
function clampAddSubHalf(a, b) {
  let out = 0;
  for (const s of [24, 16, 8, 0]) out |= sat(ch(a, s) + Math.trunc((ch(a, s) - ch(b, s)) / 2)) << s;
  return out >>> 0;
}
const delta8 = (t, c) => (((t << 24) >> 24) * ((c << 24) >> 24)) >> 5;

export function decodeWebp(bytes, ctx, limits = DEFAULT_LIMITS) {
  tooLarge(bytes, ctx, limits);
  const bad = (why) => ctx.reject("CORRUPT_WEBP", why);
  if (bytes.length < 20 || bytes.toString("latin1", 0, 4) !== "RIFF" || bytes.toString("latin1", 8, 12) !== "WEBP") throw ctx.reject("NOT_AN_IMAGE", "not a WebP");
  const end = bytes.readUInt32LE(4) + 8;
  if (end > bytes.length || end < 20) throw bad("RIFF length");
  let pos = 12, image = null, canvas = null, chunks = 0;
  while (pos + 8 <= end) {
    if (++chunks > limits.maxChunks) throw bad("too many chunks");
    const tag = bytes.toString("latin1", pos, pos + 4), size = bytes.readUInt32LE(pos + 4);
    if (pos + 8 + size > end) throw bad("chunk exceeds the file");
    const data = bytes.subarray(pos + 8, pos + 8 + size);
    if (tag === "VP8X") {
      if (size < 10) throw bad("VP8X");
      if (data[0] & 0x02) throw ctx.reject("UNSUPPORTED_WEBP", "animated WebP is not supported");
      canvas = [1 + (data[4] | (data[5] << 8) | (data[6] << 16)), 1 + (data[7] | (data[8] << 8) | (data[9] << 16))];
    } else if (tag === "ANIM" || tag === "ANMF") {
      throw ctx.reject("UNSUPPORTED_WEBP", "animated WebP is not supported");
    } else if (tag === "VP8 ") {
      throw ctx.reject("UNSUPPORTED_WEBP", "lossy WebP (VP8) is not supported");
    } else if (tag === "VP8L") {
      if (image) throw bad("second image chunk");
      image = data;
    }
    pos += 8 + size + (size & 1);
  }
  if (!image) throw bad("no image data");
  const result = decodeLossless(image, ctx, limits, bad);
  if (canvas && (canvas[0] !== result.width || canvas[1] !== result.height)) throw bad("canvas size");
  return result;
}

function decodeLossless(data, ctx, limits, bad) {
  let acc = 0, accBits = 0, at = 0;
  const readBits = (n) => {
    if (n === 0) return 0;
    while (accBits < n) {
      if (at >= data.length) throw bad("truncated image data");
      acc += data[at++] * 2 ** accBits;
      accBits += 8;
    }
    const value = acc % 2 ** n;
    acc = Math.floor(acc / 2 ** n);
    accBits -= n;
    return value;
  };
  if (data.length < 5 || data[0] !== 0x2f) throw bad("VP8L signature");
  readBits(8);
  const width = readBits(14) + 1, height = readBits(14) + 1, alphaHint = readBits(1);
  if (readBits(3) !== 0) throw bad("VP8L version");
  if (width * height > limits.maxPixels) throw ctx.reject("IMAGE_TOO_LARGE", "pixel limit");

  const buildCode = (lengths) => {
    const count = new Int32Array(16);
    let nonzero = 0, only = 0;
    for (let s = 0; s < lengths.length; s++) if (lengths[s]) { count[lengths[s]]++; nonzero++; only = s; }
    if (nonzero === 0) throw bad("empty prefix code");
    if (nonzero === 1) return { single: only };
    let left = 1;
    for (let l = 1; l <= 15; l++) { left = (left << 1) - count[l]; if (left < 0) throw bad("over-subscribed prefix code"); }
    if (left !== 0) throw bad("incomplete prefix code");
    const offsets = new Int32Array(17), symbols = new Int32Array(nonzero);
    for (let l = 1; l <= 15; l++) offsets[l + 1] = offsets[l] + count[l];
    for (let s = 0; s < lengths.length; s++) if (lengths[s]) symbols[offsets[lengths[s]]++] = s;
    return { count, symbols };
  };
  const readSymbol = (code) => {
    if (code.single !== undefined) return code.single;
    let value = 0, first = 0, index = 0;
    for (let l = 1; l <= 15; l++) {
      value |= readBits(1);
      const n = code.count[l];
      if (value - n < first) return code.symbols[index + (value - first)];
      index += n; first = (first + n) << 1; value <<= 1;
    }
    throw bad("invalid prefix code");
  };
  const readCode = (alphabet) => {
    const lengths = new Uint8Array(alphabet);
    if (readBits(1)) {
      const two = readBits(1), wide = readBits(1);
      const first = readBits(wide ? 8 : 1);
      if (first >= alphabet) throw bad("symbol out of range");
      lengths[first] = 1;
      if (two) {
        const second = readBits(8);
        if (second >= alphabet) throw bad("symbol out of range");
        lengths[second] = 1;
      }
      return buildCode(lengths);
    }
    const order = readBits(4) + 4;
    if (order > 19) throw bad("code length code");
    const meta = new Uint8Array(19);
    for (let i = 0; i < order; i++) meta[CODE_LENGTH_ORDER[i]] = readBits(3);
    const metaCode = buildCode(meta);
    let maxSymbol = alphabet;
    if (readBits(1)) {
      maxSymbol = 2 + readBits(2 + 2 * readBits(3));
      if (maxSymbol > alphabet) throw bad("max_symbol");
    }
    let symbol = 0, previous = 8;
    while (symbol < alphabet) {
      if (maxSymbol-- === 0) break;
      const value = readSymbol(metaCode);
      if (value < 16) { lengths[symbol++] = value; if (value !== 0) previous = value; continue; }
      const repeat = value === 16 ? 3 + readBits(2) : value === 17 ? 3 + readBits(3) : 11 + readBits(7);
      if (symbol + repeat > alphabet) throw bad("code length repeat");
      const fill = value === 16 ? previous : 0;
      for (let i = 0; i < repeat; i++) lengths[symbol++] = fill;
    }
    return buildCode(lengths);
  };
  const prefixValue = (prefix) => {
    if (prefix < 4) return prefix + 1;
    const extra = (prefix - 2) >> 1, offset = (2 + (prefix & 1)) << extra;
    return offset + readBits(extra) + 1;
  };
  const readImage = (xsize, ysize, main) => {
    let cacheBits = 0;
    if (readBits(1)) { cacheBits = readBits(4); if (cacheBits < 1 || cacheBits > 11) throw bad("color cache size"); }
    let metaBits = 0, entropy = null, entropyWidth = 0, groups = 1;
    if (main && readBits(1)) {
      metaBits = readBits(3) + 2;
      entropyWidth = Math.ceil(xsize / (1 << metaBits));
      entropy = readImage(entropyWidth, Math.ceil(ysize / (1 << metaBits)), false);
      groups = 0;
      for (let i = 0; i < entropy.length; i++) groups = Math.max(groups, ((entropy[i] >>> 8) & 0xffff) + 1);
      if (groups > 4096) throw bad("too many prefix groups");
    }
    const cacheSize = cacheBits ? 1 << cacheBits : 0;
    const codes = [];
    for (let g = 0; g < groups; g++) codes.push([readCode(256 + 24 + cacheSize), readCode(256), readCode(256), readCode(256), readCode(40)]);
    const total = xsize * ysize, out = new Uint32Array(total), cache = cacheBits ? new Uint32Array(cacheSize) : null;
    const insert = (argb) => { if (cache) cache[Math.imul(0x1e35a7bd, argb) >>> (32 - cacheBits)] = argb; };
    let i = 0;
    while (i < total) {
      const x = i % xsize, y = (i - x) / xsize;
      const group = entropy ? (entropy[(y >> metaBits) * entropyWidth + (x >> metaBits)] >>> 8) & 0xffff : 0;
      const code = codes[group];
      const s = readSymbol(code[0]);
      if (s < 256) {
        const r = readSymbol(code[1]), b = readSymbol(code[2]), a = readSymbol(code[3]);
        const argb = ((a << 24) | (r << 16) | (s << 8) | b) >>> 0;
        out[i++] = argb; insert(argb);
      } else if (s < 280) {
        const length = prefixValue(s - 256), distCode = prefixValue(readSymbol(code[4]));
        let dist;
        if (distCode > 120) dist = distCode - 120;
        else { const [dx, dy] = DISTANCE_MAP[distCode - 1]; dist = Math.max(1, dx + dy * xsize); }
        if (dist > i || i + length > total) throw bad("backward reference out of range");
        for (let k = 0; k < length; k++) { const argb = out[i - dist]; out[i++] = argb; insert(argb); }
      } else {
        if (s - 280 >= cacheSize) throw bad("color cache index");
        const argb = cache[s - 280];
        out[i++] = argb; insert(argb);
      }
    }
    return out;
  };

  const transforms = [];
  let xsize = width;
  const seen = new Set();
  while (readBits(1)) {
    const type = readBits(2);
    if (seen.has(type)) throw bad("transform used twice");
    seen.add(type);
    const t = { type, width: xsize };
    if (type === 0 || type === 1) {
      t.bits = readBits(3) + 2;
      t.blocks = Math.ceil(xsize / (1 << t.bits));
      t.data = readImage(t.blocks, Math.ceil(height / (1 << t.bits)), false);
    } else if (type === 3) {
      const n = readBits(8) + 1;
      const table = readImage(n, 1, false);
      for (let k = 1; k < n; k++) table[k] = px.add(table[k], table[k - 1]);
      t.table = table;
      t.widthBits = n > 16 ? 0 : n > 4 ? 1 : n > 2 ? 2 : 3;
      xsize = Math.ceil(xsize / (1 << t.widthBits));
    }
    transforms.push(t);
  }
  let pixels = readImage(xsize, height, true);
  for (let n = transforms.length - 1; n >= 0; n--) {
    const t = transforms[n], w = t.width;
    if (t.type === 2) {
      for (let k = 0; k < pixels.length; k++) {
        const p = pixels[k], g = (p >>> 8) & 0xff;
        pixels[k] = ((p & 0xff00ff00) | ((((p >>> 16) & 0xff) + g) & 0xff) << 16 | ((p & 0xff) + g) & 0xff) >>> 0;
      }
    } else if (t.type === 1) {
      for (let y = 0; y < height; y++) for (let x = 0; x < w; x++) {
        const m = t.data[(y >> t.bits) * t.blocks + (x >> t.bits)], k = y * w + x, p = pixels[k];
        const g2r = m & 0xff, g2b = (m >>> 8) & 0xff, r2b = (m >>> 16) & 0xff, g = (p >>> 8) & 0xff;
        const r = (((p >>> 16) & 0xff) + delta8(g2r, g)) & 0xff;
        const b = ((p & 0xff) + delta8(g2b, g) + delta8(r2b, r)) & 0xff;
        pixels[k] = (((p & 0xff000000) | (r << 16) | (g << 8) | b) >>> 0);
      }
    } else if (t.type === 0) {
      const out = pixels;
      out[0] = px.add(out[0], 0xff000000);
      for (let x = 1; x < w; x++) out[x] = px.add(out[x], out[x - 1]);
      for (let y = 1; y < height; y++) {
        out[y * w] = px.add(out[y * w], out[(y - 1) * w]);
        for (let x = 1; x < w; x++) {
          const k = y * w + x, mode = (t.data[(y >> t.bits) * t.blocks + (x >> t.bits)] >>> 8) & 0xf;
          const L = out[k - 1], T = out[k - w], TL = out[k - w - 1], TR = out[k - w + 1];
          let p;
          switch (mode) {
            case 1: p = L; break;
            case 2: p = T; break;
            case 3: p = TR; break;
            case 4: p = TL; break;
            case 5: p = px.avg(px.avg(L, TR), T); break;
            case 6: p = px.avg(L, TL); break;
            case 7: p = px.avg(L, T); break;
            case 8: p = px.avg(TL, T); break;
            case 9: p = px.avg(T, TR); break;
            case 10: p = px.avg(px.avg(L, TL), px.avg(T, TR)); break;
            case 11: p = select(L, T, TL); break;
            case 12: p = clampAddSubFull(L, T, TL); break;
            case 13: p = clampAddSubHalf(px.avg(L, T), TL); break;
            default: p = 0xff000000;
          }
          out[k] = px.add(out[k], p);
        }
      }
    } else {
      const bits = t.widthBits, packedWidth = Math.ceil(w / (1 << bits)), out = new Uint32Array(w * height), size = t.table.length;
      const perPixel = 8 >> bits, mask = (1 << perPixel) - 1;
      for (let y = 0; y < height; y++) for (let x = 0; x < w; x++) {
        const packed = (pixels[y * packedWidth + (bits ? x >> bits : x)] >>> 8) & 0xff;
        const index = bits ? (packed >> (perPixel * (x & ((1 << bits) - 1)))) & mask : packed;
        out[y * w + x] = index < size ? t.table[index] : 0;
      }
      pixels = out;
    }
  }
  const rgba = Buffer.alloc(width * height * 4);
  for (let k = 0; k < width * height; k++) {
    const p = pixels[k];
    rgba[k * 4] = (p >>> 16) & 0xff; rgba[k * 4 + 1] = (p >>> 8) & 0xff; rgba[k * 4 + 2] = p & 0xff; rgba[k * 4 + 3] = p >>> 24;
  }
  return { width, height, pixels: rgba, alpha: alphaHint === 1 };
}

/** Sniffs the format from the bytes (never from the file name or media type) and decodes to RGBA. */
export function decodeImage(bytes, ctx, limits = DEFAULT_LIMITS) {
  tooLarge(bytes, ctx, limits);
  let result, format;
  if (bytes.length >= 8 && bytes.subarray(0, 8).equals(SIGNATURE)) [format, result] = ["png", decodePng(bytes, ctx, limits)];
  else if (bytes.length >= 3 && bytes[0] === 0xff && bytes[1] === 0xd8 && bytes[2] === 0xff) [format, result] = ["jpeg", decodeJpeg(bytes, ctx, limits)];
  else if (bytes.length >= 6 && bytes.toString("latin1", 0, 4) === "GIF8") [format, result] = ["gif", decodeGif(bytes, ctx, limits)];
  else if (bytes.length >= 12 && bytes.toString("latin1", 0, 4) === "RIFF" && bytes.toString("latin1", 8, 12) === "WEBP") [format, result] = ["webp", decodeWebp(bytes, ctx, limits)];
  else throw ctx.reject("NOT_AN_IMAGE", "not a PNG, JPEG, GIF or WebP image");
  return { ...result, format };
}

// ---------------------------------------------------------------------------------------------------------------------
// PDF: page count and text. Not rendering. Objects are found by scanning for `N G obj` (a broken cross-reference table does not
// matter, the last definition of an object wins), object streams and Flate/ASCIIHex streams are read, every size is bounded.
// Encrypted files are refused. Text: Tj, TJ, ', " with the font's /ToUnicode CMap, or Latin-1/Windows-1252 for single-byte fonts
// without one; a composite font without /ToUnicode yields no text for its strings. Line breaks follow Td/TD/T*/Tm/'/".
// ---------------------------------------------------------------------------------------------------------------------
class PdfName { constructor(v) { this.v = v; } }
class PdfString { constructor(v) { this.v = v; } }
class PdfRef { constructor(n) { this.n = n; } }
const WHITESPACE = new Set([0, 9, 10, 12, 13, 32]);
const DELIMITERS = new Set([0x28, 0x29, 0x3c, 0x3e, 0x5b, 0x5d, 0x7b, 0x7d, 0x2f, 0x25]);
const CP1252 = { 0x80: 0x20ac, 0x82: 0x201a, 0x83: 0x192, 0x84: 0x201e, 0x85: 0x2026, 0x86: 0x2020, 0x87: 0x2021, 0x88: 0x2c6, 0x89: 0x2030, 0x8a: 0x160, 0x8b: 0x2039, 0x8c: 0x152, 0x8e: 0x17d, 0x91: 0x2018, 0x92: 0x2019, 0x93: 0x201c, 0x94: 0x201d, 0x95: 0x2022, 0x96: 0x2013, 0x97: 0x2014, 0x98: 0x2dc, 0x99: 0x2122, 0x9a: 0x161, 0x9b: 0x203a, 0x9c: 0x153, 0x9e: 0x17e, 0x9f: 0x178 };

/** A PDF lexer over bytes (a Buffer or latin1 string positions); returns objects, never throws on junk but reports it. */
class PdfParser {
  constructor(bytes, fail) { this.b = bytes; this.fail = fail; this.pos = 0; }
  skip() {
    const b = this.b;
    for (;;) {
      while (this.pos < b.length && WHITESPACE.has(b[this.pos])) this.pos++;
      if (b[this.pos] === 0x25) { while (this.pos < b.length && b[this.pos] !== 10 && b[this.pos] !== 13) this.pos++; } else return;
    }
  }
  /** One value, or the keyword/operator as `{op}`; undefined at the end. */
  next(depth = 0) {
    if (depth > 40) throw this.fail("nesting too deep");
    this.skip();
    const b = this.b;
    if (this.pos >= b.length) return undefined;
    const c = b[this.pos];
    if (c === 0x2f) {
      this.pos++;
      let v = "";
      while (this.pos < b.length && !WHITESPACE.has(b[this.pos]) && !DELIMITERS.has(b[this.pos])) {
        let ch = b[this.pos++];
        if (ch === 0x23 && this.pos + 1 < b.length && /^[0-9a-fA-F]{2}$/.test(String.fromCharCode(b[this.pos], b[this.pos + 1]))) { ch = parseInt(String.fromCharCode(b[this.pos], b[this.pos + 1]), 16); this.pos += 2; }
        v += String.fromCharCode(ch);
      }
      return new PdfName(v);
    }
    if (c === 0x28) return this.literal();
    if (c === 0x3c && b[this.pos + 1] === 0x3c) {
      this.pos += 2;
      const dict = new Map();
      for (;;) {
        this.skip();
        if (this.pos >= b.length) throw this.fail("unterminated dictionary");
        if (b[this.pos] === 0x3e && b[this.pos + 1] === 0x3e) { this.pos += 2; return dict; }
        const key = this.next(depth + 1);
        if (!(key instanceof PdfName)) throw this.fail("dictionary key");
        let value = this.next(depth + 1);
        if (value === undefined || (value && value.op)) throw this.fail("dictionary value");
        value = this.maybeRef(value);
        dict.set(key.v, value);
      }
    }
    if (c === 0x3c) {
      this.pos++;
      let hex = "";
      while (this.pos < b.length && b[this.pos] !== 0x3e) { const ch = String.fromCharCode(b[this.pos++]); if (/[0-9a-fA-F]/.test(ch)) hex += ch; }
      if (this.pos >= b.length) throw this.fail("unterminated hex string");
      this.pos++;
      if (hex.length % 2) hex += "0";
      let v = "";
      for (let i = 0; i < hex.length; i += 2) v += String.fromCharCode(parseInt(hex.slice(i, i + 2), 16));
      return new PdfString(v);
    }
    if (c === 0x5b) {
      this.pos++;
      const items = [];
      for (;;) {
        this.skip();
        if (this.pos >= b.length) throw this.fail("unterminated array");
        if (b[this.pos] === 0x5d) { this.pos++; return items; }
        let value = this.next(depth + 1);
        if (value === undefined || (value && value.op)) throw this.fail("array element");
        items.push(this.maybeRef(value));
        if (items.length > 1_000_000) throw this.fail("array too long");
      }
    }
    if (c === 0x5d || c === 0x3e || c === 0x29 || c === 0x7b || c === 0x7d) { this.pos++; return { op: String.fromCharCode(c) }; }
    let start = this.pos;
    while (this.pos < b.length && !WHITESPACE.has(b[this.pos]) && !DELIMITERS.has(b[this.pos])) this.pos++;
    const word = String.fromCharCode(...b.subarray(start, this.pos));
    if (/^[+-]?([0-9]+\.?[0-9]*|\.[0-9]+)$/.test(word)) return Number(word);
    if (word === "true") return true;
    if (word === "false") return false;
    if (word === "null") return null;
    return { op: word };
  }
  /** `N G R` after an integer N: only inside dictionaries and arrays. */
  maybeRef(value) {
    if (!Number.isInteger(value) || value < 0) return value;
    const save = this.pos;
    this.skip();
    const gStart = this.pos;
    while (this.pos < this.b.length && this.b[this.pos] >= 0x30 && this.b[this.pos] <= 0x39) this.pos++;
    if (this.pos > gStart && this.pos - gStart <= 5) {
      this.skip();
      if (this.b[this.pos] === 0x52 && (this.pos + 1 >= this.b.length || WHITESPACE.has(this.b[this.pos + 1]) || DELIMITERS.has(this.b[this.pos + 1]))) { this.pos++; return new PdfRef(value); }
    }
    this.pos = save;
    return value;
  }
  literal() {
    const b = this.b;
    this.pos++;
    let depth = 1, v = "";
    while (this.pos < b.length) {
      let ch = b[this.pos++];
      if (ch === 0x5c) {
        const e = b[this.pos++];
        if (e === undefined) break;
        if (e >= 0x30 && e <= 0x37) {
          let o = e - 0x30;
          for (let i = 0; i < 2 && b[this.pos] >= 0x30 && b[this.pos] <= 0x37; i++) o = o * 8 + b[this.pos++] - 0x30;
          v += String.fromCharCode(o & 0xff);
        } else if (e === 0x6e) v += "\n"; else if (e === 0x72) v += "\r"; else if (e === 0x74) v += "\t"; else if (e === 0x62) v += "\b"; else if (e === 0x66) v += "\f";
        else if (e === 13) { if (b[this.pos] === 10) this.pos++; } else if (e === 10) { /* line continuation */ } else v += String.fromCharCode(e);
      } else if (ch === 0x28) { depth++; v += "("; }
      else if (ch === 0x29) { if (--depth === 0) return new PdfString(v); v += ")"; }
      else v += String.fromCharCode(ch);
    }
    throw this.fail("unterminated string");
  }
}

function inflateBounded(raw, cap, ctx) {
  try { return zlib.inflateSync(raw, { maxOutputLength: cap }); } catch (error) {
    if (error && error.code === "ERR_BUFFER_TOO_LARGE") throw ctx.reject("PDF_TOO_LARGE", "a stream inflates beyond the limit");
    return null;
  }
}

class PdfDocument {
  constructor(bytes, ctx, limits) {
    this.bytes = bytes; this.ctx = ctx; this.limits = limits;
    this.text = bytes.toString("latin1");
    this.offsets = new Map(); this.cache = new Map(); this.compressed = new Map(); this.inflated = 0; this.unreadable = 0;
    this.fail = (why) => ctx.reject("CORRUPT_PDF", why);
    const objectRe = /(?<![0-9])([0-9]{1,10})[ \t\r\n\f\0]+([0-9]{1,5})[ \t\r\n\f\0]+obj(?![a-zA-Z0-9])/g;
    let m, count = 0;
    while ((m = objectRe.exec(this.text))) {
      if (++count > limits.maxPdfObjects) throw ctx.reject("PDF_TOO_LARGE", "too many objects");
      this.offsets.set(Number(m[1]), m.index + m[0].length);
    }
    if (count === 0) throw this.fail("no objects");
    if (this.hasEncrypt()) throw ctx.reject("UNSUPPORTED_PDF", "encrypted PDF is not supported");
    this.indexObjectStreams();
  }
  hasEncrypt() {
    for (const [, offset] of this.offsets) {
      const peek = this.text.substr(offset, 300);
      if (peek.includes("/XRef") && /\/Encrypt\b/.test(peek)) return true;
    }
    const t = this.text.lastIndexOf("trailer");
    return t >= 0 && /\/Encrypt\b/.test(this.text.substr(t, 2048));
  }
  parseAt(offset) {
    const parser = new PdfParser(this.bytes, this.fail);
    parser.pos = offset;
    let value = parser.next();
    if (value === undefined || (value && value.op)) throw this.fail("object");
    let stream = null;
    if (value instanceof Map) {
      parser.skip();
      if (this.text.startsWith("stream", parser.pos)) {
        let start = parser.pos + 6;
        if (this.bytes[start] === 13 && this.bytes[start + 1] === 10) start += 2; else if (this.bytes[start] === 10 || this.bytes[start] === 13) start += 1;
        let length = value.get("Length");
        if (length instanceof PdfRef) length = this.resolve(length);
        let end = -1;
        if (Number.isInteger(length) && length >= 0 && start + length <= this.bytes.length && /^[\r\n \t]*endstream/.test(this.text.substr(start + length, 16))) end = start + length;
        else { const at = this.text.indexOf("endstream", start); if (at >= 0) { end = at; if (this.bytes[end - 1] === 10) end--; if (this.bytes[end - 1] === 13) end--; } }
        if (end < 0) throw this.fail("unterminated stream");
        if (end - start > this.limits.maxPdfStreamBytes) throw this.ctx.reject("PDF_TOO_LARGE", "a stream is larger than the limit");
        stream = this.bytes.subarray(start, end);
      }
    }
    return { value, stream };
  }
  /** The decoded data of a stream object, or null when its filter is not supported or its data is damaged. */
  streamData(obj) {
    if (!obj || !obj.stream) return null;
    let filters = this.resolve(obj.value.get("Filter"));
    filters = filters === undefined || filters === null ? [] : Array.isArray(filters) ? filters.map((f) => this.resolve(f)) : [filters];
    let data = obj.stream;
    for (const f of filters) {
      const name = f instanceof PdfName ? f.v : "";
      if (name === "FlateDecode" || name === "Fl") {
        const budget = this.limits.maxPdfInflatedBytes - this.inflated;
        if (budget <= 0) throw this.ctx.reject("PDF_TOO_LARGE", "the streams inflate beyond the limit");
        const out = inflateBounded(data, Math.min(this.limits.maxPdfStreamBytes, budget), this.ctx);
        if (!out) { this.unreadable++; return null; }
        this.inflated += out.length;
        data = out;
      } else if (name === "ASCIIHexDecode" || name === "AHx") {
        const hex = data.toString("latin1").split(">")[0].replace(/[^0-9a-fA-F]/g, "");
        data = Buffer.from(hex.length % 2 ? hex + "0" : hex, "hex");
      } else { this.unreadable++; return null; }
    }
    return data;
  }
  indexObjectStreams() {
    for (const [number, offset] of this.offsets) {
      if (!this.text.substr(offset, 400).includes("/ObjStm")) continue;
      let obj;
      try { obj = this.object(number); } catch (error) { if (error && error.appCode) throw error; continue; }
      if (!obj || !(obj.value instanceof Map) || !(this.resolve(obj.value.get("Type")) instanceof PdfName) || this.resolve(obj.value.get("Type")).v !== "ObjStm") continue;
      const n = this.resolve(obj.value.get("N")), first = this.resolve(obj.value.get("First"));
      const data = this.streamData(obj);
      if (!data || !Number.isInteger(n) || !Number.isInteger(first) || n < 0 || n > this.limits.maxPdfObjects) continue;
      const head = new PdfParser(data, this.fail);
      for (let i = 0; i < n; i++) {
        const num = head.next(), off = head.next();
        if (!Number.isInteger(num) || !Number.isInteger(off)) break;
        if (!this.compressed.has(num) && !this.offsets.has(num)) this.compressed.set(num, { data, at: first + off });
        if (this.compressed.size + this.offsets.size > this.limits.maxPdfObjects) throw this.ctx.reject("PDF_TOO_LARGE", "too many objects");
      }
    }
  }
  object(number) {
    if (this.cache.has(number)) return this.cache.get(number);
    let result = null;
    if (this.offsets.has(number)) result = this.parseAt(this.offsets.get(number));
    else if (this.compressed.has(number)) {
      const { data, at } = this.compressed.get(number);
      const parser = new PdfParser(data, this.fail);
      parser.pos = at;
      const value = parser.next();
      result = value === undefined || (value && value.op) ? null : { value: parser.maybeRef(value), stream: null };
    }
    this.cache.set(number, result);
    return result;
  }
  resolve(value) {
    for (let i = 0; i < 16 && value instanceof PdfRef; i++) {
      const obj = this.object(value.n);
      value = obj ? obj.value : null;
    }
    return value instanceof PdfRef ? null : value;
  }
  catalog() {
    const trailers = [];
    for (let at = this.text.indexOf("trailer"); at >= 0 && trailers.length < 1000; at = this.text.indexOf("trailer", at + 7)) trailers.push(at + 7);
    let root = null;
    for (const at of trailers) {
      try { const p = new PdfParser(this.bytes, this.fail); p.pos = at; const d = p.next(); if (d instanceof Map && d.get("Root") instanceof PdfRef) root = d.get("Root"); } catch (error) { if (error && error.appCode && error.appCode !== "CORRUPT_PDF") throw error; }
    }
    for (const [number, offset] of this.offsets) {
      const peek = this.text.substr(offset, 400);
      if (!peek.includes("/XRef")) continue;
      try { const obj = this.object(number); if (obj && obj.value instanceof Map && obj.value.get("Root") instanceof PdfRef) root = obj.value.get("Root"); } catch (error) { if (error && error.appCode && error.appCode !== "CORRUPT_PDF") throw error; }
    }
    let catalog = root ? this.resolve(root) : null;
    if (!(catalog instanceof Map)) {
      catalog = null;
      for (const [number] of this.offsets) {
        const obj = this.object(number);
        const type = obj && obj.value instanceof Map ? this.resolve(obj.value.get("Type")) : null;
        if (type instanceof PdfName && type.v === "Catalog") catalog = obj.value;
      }
    }
    if (!catalog) throw this.fail("no document catalog");
    return catalog;
  }
  /** Leaf pages in document order with their inherited resources. */
  pages() {
    const out = [], seen = new Set(), catalog = this.catalog();
    const walk = (ref, resources, depth) => {
      if (depth > 64) throw this.fail("page tree too deep");
      if (ref instanceof PdfRef) { if (seen.has(ref.n)) return; seen.add(ref.n); if (seen.size > this.limits.maxPdfObjects) throw this.ctx.reject("PDF_TOO_LARGE", "page tree too large"); }
      const node = this.resolve(ref);
      if (!(node instanceof Map)) return;
      const own = node.has("Resources") ? node.get("Resources") : resources;
      const kids = this.resolve(node.get("Kids")), type = this.resolve(node.get("Type"));
      if (Array.isArray(kids) && !(type instanceof PdfName && type.v === "Page")) { for (const kid of kids) walk(kid, own, depth + 1); return; }
      if (out.length >= this.limits.maxPdfPages) throw this.ctx.reject("PDF_TOO_LARGE", "more pages than the converter accepts");
      out.push({ node, resources: own });
    };
    walk(catalog.get("Pages"), null, 0);
    return out;
  }
}

const WS = "[ \\t\\r\\n\\f\\0]";
function parseCMap(text, limits) {
  const map = new Map();
  let width = 1;
  const unitsOf = (hex) => {
    if (hex.length <= 2) return [parseInt(hex || "0", 16)];
    const padded = hex.padEnd(Math.ceil(hex.length / 4) * 4, "0"), units = [];
    for (let i = 0; i < padded.length; i += 4) units.push(parseInt(padded.slice(i, i + 4), 16));
    return units;
  };
  const textOf = (units) => {
    let s = "";
    for (let i = 0; i < units.length; i++) {
      const u = units[i];
      if (u >= 0xd800 && u < 0xdc00 && i + 1 < units.length && units[i + 1] >= 0xdc00 && units[i + 1] < 0xe000) { s += String.fromCodePoint(0x10000 + ((u - 0xd800) << 10) + (units[i + 1] - 0xdc00)); i++; }
      else if (u >= 0xd800 && u < 0xe000) s += "\ufffd";
      else s += String.fromCharCode(u);
    }
    return s;
  };
  const pair = new RegExp(`<([0-9a-fA-F]+)>${WS}*<([0-9a-fA-F]+)>`, "g");
  for (const section of text.split("begincodespacerange").slice(1)) {
    for (const m of section.split("endcodespacerange")[0].matchAll(pair)) if (m[1].length > 2) width = 2;
  }
  const chars = new RegExp(`<([0-9a-fA-F]+)>${WS}*<([0-9a-fA-F]*)>`, "g");
  for (const section of text.split("beginbfchar").slice(1)) {
    for (const m of section.split("endbfchar")[0].matchAll(chars)) if (map.size < limits.maxPdfObjects) map.set(parseInt(m[1], 16), textOf(unitsOf(m[2])));
  }
  const ranges = new RegExp(`<([0-9a-fA-F]+)>${WS}*<([0-9a-fA-F]+)>${WS}*(<[0-9a-fA-F]*>|\\[[^\\]]*\\])`, "g");
  for (const section of text.split("beginbfrange").slice(1)) {
    for (const m of section.split("endbfrange")[0].matchAll(ranges)) {
      const lo = parseInt(m[1], 16), hi = Math.min(parseInt(m[2], 16), lo + 65535);
      if (m[3][0] === "[") {
        const items = [...m[3].matchAll(/<([0-9a-fA-F]*)>/g)].map((x) => x[1]);
        for (let c = lo; c <= hi && c - lo < items.length && map.size < limits.maxPdfObjects; c++) map.set(c, textOf(unitsOf(items[c - lo])));
      } else {
        const base = unitsOf(m[3].slice(1, -1));
        for (let c = lo; c <= hi && map.size < limits.maxPdfObjects; c++) {
          const units = base.slice();
          units[units.length - 1] = Math.min(units[units.length - 1] + (c - lo), 0xffff);
          map.set(c, textOf(units));
        }
      }
    }
  }
  return { map, width };
}

function pageText(doc, page, budget) {
  const ctx = doc.ctx;
  const resources = doc.resolve(page.resources);
  const fonts = resources instanceof Map ? doc.resolve(resources.get("Font")) : null;
  const fontCache = new Map();
  const fontFor = (name) => {
    if (fontCache.has(name)) return fontCache.get(name);
    let font = { cmap: null, composite: false };
    const dict = fonts instanceof Map ? doc.resolve(fonts.get(name)) : null;
    if (dict instanceof Map) {
      const subtype = doc.resolve(dict.get("Subtype"));
      font.composite = subtype instanceof PdfName && subtype.v === "Type0";
      const ref = dict.get("ToUnicode");
      if (ref instanceof PdfRef) {
        const data = doc.streamData(doc.object(ref.n));
        if (data) font.cmap = parseCMap(data.toString("latin1"), doc.limits);
      }
    }
    fontCache.set(name, font);
    return font;
  };
  const raw = page.node.get("Contents");
  let refs = [];
  if (raw instanceof PdfRef) { const target = doc.resolve(raw); refs = Array.isArray(target) ? target : [raw]; } else if (Array.isArray(raw)) refs = raw;
  const chunks = [];
  for (const entry of refs) {
    if (!(entry instanceof PdfRef)) continue;
    const data = doc.streamData(doc.object(entry.n));
    if (data) chunks.push(data);
  }
  let out = "", pendingBreak = false, font = { cmap: null, composite: false }, y = 0;
  const bytesOf = (s) => Buffer.byteLength(s, "utf8");
  const emit = (text) => {
    if (budget.done || text === "") return;
    let piece = "";
    for (const ch of text) {
      const cp = ch.codePointAt(0);
      if (cp < 0x20 && cp !== 10 && cp !== 9) continue;
      if (cp === 0x7f || cp === 0) continue;
      piece += ch;
    }
    if (piece === "") return;
    if (pendingBreak && out !== "" && !out.endsWith("\n")) piece = "\n" + piece;
    pendingBreak = false;
    for (const ch of piece) {
      if (budget.chars >= doc.limits.maxPdfTextChars || budget.bytes + bytesOf(ch) > doc.limits.maxOutputBytes) { budget.done = true; budget.truncated = true; return; }
      out += ch; budget.chars++; budget.bytes += bytesOf(ch);
    }
  };
  const decode = (s) => {
    let r = "";
    if (font.cmap) {
      const width = font.composite ? font.cmap.width : 1;
      for (let i = 0; i + width <= s.length; i += width) {
        let code = 0;
        for (let k = 0; k < width; k++) code = code * 256 + s.charCodeAt(i + k);
        const t = font.cmap.map.get(code);
        if (t !== undefined) r += t;
      }
    } else if (!font.composite) {
      for (let i = 0; i < s.length; i++) { const c = s.charCodeAt(i); r += String.fromCharCode(CP1252[c] || c); }
    }
    return r;
  };
  for (const data of chunks) {
    const parser = new PdfParser(data, doc.fail);
    const stack = [];
    for (;;) {
      if (budget.done) break;
      let token;
      try { token = parser.next(); } catch (error) { if (error && error.appCode === "CORRUPT_PDF") break; throw error; }
      if (token === undefined) break;
      if (!(token && token.op !== undefined)) { stack.push(token); if (stack.length > 500) stack.shift(); continue; }
      const op = token.op;
      if (op === "BI") {
        const rest = data.toString("latin1", parser.pos), at = rest.search(/[ \t\r\n\f\0]EI([ \t\r\n\f\0]|$)/);
        parser.pos = at < 0 ? data.length : parser.pos + at + 3;
      } else if (op === "Tf") { const name = stack[stack.length - 2]; if (name instanceof PdfName) font = fontFor(name.v); }
      else if (op === "Tj") { const s = stack[stack.length - 1]; if (s instanceof PdfString) emit(decode(s.v)); }
      else if (op === "TJ") {
        const arr = stack[stack.length - 1];
        if (Array.isArray(arr)) for (const item of arr) { if (item instanceof PdfString) emit(decode(item.v)); else if (typeof item === "number" && item < -250 && out !== "" && !out.endsWith(" ") && !out.endsWith("\n")) emit(" "); }
      } else if (op === "'" || op === '"') { pendingBreak = true; const s = stack[stack.length - 1]; if (s instanceof PdfString) emit(decode(s.v)); }
      else if (op === "T*") pendingBreak = true;
      else if (op === "Td" || op === "TD") { const ty = stack[stack.length - 1]; if (typeof ty === "number" && ty !== 0) pendingBreak = true; }
      else if (op === "Tm") { const f = stack[stack.length - 1]; if (typeof f === "number") { if (f !== y) pendingBreak = true; y = f; } }
      stack.length = 0;
    }
  }
  return out;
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

function openPdf(bytes, ctx, limits) {
  if (bytes.length > limits.maxInputBytes) throw ctx.reject("INPUT_TOO_LARGE", "input is larger than the converter accepts");
  if (bytes.length < 16 || bytes.toString("latin1", 0, 1024).indexOf("%PDF-") < 0) throw ctx.reject("NOT_A_PDF", "not a PDF");
  return new PdfDocument(bytes, ctx, limits);
}

export function createConverter({ source = "uploads", output = "converted", limits = {} } = {}) {
  const bound = { ...DEFAULT_LIMITS, ...limits };
  for (const key of Object.keys(limits)) if (!(key in DEFAULT_LIMITS)) throw new Error(`unknown converter limit: ${key}`);
  for (const value of Object.values(bound)) if (!Number.isInteger(value) || value <= 0) throw new Error("converter limits must be positive integers");
  const read = async (ctx, fileId) => Buffer.from((await ctx.files.get(source, fileId)).base64, "base64");
  const store = async (ctx, name, mediaType, bytes, key) => ctx.files.put(output, { name, mediaType, base64: Buffer.from(bytes).toString("base64") }, key);
  return Object.freeze({
    async thumbnail(ctx, fileId, { maxSide = 128, name = "thumb.png", key = "thumb-v1" } = {}) {
      if (!Number.isInteger(maxSide) || maxSide < 1 || maxSide > bound.maxSide) throw ctx.reject("BAD_OPTION", "maxSide is out of range");
      const image = decodeImage(await read(ctx, fileId), ctx, bound);
      const small = resize(image, maxSide);
      const png = encodePng(small.width, small.height, small.pixels, image.alpha);
      if (png.length > bound.maxOutputBytes) throw ctx.reject("OUTPUT_TOO_LARGE", "the thumbnail does not fit the output limit; use a smaller maxSide");
      const file = await store(ctx, name, "image/png", png, key);
      return { fileId: file.id, width: small.width, height: small.height, sourceWidth: image.width, sourceHeight: image.height, sourceFormat: image.format, bytes: png.length };
    },
    async pdfInfo(ctx, fileId) {
      const doc = openPdf(await read(ctx, fileId), ctx, bound);
      return { pages: doc.pages().length };
    },
    async extractPdfText(ctx, fileId, { name = "extracted.txt", key = "pdf-text-v1", maxPages = 50 } = {}) {
      if (!Number.isInteger(maxPages) || maxPages < 1 || maxPages > bound.maxPdfPages) throw ctx.reject("BAD_OPTION", "maxPages is out of range");
      const doc = openPdf(await read(ctx, fileId), ctx, bound);
      const pages = doc.pages(), budget = { chars: 0, bytes: 0, done: false, truncated: false };
      const parts = [];
      let extracted = 0;
      for (const page of pages.slice(0, maxPages)) {
        if (budget.done) break;
        parts.push(pageText(doc, page, budget));
        extracted++;
      }
      if (pages.length > maxPages) budget.truncated = true;
      const text = parts.join("\n\n");
      const bytes = Buffer.from(text, "utf8");
      const file = await store(ctx, name, "text/plain", bytes, key);
      return { fileId: file.id, pages: pages.length, extractedPages: extracted, chars: [...text].length, bytes: bytes.length, truncated: budget.truncated, unreadableStreams: doc.unreadable };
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
      if (sumColumn !== null) for (const row of rows.slice(1)) { if (/^-?[0-9]{1,15}$/.test(row[sumColumn])) total += Number(row[sumColumn]); }
      return { rows: rows.length - 1, columns, total };
    },
  });
}
