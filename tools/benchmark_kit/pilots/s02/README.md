# S02 public garden order pilot (draft preparation only)

This neutral [public requirements packet](requirements.json) elaborates the existing S02 registry assertions in three cumulative phases and both modes. Its fictional unit uses integer cents; no real money, payments, provider, delivery or credential is involved. Defined catalogue, atomic two-line reservation, quantity-tier half-up line discount, synthetic confirm/decline and one-line preterminal cancellation are intentionally concrete public-pilot assumptions, **not** ratified hidden-test/product rules. A reviewer must adjudicate them before sealing a real benchmark. The registry's six S02 IDs and 60 global assertion denominator remain unchanged.

`reference.py` is a deterministic, independent standard-library state model. It consumes the public input fields only, computes expected normalized observations by exact integer reservation accounting, and does not execute AIP or any application. In integration mode it emits the **expected** HTTP status mapping, not observed HTTP. `public_example_output.json` is a generated illustrative trace; it is not a sealed independent expected corpus. The independent test suite includes hand-calculated amounts and stock conservation checks in addition to this generated trace.

```sh
python3 tools/benchmark_kit/pilots/s02/reference.py \
  --input tools/benchmark_kit/pilots/s02/public_example_input.json --mode both
python3 -m unittest discover -s tools/benchmark_kit/pilots/s02 -p test_reference.py
python3 tools/benchmark_kit/pilots/s02/acceptance.py \
  --expected /reviewer/approved-expected.json --expected-sha256 REVIEWER_PIN \
  --actual /reviewer/observed-selected-trace.json --phase change2 --mode integration
```

The comparator requires a fixed expected hash and a nonempty selected phase/mode. It validates observed JSON shape and types and counts every expected case/observation, including when actual output is absent or malformed. Reported mismatches identify case/index/field names rather than exposing expected values. Integration actual receipt must come from a real approved application run, not the reference model. No sealed inputs, actual comparison, provider or runtime/HTTP proof in this packet. Do not give any future reviewer-held expected corpus to implementers, and do not treat this illustrative reference or generated public outputs as benchmark completion.
