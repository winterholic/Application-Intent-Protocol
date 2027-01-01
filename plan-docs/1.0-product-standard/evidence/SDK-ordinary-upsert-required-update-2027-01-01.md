# Ordinary natural-key upsert: required conflict payload

Status: **scoped actual baseline**, DATA-06 / SDK-01 remain open. The existing
runtime accepts the documented ordinary workflow but the generated types do
not prove the complete request shape. This is not a new signature or release
acceptance.

- Source: main `f53e1c2fc0fefe4f1333fd83abd73886788bec4b`, tree
  `8b3a478eaea14c1eb6f1cb4a4d9fc12222e9cc70`; test-only checkpoint
  `d53601cbbb36d3d5d5c845083a9c9f06de28a314`, probe blob
  `f64d99a5091d7e6aa8f66003fcdd9522b7dafe61`.
- Pinned Rust/Cargo 1.101.0 linked CLI actual SHA256
  `dd7ddb2efa00e9055409bc977b0415c45d934ff61148ad19e878f23d125a4597`.
- Local official PG17.12, UTF8, Node24.24.0, Python3.12.16,
  TypeScript7.0.2, mypy2.4.0; exact current source SDK and generated bindings.
- Reproduce with existing local ordinary test PG environment, and
  `AIP_TSC`/`AIP_MYPY` absolute paths to the corresponding pinned checkers:
  `node --test --test-concurrency=1 product/tests/manual/ordinary-upsert-required-update-baseline.test.mjs`.
  This manual diagnostic intentionally verifies the current static limitation;
  it is not a mandatory new CI selector.
- Actual 2/2 PASS, decimal and safe ID wires, 0 fail/cancel/skip/todo,
  11.428 seconds, zero non-system/non-public schemas after teardown; PG stopped.

| Declared conflict input | Strict generated TS + normal/opt-in Python | Actual missing/empty object (create and update) |
| --- | --- | --- |
| input delta | omitted accepted by compiler | WIRE.BAD_VALUE |
| expect revision | omitted accepted by compiler | WIRE.BAD_REQUEST |
| patch label | omitted and empty patch accepted by compiler | WIRE.BAD_REQUEST; values:{} -> WIRE.BAD_VALUE |
| none | omitted accepted | created and updated |

Explicit null is WIRE.BAD_VALUE in raw HTTP for the first three. Every rejection
leaves SQL rows, journal and audit unchanged. The real TS client creates each
row after correcting a rejected key; generated Python (normal and optional
helper) refuses missing conflict data, then the optional helper updates using
the corrected same key. TS replay is definitive and preserves all SQL values.
The no-input case omits update in both SDKs. Each wire ends with quantity=7,
revision=1, label=changed, marked=true, exactly eight journal keys/eight audit
rows.

Raw actual logs in private retained receipt SHA256
`aeefc57fdde3dbafcac032714f6ea6b292b4ffe328e924d6e506bb183c9b0c55`;
native log SHA256
`8a7706d78055b4e48494a637e72f6689f38478ac492820f99296e1f182f902b1`.

The existing writer validates conflict input before insert; changing this runtime
would alter existing behavior, and narrowing historic SDK signatures changes
static compatibility. This package only corrects authoring documentation and
retains the independent diagnostic. No new API, no generator/ABI/fingerprint
change, no authority change. Static completeness, other runtimes and full
SDK-01/DATA-06 acceptance remain unproven.
