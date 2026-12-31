# DATA-01 / SDK-02 opaque Json numeric precision baseline (decision evidence)

Current private baseline only, no product or public contract edits; release
criterion and compatibility decision remain open. Exact main0bb7aa1885663178e440ebd81f6fe4284d851bc6
tree3aef86130f930b4f4f8ecd645189569cde5e59ae; linked writer-repair runtime
9fc7dfd9b9473190376f161c388743f063051ede SHA256
b1e435050a33658b0ba908d7cd9be103e751233fb951fc6229acf7670d3ed799.
Baseline source af4f84cea6f040ec8e04db6d6e807c9cf99d1dd1
tree09aae69dd433a5b370f645a6b3977e86929dcac6, fixture
3a7ea0d3e7ddf651d2eb94efcc9ddceb7951849a.

Actual ordinary managed PostgreSQL17.12, generated Python create and read,
raw HTTP response bytes, generated TS read, independent JSONB SQL oracle,
both ID wire modes. No seeded invalid or externally corrupted rows: two
legitimate native generated Python creates. Actual diagnostic 2/2, 2.454s.
Python native JSON ints in signed-i64 range persist exactly. Wire lexical
tokens remain exact. Node/JS JSON.parse silently aliases 9007199254740993
and -9007199254740993 (including nested) to +/-9007199254740992; generated
TS read accepts the rounded opaque Json; equality using its own read result
no longer matches original stored row. Safe integer max and decimal-string
controls exact; generated Python equality matches both rows. No unexpected
writes, journal2, zero residual schemas. Native log SHA256
ca2b870ba078c199f12380108ea2e1846c82556a5582e84981361af443080f29,
residue 9a271f2a916b0b6ee6cecb2426f0b3206ef074578be55d9bc94f6f3fe3ab86aa,
server c4c7b8deaeb948ce550bab6d444df9559cc809a701bb4911dc163620db736b0e.

This is a real read/equality roundtrip mismatch, but not evidence that the
existing opaque Json type guarantees arbitrary numeric precision or that
managed PostgreSQL loses these values. Distinguish from declared Int
(JavaScript safe output check), Decimal string, and the pending D2 storage
type decision. Options requiring explicit compatibility policy:

1. Preserve existing default opaque JSON/native Number behavior, document
   that precision-critical numerics should be represented as strings, and
   optionally provide a typed-reader explicit unsafe-integer rejection
   mode with clear error and no cache poisoning. This protects the proven
   integer cases only, not arbitrary decimal lexical precision.
2. Choose pre-1.0 default generated TS Json read fail-closed on unsafe
   parsed integer numbers (existing typed Int precedent), which changes
   accepted opaque JSON response behavior and may reject previously
   accepted exactly representable but unsafe integers. Require explicit
   scope and native/generated SDK/legacy compatibility tests.
3. Full lossless arbitrary JSON numeric support needs a chosen explicit
   representation and lossless parser plus serializer across runtimes.
   Never silently turn numeric JSON values into strings or advertise a
   safe-integer-only check as full-fidelity JSON.

No server-side arbitrary Json numeric restriction, no new storage type,
no silent rounding fix or default change implemented in this checkpoint.

```text
{"wire":"decimal","stored":[{"label":"large","safe":"9007199254740991","exact":"9007199254740992","unsafe":"9007199254740993","negative":"-9007199254740993","nested":"9007199254740993","asText":"9007199254740993"},{"label":"safe","safe":"9007199254740991","exact":null,"unsafe":null,"negative":null,"nested":null,"asText":"9007199254740993"}],"pythonExact":[{"label":"large","payload":{"asText":"9007199254740993","exact":"9007199254740992","negative":"-9007199254740993","nested":[{"count":"9007199254740993"}],"safe":"9007199254740991","small":"17","unsafe":"9007199254740993"}},{"label":"safe","payload":{"asText":"9007199254740993","safe":"9007199254740991","small":"17"}}],"typescript":{"unsafe":"9007199254740992","negative":"-9007199254740992","nested":"9007199254740992","safe":"9007199254740991","asText":"9007199254740993"},"wireExact":true,"typescriptReturnedValueEquality":[],"typescriptSafeControlEquality":["safe"],"pythonEquality":["large","safe"]}
✔ opaque Json ordinary numeric managed baseline (decimal) (1360.182232ms)
{"wire":"safe","stored":[{"label":"large","safe":"9007199254740991","exact":"9007199254740992","unsafe":"9007199254740993","negative":"-9007199254740993","nested":"9007199254740993","asText":"9007199254740993"},{"label":"safe","safe":"9007199254740991","exact":null,"unsafe":null,"negative":null,"nested":null,"asText":"9007199254740993"}],"pythonExact":[{"label":"large","payload":{"asText":"9007199254740993","exact":"9007199254740992","negative":"-9007199254740993","nested":[{"count":"9007199254740993"}],"safe":"9007199254740991","small":"17","unsafe":"9007199254740993"}},{"label":"safe","payload":{"asText":"9007199254740993","safe":"9007199254740991","small":"17"}}],"typescript":{"unsafe":"9007199254740992","negative":"-9007199254740992","nested":"9007199254740992","safe":"9007199254740991","asText":"9007199254740993"},"wireExact":true,"typescriptReturnedValueEquality":[],"typescriptSafeControlEquality":["safe"],"pythonEquality":["large","safe"]}
✔ opaque Json ordinary numeric managed baseline (safe) (959.951359ms)
ℹ tests 2
ℹ suites 0
ℹ pass 2
ℹ fail 0
ℹ cancelled 0
ℹ skipped 0
ℹ todo 0
ℹ duration_ms 2454.02909
```
