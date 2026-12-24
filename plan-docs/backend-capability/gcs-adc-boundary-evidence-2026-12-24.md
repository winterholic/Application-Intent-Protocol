# ADC GCS boundary regression, 2026-12-24

Partial source-level evidence for RT-08 / RT-05 / HTTP-03, on current main 5ec9ca4ec5193056d4878413d278890a6a6d73ff. The four original blobs exactly match that commit. These adapters are a separate trusted server bridge using an injected official-SDK-shaped client, not the native Rust GCS HMAC backend.

Observed issues:

- Node's UTF-8 encoder replaces an unpaired UTF-16 surrogate with U+FFFD. A malformed owner and a legitimate owner containing U+FFFD therefore produce the same SHA-256 namespace. Require scalar Unicode in both languages before hashing. Valid supplementary Unicode and U+FFFD remain accepted; no Unicode normalization, valid namespace migration or change in authenticated owner selection.
- A Python SDK-shaped size-driven sink may consume exactly the advertised bytes and commit without asking for EOF. The former counted reader allowed oversize source truncation, including a zero-byte declaration with data. Check EOF before returning the final declared bytes; preflight EOF for zero-byte objects. Short streams fail before returning EOF to the sink. Keep generation preconditions, timeout settings, content type and CRC32C options unchanged. Reading EOF can block on a stalled source; as documented, calling server still owns the whole-task deadline and resumable-session lifecycle. A provider that ignores requested size or commits prematurely is not modeled.

Regression controls cover malformed owners, valid Unicode scopes, newline-invalid bucket/ID/MIME, exact and empty Python streams, short streams, and oversize input under a simulated size-driven writer. Baseline Node 1 failure and Python 4 subtest failures; repaired Node 4/4 and Python 5/5 passed using the actual adapter modules and synthetic SDK-shaped fixtures. The original compatibility suites are retained.

Commands:
```
node --test product/tests/google-storage-provider.test.mjs
python -m unittest product.tests.google_storage_provider_test -v
```

No real ADC credentials, Google Cloud network calls, official SDK installation/runtime, native Rust GCS HMAC, IAM/CORS, abandoned resumable upload lifecycle, tenant permissions or CI gate exercised. No acceptance status or release promotion.
