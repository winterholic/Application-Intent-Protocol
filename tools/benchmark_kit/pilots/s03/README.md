# S03 public workshop roster draft

All six public S03 IDs remain unchanged. Initial: two organizations, typed roster scoped by an ordinary member identity. Change 1: promote a member to planner without changing the organizer or unrelated organization. Change 2: move a team between departments within one organization while retaining team and member identities.

Provisional fixture assumptions: ASCII stable caller-supplied IDs, one membership per person per organization, globally unique member/team/department IDs, department and team setup actions, planner promotion from member only, current-state exact replay, deterministic ID order. Cross-organization lookups return NOT_FOUND. This is ordinary business-data filtering, **not an authorization or security test**. Integration HTTP statuses are expected mappings, not observed requests. The shared draft helper and reference use no dependencies; Node 18+.

Run: `node --test tools/benchmark_kit/pilots/s03/test.mjs`. Example input is public, not a holdout. No real application, storage, network, comparative benchmark, reviewer acceptance or release gate was executed. Reviewer must approve assumptions and independently seal reference traces and private tests. Local pure JS execution of the exact control functions: 24 assertions, 6 case/mode rows, 100 observations; actual Node test runner not invoked here.

## Reviewer-side comparator

`node tools/benchmark_kit/pilots/compare-public-draft-cli.mjs --domain s03 --phase initial --mode native --expected /reviewer/expected.json --expected-sha256 REVIEWER_PIN --actual /reviewer/actual.json` compares exact ordered observations to the independently pinned expected bytes; supply only the selected phase/mode in the actual file. The public reference is not the private oracle. Actual transport statuses must be captured from the application's interface, not inferred from expected business outcomes. The comparator never returns private expected field values. Run `node --test tools/benchmark_kit/pilots/compare-public-draft.test.mjs` for public negative controls.
