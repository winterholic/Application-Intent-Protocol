# S07 public community center grant review pilot (draft preparation only)

The independently authored [public packet](requirements.json) specifies a fictional application and two-step quorum, pending reviewer-label reassignment, and logical due-step resumption after fixture restart. All six registered S07 assertions and the 60 global acceptance IDs remain unchanged. Choices of two distinct steps, label matching as a domain rule, per-application review IDs, replay rules and due-tick semantics are explicit provisional pilot assumptions, not new public product or hidden benchmark contracts.

`reference.py` is a pure standard-library journal/reference reducer, not an AIP implementation. It appends committed create/review/reassign/resume events and reconstructs views by serializing and replaying the journal after an explicit harness restart. The logical clock remains test fixture input. This models expected observations only: not actual Worker execution, persisted database, process restart, scheduling, authorization, credentials or external HTTP. Integration status is the expected mapping; a future actual implementation must capture its own responses. `public_example_output.json` is an illustrative reference-generated trace, not a sealed oracle; separate manual state/event-count/history assertions verify behavior independently.

```sh
python3 tools/benchmark_kit/pilots/s07/reference.py \
  --input tools/benchmark_kit/pilots/s07/public_example_input.json --mode both
python3 -m unittest discover -s tools/benchmark_kit/pilots/s07 -p test_reference.py
python3 tools/benchmark_kit/pilots/s07/acceptance.py \
  --expected /reviewer/approved-expected.json --expected-sha256 REVIEWER_PIN \
  --actual /reviewer/observed-selected-trace.json --phase change2 --mode integration
```

The comparator requires an exact pinned expected trace and nonempty selected denominator, validates observation shapes and types, reports mismatch location/fields rather than expected values, and preserves the denominator for missing or malformed actual output. All public fixture/assignee labels are synthetic business data. Any private held-out inputs, expected outputs, acceptance mutation corpus and real application/Worker restarts must be owned and verified independently by the reviewer; the public packet must not substitute for those.
