# BIZ conditional effect match timing: decision pending

**BLOCKED_DECISION — existing successful write semantics.** This is not an
authorization to redirect updates, revise default semantics, or change the
public grammar. See [actual independent baseline](../1.0-product-standard/evidence/BIZ-conditional-effect-match-state-2027-01-01.md).

The SDK documentation describes a conditional transition effect as reading
its start-state targets and values. Actual managed PostgreSQL currently
selects eligible parents and assignment values from their pre-transition
state, but builds an effect `where` comparison using the updated parent.
When a parent moves lane 1→2 and points 3→1 while an eligible conditional
effect adds points to child rows with matching lane, the lane 2 child receives
the old three points; the lane 1 child receives nothing. This behavior is
confirmed by real generated TS/Python and direct SQL on both ID wire modes.

Changing the existing default matching point would redirect a successful
write to a different business row for deployed definitions, affecting
stored data and replay expectations. Therefore this is a real documented
semantics discrepancy, not a request to silently normalize old behavior.

Options for owner decision:

1. Preserve the current deployed match timing. If the current behavior is
   intentionally desired, explicitly document and test the split between
   pre-state guard/value and post-state target matching; the earlier broad
   documentation claim should be reconciled by an explicit decision.
2. Prefer a deliberate future explicit/versioned matching-timing contract:
   preserve old definitions and canonical fingerprints; new chosen semantics
   capture pre-transition match values and lock/validate the same exact
   parent/child pairs using existing transaction, authority, and range checks.
   Specify migration/compatibility and both adapter parity before implementation.
   Do not select a new grammar or version yet.

Recommendation: option 2 if the desired general product model is uniform
pre-state conditional effects. Preserve current behavior until the product
decision and compatibility plan are established. PostgreSQL managed baseline
is actual; adopted/MySQL behavior was not executed for this diagnostic.
MySQL source appears to snapshot guard/ordinary assignment projections, not
match values, but this is source observation only, not runtime proof.

BIZ-01/BIZ-04/DATA-06 remain open. No checklist status promotion.
