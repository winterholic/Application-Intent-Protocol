# RT-06 image and document conversion

Status: implemented 2026-12-27 (founder approved recommended designs as new public contracts). Author: Claude.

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

## Alternatives rejected

A platform-built-in `convert` operation (new public contract surface and a codec dependency inside the service process, outside
the worker sandbox). Native codecs (libvips, ImageMagick, Pillow) as the default (dependency and sandbox profile per platform;
they remain possible as packages in `workers`, with the same job shape). Supporting JPEG/WebP by hand (a decoder written for this
purpose would be a larger attack surface than the value it adds).

## Compatibility and limits

Purely additive files. Supported: non-interlaced 8-bit PNG, text, CSV. Not supported: JPEG, WebP, GIF, SVG, PDF, Office formats,
16-bit, interlaced and animated images. Python processing is pure Python, so the 1,000,000-pixel default is bounded by CPU time
and the job deadline; large images are an operator decision to raise limits with a longer deadline.
