# RT-06 image and document conversion

Status: implemented 2026-12-27 (founder approved recommended designs as new public contracts); extended 2026-12-27 with JPEG, GIF, lossless WebP, PDF and real deflate (this file, section "Extension"). Author: Claude.

## Problem

Conversion of uploaded files (thumbnails, text and CSV normalisation) existed only as test fixtures
(`spikes/spike-v6-transport/tests/fixtures/job-convert`): a fixed 2x filter, one colour type, no filters, a 16384-pixel cap and
ad hoc CSV splitting. Applications had nothing reusable, and the CPU, memory and file limits were shown only for the deadline.

## Chosen design

A reusable module under `product/modules/convert` in the same style as the notify and payment modules: a plain Node file and a
plain Python file the application copies into its worker directory. No DSL, wire or fingerprint surface: it uses `ctx.files` only,
so the existing managed-file authorization, quota, bucket content policy (RT-05) and effect journal apply, and the extension digest
pins it. The two languages are specified to produce identical decoded pixels (integer box filter with round-half-up), which the
tests assert. The compressed bytes are not compared: Node and Python on Linux use different zlib builds and write different
deflate streams for the same pixels (found by the first Linux CI run).

Safety is in the decoder, not only in the sandbox: the header is validated and the exact inflated size is derived from it before
anything large is allocated; inflation is cut at that size plus one; chunk CRCs, chunk count and the critical-chunk rule are
checked; output is re-encoded so ancillary metadata is dropped. The sandbox limits (`workers.resource_limits`, cgroup v2, job
deadline) remain the second line, and the live test exercises them (memory hog killed, spinning converter stopped at the deadline,
no leftover process or cgroup directory).

## Extension 2026-12-27 (residuals of the first RT-06 closure)

The first closure left four residuals: JPEG/WebP/GIF input, PDF page count and text, and a thumbnail written with stored deflate
blocks that exceeded the 1 MiB managed-file limit for a large `maxSide`. The founder-approved recommended designs closed them
inside the same module files (no new surface: `ctx.files` only), without a native dependency:

- `decodeImage` sniffs the format by magic bytes. JPEG follows libjpeg (islow IDCT, fancy upsampling with libjpeg's edge rules,
  fixed-point YCbCr), supports baseline, extended sequential and progressive Huffman, restart markers and 1 or 3 components,
  and refuses the rest as `UNSUPPORTED_JPEG`. Exactness against `djpeg` is the acceptance test because an approximate decoder
  would differ between tools and silently change what users see. GIF is the first frame on a transparent logical screen.
  WebP is lossless VP8L with every transform; lossy VP8 and animated WebP stay refused (`UNSUPPORTED_WEBP`).
- PNG output uses real deflate (level 6) with adaptive None/Sub/Up filters chosen by the sum of absolute residuals (ties to the
  lower filter number). Decoded pixels are the contract, not bytes, because zlib builds differ. New `maxOutputBytes` (1 MiB)
  gives `OUTPUT_TOO_LARGE`: a deterministic refusal was chosen over silently shrinking the image, so the caller decides.
- PDF is a bounded reader, not a renderer: object scan (last definition wins, so incrementally updated files read correctly),
  object streams and xref streams, Flate and ASCIIHex, page tree walked once with a visited set, `ToUnicode` CMaps. Encrypted files
  are refused. Limits are on objects, pages, per-stream and total inflated bytes, and text characters.
- Python and Node were fixed together; the first parity run found a pre-existing mismatch (Python `$` matches before a trailing
  newline in an integer regex, now `\Z`).

Alternatives rejected for this extension: a lossy VP8 decoder (about 2,000 lines of prediction and loop-filter code; the
value is photos from phones, which are JPEG; the residual is explicit and refused with a stable code); shelling out to
`cjpeg`/`pdftotext` (not present in the worker sandbox, and a native parser inside the service process is the larger risk);
auto-shrinking an oversized thumbnail (hides a quality decision).

Residuals that remain: lossy and animated WebP, animated GIF frames after the first, CMYK and arithmetic JPEG, composite PDF
fonts without `ToUnicode`, OCR, encrypted PDF.

## Alternatives rejected

A platform-built-in `convert` operation (new public contract surface and a codec dependency inside the service process, outside
the worker sandbox). Native codecs (libvips, ImageMagick, Pillow) as the default (dependency and sandbox profile per platform;
they remain possible as packages in `workers`, with the same job shape). Supporting JPEG/WebP by hand was rejected in the first closure
and reversed in the extension below, after the decoders could be proved bit-exact against the reference tools.

## Compatibility and limits

Purely additive files (`MODULE_ABI` becomes `aip-convert/2`; the thumbnail result gains `sourceFormat`, and a PNG that is not a
PNG now fails as `NOT_AN_IMAGE`). Supported: non-interlaced 8-bit PNG, JPEG, GIF (first frame), lossless WebP, PDF text and
page count, text, CSV. Not supported: lossy and animated WebP, SVG, Office formats, 16-bit and interlaced PNG. Python processing is pure Python, so the 1,000,000-pixel default is bounded by CPU time
and the job deadline; large images are an operator decision to raise limits with a longer deadline.
