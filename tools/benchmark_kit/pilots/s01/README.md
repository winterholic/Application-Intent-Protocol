# S01 public discussion-board reference (draft preparation only)

This deterministic standard-library Python reference covers the public S01 domain phases, without changing the registered six assertion IDs or the global denominator. It is not an AIP application, a real server, an independently approved benchmark result, or a private held-out oracle.

- Initial: create a discussion topic, append replies in submission order and record a moderation resolution.
- Change 1: archive only resolved topics, list archived topics, preserve reply history.
- Change 2: project current author labels using stable identities, including archived topics, without rewriting reply history or changing order.
- Provisional public assumptions: stable caller-supplied IDs, exact original create/reply replay (returns current view), conflict on changed payload or posting after resolution, sorted archived IDs, labels are business data only, and HTTP status codes are expected mappings, not observed transport results.

The input is a JSON object with schema_version 1 and cases, each containing case_id, phase and operations. Every operation has a unique request_id, kind and the fields in reference.py. The output contains one observation per operation for each selected mode. Earlier returned views are snapshots; later label changes do not retroactively change the trace.

Run the public controls from repository root:

    python3 -m unittest discover -s tools/benchmark_kit/pilots/s01 -p test_reference.py

Run the reference with a public input:

    python3 tools/benchmark_kit/pilots/s01/reference.py --input PATH --mode both

The reviewer must independently define and pin the actual acceptance traces, validate the real AIP and comparison implementations, and assess the provisional assumptions before scoring. No product/runtime, authorization, persistence, transport, performance or release claim follows from these five local tests.
