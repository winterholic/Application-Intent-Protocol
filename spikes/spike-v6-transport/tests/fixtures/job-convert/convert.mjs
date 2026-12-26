// Dependency-free converters for the managed-job conversion tests: a PNG thumbnail (2x box filter) and a CSV summary.
import zlib from "node:zlib";

const SIGNATURE = Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]);
const CRC = new Uint32Array(256).map((_, n) => { let c = n; for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1; return c >>> 0; });
function crc32(buffer) { let c = 0xffffffff; for (const b of buffer) c = CRC[(c ^ b) & 0xff] ^ (c >>> 8); return (c ^ 0xffffffff) >>> 0; }
function chunk(type, data) {
  const head = Buffer.alloc(4); head.writeUInt32BE(data.length);
  const body = Buffer.concat([Buffer.from(type, "ascii"), data]);
  const tail = Buffer.alloc(4); tail.writeUInt32BE(crc32(body));
  return Buffer.concat([head, body, tail]);
}

function decodePng(bytes, ctx) {
  if (bytes.length < 33 || !bytes.subarray(0, 8).equals(SIGNATURE)) throw ctx.reject("NOT_A_PNG", "not a PNG");
  let offset = 8, header = null; const parts = [];
  while (offset + 12 <= bytes.length) {
    const length = bytes.readUInt32BE(offset), type = bytes.toString("ascii", offset + 4, offset + 8);
    const data = bytes.subarray(offset + 8, offset + 8 + length);
    if (type === "IHDR") header = { width: data.readUInt32BE(0), height: data.readUInt32BE(4), depth: data[8], color: data[9], interlace: data[12] };
    if (type === "IDAT") parts.push(data);
    if (type === "IEND") break;
    offset += 12 + length;
  }
  if (!header || header.depth !== 8 || header.color !== 2 || header.interlace !== 0) throw ctx.reject("UNSUPPORTED_PNG", "8-bit RGB only");
  if (header.width * header.height > 16384) throw ctx.reject("IMAGE_TOO_LARGE", "pixel limit");
  const raw = zlib.inflateSync(Buffer.concat(parts), { maxOutputLength: 1 << 20 });
  const stride = header.width * 3, pixels = Buffer.alloc(stride * header.height);
  for (let y = 0; y < header.height; y++) {
    const filter = raw[y * (stride + 1)];
    if (filter !== 0) throw ctx.reject("UNSUPPORTED_PNG", "filter");
    raw.copy(pixels, y * stride, y * (stride + 1) + 1, (y + 1) * (stride + 1));
  }
  return { ...header, pixels };
}

function encodePng(width, height, pixels) {
  const ihdr = Buffer.alloc(13); ihdr.writeUInt32BE(width, 0); ihdr.writeUInt32BE(height, 4); ihdr[8] = 8; ihdr[9] = 2;
  const scan = Buffer.alloc((width * 3 + 1) * height);
  for (let y = 0; y < height; y++) pixels.copy(scan, y * (width * 3 + 1) + 1, y * width * 3, (y + 1) * width * 3);
  return Buffer.concat([SIGNATURE, chunk("IHDR", ihdr), chunk("IDAT", zlib.deflateSync(scan)), chunk("IEND", Buffer.alloc(0))]);
}

async function source(ctx, id) {
  const file = await ctx.files.get("uploads", id);
  return Buffer.from(file.base64, "base64");
}

export async function thumbnail(input, ctx) {
  const image = decodePng(await source(ctx, input.fileId), ctx);
  const width = image.width >> 1, height = image.height >> 1, out = Buffer.alloc(width * height * 3);
  for (let y = 0; y < height; y++) for (let x = 0; x < width; x++) for (let c = 0; c < 3; c++) {
    const at = (dx, dy) => image.pixels[((2 * y + dy) * image.width + 2 * x + dx) * 3 + c];
    out[(y * width + x) * 3 + c] = (at(0, 0) + at(1, 0) + at(0, 1) + at(1, 1) + 2) >> 2;
  }
  const png = encodePng(width, height, out);
  const file = await ctx.files.put("thumbnails", { name: "thumb.png", mediaType: "image/png", base64: png.toString("base64") }, "thumb-v1");
  return { fileId: file.id, width, height, bytes: png.length };
}

export async function summarizeCsv(input, ctx) {
  const text = (await source(ctx, input.fileId)).toString("utf8");
  if (text.split('"').length % 2 === 0) throw ctx.reject("MALFORMED_CSV", "unbalanced quote");
  const lines = text.split(/\r?\n/).filter((line) => line.length > 0);
  const columns = lines[0].split(",").length; let total = 0;
  for (const line of lines.slice(1)) {
    const cells = line.split(",");
    if (cells.length !== columns) throw ctx.reject("MALFORMED_CSV", "ragged row");
    total += Number.parseInt(cells[columns - 1], 10) || 0;
  }
  return { rows: lines.length - 1, columns, total };
}

export async function spin(input, ctx) {
  await source(ctx, input.fileId);
  for (;;) { /* a converter that never ends: only the deadline stops it */ }
}

export async function oversize(input, ctx) {
  await source(ctx, input.fileId);
  const big = Buffer.alloc(900 * 1024, 1);
  const file = await ctx.files.put("thumbnails", { name: "huge.bin", mediaType: "application/octet-stream", base64: big.toString("base64") }, "huge-v1");
  return { fileId: file.id };
}
