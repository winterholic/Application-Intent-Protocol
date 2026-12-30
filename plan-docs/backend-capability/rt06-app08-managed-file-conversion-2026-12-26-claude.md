# RT-06 / APP-08 managed file conversion in an actor-only app (2026-12-26, claude)

Scope: product path `aip service` durable jobs over PostgreSQL with Node and Python workers. No WBS or DONE change; the converters are test fixtures, not a shipped converter module.

## What was added
`spikes/spike-v6-transport/tests/job_convert.rs` with fixtures `tests/fixtures/job-convert.aip` and `tests/fixtures/job-convert/convert.{mjs,py}`. The definition has only `actor principal` (no business resource) and four durable jobs that use the managed contract (`access files.uploads, files.thumbnails`, declared deadline, `effect managed`):
- `thumbnail`: reads an uploaded 32x16 PNG with `ctx.files.get`, box-filters it to 16x8 with stdlib code only, stores it with `ctx.files.put`. An independent Python decoder (CRC, size and four quadrant colours) checks the stored bytes for both workers.
- `summarizeCsv`: row, column and total summary; ragged and unbalanced input is a business refusal (`WIRE.EXTENSION_REJECTED`).
- `oversize`: output the managed file store refuses; asserts no output row remains.
- `spin`: an endless CPU loop with `deadline 2s`.

## Assertions (all in one test, both languages)
Thumbnail bytes valid; media type preserved; another principal gets `WIRE.NOT_FOUND` for the output and a FAILED run without output when it tries to convert someone else's upload; same-key replay returns the same run and creates no second output; non-PNG and ragged CSV leave zero new output rows; the refused oversize output is not stored; the endless converter ends FAILED within 20 s of the deadline, leaves no child process of the test (workers are its children; under bubblewrap the child is the wrapper), and the service still completes a job afterwards; the schema has no business table.

## Verification
- macOS (own PostgreSQL 17, port 55615): `cargo test --manifest-path spikes/spike-v6-transport/Cargo.toml --locked --test job_convert`: 1 passed, about 24 s.
- Linux (GitHub Actions `Linux worker jobs`, run 51920987120, SHA 0504c93242ffc392b3f5e23c9416d8d1a403b0da, bubblewrap isolation): success, `job_convert` ran in the "Run durable worker, retry, schedule, webhook and outbox jobs" step and passed. The workflow was also given an explicit `--test job_convert` entry.

## Limits (not claimed)
Pure-stdlib converters, not ImageMagick, PDF or Office. CPU and memory limits are the declared job deadline and the worker host's existing limits; this test does not set `resource_limits`/cgroup (needs the separate cgroup workflow), and only the deadline path was exercised. Input arrives through the managed upload route (768 KiB per file, 100 files per principal). No cost accounting beyond the existing quota. RT-06 and APP-08 stay IN_PROGRESS.
