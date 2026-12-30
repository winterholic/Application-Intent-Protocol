# AIP modules: notify (mail, SMS, push), payment and convert (image, text, CSV)

Provider-neutral extension modules over named HTTP integrations (`workers.integrations`). They are plain Node and Python
files that an application copies into its worker directory (for example under `lib/`) and imports from its own job
extension. They add no DSL, wire or fingerprint surface: the platform pieces they use already exist (`ctx.data.read`,
`ctx.data.apply`, `ctx.http.call` with its effect journal, signed inbound webhooks, `jobs effects settle`). Because they sit
in the worker directory, the recursive extension digest pins them like any other extension file (an edit after a job was
accepted fails that job with `WIRE.IMPLEMENTATION_CHANGED`).

Files: `notify/aip-notify.mjs`, `notify/aip_notify.py`, `payment/aip-payment.mjs`, `payment/aip_payment.py`. A complete app
that uses all four, as Node and as Python, is `crates/aip-service/tests/fixtures/provider-modules/` (`app.aip`, `app.mjs`,
`app.py`). Python loads a sibling file with `importlib.util.spec_from_file_location` because workers run with `-P`.

## Convert module (RT-06)

`convert/aip-convert.mjs` and `convert/aip_convert.py` convert files that are already managed files. They are not provider
modules (no integration, no network): a job reads the source with `ctx.files.get`, converts in memory and writes the result
with `ctx.files.put`, so owner scoping, quota, the bucket `file_policies` and the effect journal apply unchanged and a retry of
the same run replays the stored output. Copy the file into the worker directory (`lib/`) like the others; the extension digest
pins it. A complete app is `spikes/spike-v6-transport/tests/fixtures/convert-module*`.

- `createConverter({source, output, limits})` (Node) / `create_converter(source, output, **limits)` (Python) returns
  `thumbnail(ctx, fileId, {maxSide, name, key})`, `normalizeText(...)` / `normalize_text(...)`, `summarizeCsv(...)` /
  `summarize_csv(..., sum_column)`, `pdfInfo(ctx, fileId)` / `pdf_info(...)` and `extractPdfText(ctx, fileId, {maxPages, name,
  key})` / `extract_pdf_text(..., max_pages)`. Declare `access files.<source>, files.<output>` on the job. `MODULE_ABI` is
  `aip-convert/2`.
- Thumbnail input is sniffed by magic bytes (the file extension is never trusted): PNG (non-interlaced 8-bit; gray, RGB,
  palette, gray+alpha, RGBA; all scanline filters), JPEG (baseline, extended sequential and progressive Huffman; 8-bit; gray or
  YCbCr; any 1x1 to 4x4 sampling incl. 4:4:4, 4:2:0, 4:2:2, 4:4:0, 4:1:1; restart intervals), GIF (first frame composited on a
  transparent logical screen; interlaced, transparency, local palettes) and lossless WebP (VP8L, also inside VP8X; every
  transform, colour cache, meta prefix codes). The decoders are written for this module and are bit-exact against libjpeg-turbo
  3.2.0 (`djpeg`, fancy upsampling, islow IDCT) and libwebp 1.6.0 (`dwebp`) on the committed fixtures. The result is box-filtered
  to fit `maxSide` without upscaling and written as a fresh RGB or RGBA PNG with real deflate (level 6, adaptive None/Sub/Up
  filters), so a 1024-pixel smooth image is far below the 1 MiB managed-file limit. Metadata (EXIF, ICC, text chunks, GIF
  comments) is never carried over. The result has `sourceFormat` (`png|jpeg|gif|webp`). Output that still exceeds
  `maxOutputBytes` (1 MiB) is refused with `OUTPUT_TOO_LARGE` instead of being shrunk automatically (a smaller `maxSide` fits).
  Both languages produce identical decoded pixels; the compressed bytes depend on each runtime's zlib build and are not compared.
- PDF: `pdfInfo` returns `{pages}`; `extractPdfText` writes a `text/plain` file (default name `extracted.txt`, key
  `pdf-text-v1`) and returns `{fileId, pages, extractedPages, chars, bytes, truncated, unreadableStreams}`. Objects are found by
  scanning (a damaged cross-reference table is ignored), object streams and cross-reference streams are read, Flate and
  ASCIIHex filters are decoded, the page tree is walked once with a visited set (a loop or a lying `/Count` cannot multiply
  work), and inherited resources are honoured. Text comes from `Tj`, `TJ`, `'` and `"` with `ToUnicode` CMaps (`bfchar`,
  `bfrange`, UTF-16 surrogates) or cp1252 for simple fonts. Not supported: encrypted PDFs (`UNSUPPORTED_PDF`), scanned pages
  (no OCR), composite fonts without `ToUnicode` (those pages yield no text), layout reconstruction.
- Text: strict UTF-8, one leading BOM removed, CRLF and CR to LF, control characters refused. CSV: RFC 4180 quoting,
  consistent column count, optional integer column sum.
- Bounds, checked from the header before any large allocation: input bytes (1 MiB), pixels (1,000,000), `maxSide` (1024),
  chunk count, CSV rows and field size, output bytes (1 MiB). For PNG the inflated size must equal the size the header implies
  exactly and inflation is cut at that size plus one byte. JPEG and WebP check dimensions before allocating and every entropy
  or LZ77 read is bounded by the input length; GIF bounds the code table at 4096 entries. PDF: objects (`maxPdfObjects`
  100,000), pages (`maxPdfPages` 5,000), per stream (`maxPdfStreamBytes` 8 MiB) and total inflated bytes (`maxPdfInflatedBytes`
  32 MiB), text characters (`maxPdfTextChars` 1,000,000, also bounded by `maxOutputBytes`). A 60 MiB Flate bomb inside a 60 KB
  file is refused (`PDF_TOO_LARGE`) after 8 MiB of inflation.
- Refusals are `ctx.reject` (a job fails with `WIRE.EXTENSION_REJECTED`, nothing is published): `NOT_AN_IMAGE` (unknown
  format; `NOT_A_PNG` remains only for a direct `decodePng`), `CORRUPT_PNG|JPEG|GIF|WEBP|PDF`, `UNSUPPORTED_PNG|JPEG|WEBP|PDF`,
  `NOT_A_PDF`, `IMAGE_TOO_LARGE`, `INPUT_TOO_LARGE`, `OUTPUT_TOO_LARGE`, `PDF_TOO_LARGE`, `NOT_UTF8_TEXT`, `MALFORMED_CSV`,
  `BAD_OPTION`.
- CPU, memory and wall time are the worker's: `workers.resource_limits` with a cgroup root on Linux and the job `deadline`
  everywhere. The live test proves a converter that never returns is stopped at its deadline and, under cgroup v2, one that
  allocates without bound is killed by the memory limit with no process or cgroup directory left.
- Not provided (honest residuals): lossy WebP (VP8) and animated WebP (`UNSUPPORTED_WEBP`; a lossy VP8 decoder was judged too
  large to audit here, run libwebp as a package under `workers` with the same job shape), CMYK, arithmetic-coded, lossless
  and 12-bit JPEG (`UNSUPPORTED_JPEG`), animated GIF frames after the first, SVG, Office formats, 16-bit or interlaced PNG,
  colour management, EXIF orientation, OCR.
- Fixtures: `product/modules/tests/fixtures/convert/` is generated by `make_fixtures.py` (JPEG and WebP by libjpeg-turbo and
  libwebp tools with their decoders' output as the expected pixels, GIF by an LZW encoder cross-checked with macOS `sips`, PDF
  by hand-built objects); `expected.json` holds the SHA-256 of the expected RGBA.

## Authorization model

- **Recipients (notify).** A caller never supplies an address or a device token. The job input names a contact row
  (`contact`); the module reads that row with `ctx.data.read` under the job principal, so the application's own row policy
  (`rows read when owner = actor`) is the ownership check. A row that does not exist and a row the principal may not see give
  the same refusal. The row must also be verified and opted in for the channel at the moment the job runs, and its channel
  must be one the template allows.
- **Money (payment).** Amount and currency are the order row's, read under the job principal. A caller can name an order but
  cannot choose what is charged. The state change after a provider confirmation goes through the application's own
  transitions (`markPaid` is allowed for a service principal only; `requestRefund` and `markRefunded` for staff), so the
  module cannot be used to mark an order paid or refunded without the matching grant.
- **Callbacks (payment).** A provider callback arrives through a signed inbound webhook (`webhooks`, HMAC, Stripe or Standard
  Webhooks signatures; delivery is deduplicated on the signed value). The module treats the body as a hint that names a
  session, finds the order by that session under the webhook principal's row policy, asks the provider for the session's
  state through an authenticated query integration, and compares amount and currency with the order before `markPaid`.
  A callback alone never pays an order.
- **Refund (payment).** `requestRefund` runs first and is the authorization; the provider is called second; `markRefunded`
  third. A principal without the grant is refused before any provider traffic.

## Idempotency and unknown outcome

Each provider call is one `ctx.http.call` with a stable effect key, so the broker sends the provider an `Idempotency-Key`
derived from the run and the key, and a retry of the same run replays the journaled receipt instead of sending again.
A lost reply is `WIRE.EFFECT_UNKNOWN`: the module does not catch it, the job fails, nothing is resent. The operator checks
the provider (or declares a `status_lookup` for the integration), runs `aip service jobs effects settle`, then
`aip service jobs retry`. See `product/OPERATIONS.md`.

Duplicate suppression across jobs is the enqueue idempotency key. Use a stable key per business event (for example
`checkout-<order>`, `refund-<order>`, `welcome-<contact>`); a second job for the same event under a different enqueue key
is a different run and gets a different provider key. Checkout and refund also read the order's state first (a pending
order does not open a second session, a refunded order is not refunded again), which narrows but does not replace that rule.
A 2xx answer means the provider accepted the message, not that it was delivered.

## Configuration

Notify: `createNotifier({ channels: { mail: { integration, adapter: "mailpit" | "generic" | fn, from } ... }, templates:
{ name: { channels, subject?, text, vars } }, contact?: { resource, fields } })`. Templates declare every variable; an
undeclared or missing variable, a variable over 2000 characters and a control character in a header value are refused.
`adapter` maps the neutral message to a provider request; `mailpit` and `generic` are included, other providers need an
adapter function.

Payment: `createPayments({ order?: { resource, fields, states, transitions }, provider?: { create, status, refund }, adapter? })`.
Integration names default to `pay` (POST), `pay_status` (GET with a `query_params: ["id"]` allowlist) and `pay_refund`
(POST). The included neutral adapter defines a small JSON shape for local synthetic providers; a real provider needs its own
adapter (create request/result, status query/result, refund request/result, event parser). None is shipped.

## Verification and what is not proven

- `node --test product/modules/tests/modules.test.mjs` and `python3 -m unittest product/modules/tests/test_modules.py`
  assert the exact refusal code of every branch with a recording ctx (a durable job does not show a `ctx.reject` code to its
  caller, so the end-to-end suite cannot).
- `cargo test -p aip-service --test provider_modules` runs both modules as Node and Python workers against real PostgreSQL
  and a synthetic loopback provider: recipient and order authorization, row-policy dependence, signed callback intake and
  forgery, amount mismatch, refund authorization, provider failures, lost replies settled through JOB-07 and redriven
  without a resend. With `AIP_MAILPIT_URL` set (CI starts Mailpit) it also delivers mail to a real Mailpit SMTP sink.
- Not proven: any real SMS, push or payment provider, real provider signatures, refund and settlement reports of a real
  provider, rate limits and provider-specific error taxonomies. Those need real sandbox accounts and stay open.
