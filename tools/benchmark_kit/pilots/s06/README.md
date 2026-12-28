# S06 public specimen catalogue pilot (preparation only)

Implement the independently authored fictional object catalogue in
[requirements.json](requirements.json) in three cumulative phases: initial
byte/metadata/tag search, configured storage migration, then editorial
publication state. Each phase retains earlier behavior except the specified
change. Data are tiny synthetic byte sequences, not actual photos.
The two deterministic fixture providers are not evidence of real provider
support. Count application glue separately from ordinary storage infrastructure.

Native mode uses the framework's normal interface; integration mode uses the
specified HTTP contract. Observe real response status rather than infer it.
The tester normalizes the native/HTTP results to the same public observation
shape. Test state starts clean per input case. The public example is an
illustration only, not the reviewer-held oracle or a real application result.

The independent reference, held-out inputs, expected trace, its hash and
mutation checks are sealed separately under reviewer custody. Keep them out
of implementation prompts and public source. Reviewers must check both
the public packet hash and private expected trace pin, execute the installed
application with held-out inputs, retain raw evidence, and compare the trace:

```sh
python3 -m unittest discover -s tools/benchmark_kit/pilots/s06 -v
python3 tools/benchmark_kit/pilots/s06/acceptance.py \
  --expected /reviewer/expected_trace.json --expected-sha256 REVIEWER_PIN \
  --actual /reviewer/actual.json --phase change2 --mode integration
```

The runner rejects empty, missing, duplicate, extra, malformed or mismatching
observations, checks returned bytes against SHA-256 and preserves the fixed
denominator. A mismatch report identifies fields but never discloses private
expected values. Ordinary publication state is a listing rule, not an access
control probe. No actual product execution, framework comparison, real
storage provider, cost, target or release approval is claimed.
