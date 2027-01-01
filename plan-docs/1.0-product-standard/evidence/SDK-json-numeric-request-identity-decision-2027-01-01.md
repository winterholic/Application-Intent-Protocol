# SDK interoperability diagnostic — JSON numeric representation and exact write-key identity (2027-01-01)

Diagnostic only; not a proposed product behavior change and not a checklist acceptance upgrade. Existing exact request identity and opaque JSON number policy retained. A broader versioned identity/number policy needs an explicit compatibility decision; no silent numerical coercion.

## Exact actual environment

Owner main `41d8e7c03217f95337a63baf87a2242bf9691203`, tree `0019678e9337d55ea137e3d08fafcfdb1eccad73`; current actual linked runtime from `83ac6a775871aacfbae690a59e2283c29356ae92`, tree `ca15aa1f5276e8be8804a6371562682ca7a15195`, SHA256 `293265b2974b976e7c7068ebaa92d2cf6fbaaeb3f0e802f7f622ee2f46debf8d` (only test-module changes to service source between linked/owner). Current installed TS tar `b1b4403d43db0dfdd6de2e049068f5fdc85f41507531b0f46ed1fc42e90cdbc3` and Python wheel `fc8b33d14b5fc245719e28135385b3ffb4f0a38870db170ce86337ced9c31c9f`. Actual generated bindings on both ID wires, Python3.12.16 and3.9.25. Disposable local PostgreSQL17.12 UTF8 test database in owned stopped/restarted TCP-only cluster. Existing managed ordinary Reading with Id, Text label, Json payload; no adopted schema or provider.

## Observed results

The same keys were deliberately inspected and retried; the probe compared simple and nested numbers and independently checked persisted SQL/journal. Existing exact request identity distinguishes these otherwise legitimate JSON numeric representations:

| First request | Later same-key request/status | Actual outcome |
|---|---|---|
| Python integer 2, nested 2 | TypeScript 2, nested 2 | same created ID, replay / status succeeds |
| Python float 1.0, nested 1.0 | TypeScript 1, nested 1 | WIRE.IDEMPOTENCY_MISMATCH, retry never |
| Python float -0.0, nested -0.0 | TypeScript 0, nested 0 | WIRE.IDEMPOTENCY_MISMATCH, retry never |
| TypeScript 3, nested 3 | Python integer 3, nested 3 | same created ID, replay / status succeeds |
| TypeScript 3, nested 3 | Python float 3.0, nested 3.0 | WIRE.IDEMPOTENCY_MISMATCH, retry never |
| Python original exact float/integer/negative-zero request | exact same Python request | same ID, replay succeeds |
| Genuine changed numeric payload | same original key | WIRE.IDEMPOTENCY_MISMATCH, no extra write |

All observations identical both ID modes and both Python interpreters. SQL independently demonstrated jsonb equality of persisted 1.0 to JSON number 1, but retained textual numbers: `[["py-float","1.0","1.0"],["py-integer","2","2"],["py-negative-zero","0.0","0.0"],["ts-first","3","3"]]`. Exactly 4 business rows and4 idempotency records per fixture; no extra writes and zero test schema residue after cleanup. Native diagnostic harness completed2/2 each interpreter, not a fix regression claim. Initial local probe used the non-existent TS create method; corrected to the existing bundle-create interface, no product changes.

The numeric semantic equality of a database value does not presently imply exact request identity. Changing SDK encoding, idempotency digests, or stored-response matching could change existing committed-key meaning and opaque Json representation. Retain existing behavior; applications moving a key across SDKs must preserve the original request representation and should not silently treat a numerically equivalent reconstructed request as an exact replay. In particular, this observed mismatch must not trigger automatic replacement with a fresh key.

| Actual log | SHA256 |
|---|---|
| native-312.log | 48c055624941f4b0fc13401e4d21c00d6c1a43f8a6faa86a64764722f0c5ceae |
| native-39.log | 0a4f0c5a88803c46a556f801112eeed5e4edd8555489608620cef2329b637465 |
| pg-residue.log | 9a271f2a916b0b6ee6cecb2426f0b3206ef074578be55d9bc94f6f3fe3ab86aa |

Private probe/actual raw receipts retained. No product code, public/default identity, generator or compatibility policy changed. Full SDK-04/RC not performed; RELEASE_BLOCKED.
