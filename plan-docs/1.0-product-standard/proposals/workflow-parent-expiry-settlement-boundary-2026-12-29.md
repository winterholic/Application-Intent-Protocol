# Workflow parent hard-expiry versus child-settlement boundary (decision required)

Scope: existing PostgreSQL coordinator and generic job expiry, inspected at formal stage `cd6ed2bbf34e0ab9d898434ff83c628b49e91a94`. This is a source review, not a new runtime result or an acceptance status change.

## Existing behavior and why not change it silently

- `crates/aip-execution/src/jobs.rs::claim_scoped` takes an expiry sweep across queued/running/cancel-requested job rows. A workflow parent also holds a marker lease with its workflow expiry as its run/attempt/lease deadline.
- `crates/aip-execution/src/workflow.rs::stop_plan` requests cancellation of dispatched children and reports the workflow finish only when no child remains dispatched.
- `workflow::Store::finish` explicitly documents that a parent already made terminal by the expiry sweep is left as it is; it updates the parent only while its workflow marker lease is still active. The separate workflow row continues to settle.
- The existing workflow-store regression verifies that even an expired marker is not taken over by a worker. It does not assert that a hard-expired parent stays nonterminal until children settle.

This is a real distinction between the visible parent job deadline and the coordinator's eventual completion of child settlement. It may be an intentional hard public timeout. Changing it would alter an existing lifecycle observable, so this package does **not** change the expiry sweep, deadlines, retention, cancellation or public status.

## Decision to make before expanding this contract

1. Keep the existing hard parent expiry and explicitly document that its coordinator still drains children independently, with a suitable way to observe settlement if needed.
2. Make the workflow parent remain nonterminal while children settle even after its declared expiration, with a precisely bounded cancellation/unknown outcome and an explicit compatibility decision.

Neither direction is approved by this source review. Before either change, use an isolated real PostgreSQL test that independently records parent and child state through expiry/cancel, restart and retained/unknown effects, and compare the actual MySQL coordinator in its supported environment. No Worker/provider or release gate is implied here.
