// Required business scenarios, pinned independently of process stdout.
// Update deliberately when adding/removing scenarios; a passing test count is not support approval.
export const requiredScenarios = {
  "saas/ts": [
    "session-actor-binding",
    "tenant-read-isolation",
    "field-policy-email",
    "admin-creates-project-member-cannot",
    "member-creates-task-with-relations",
    "partial-update-keeps-omitted-fields",
    "optimistic-lock-conflict-then-retry",
    "idempotent-replay-single-effect",
    "state-transitions-and-role-guards",
    "role-negatives",
    "cross-tenant-negatives",
    "one-to-many-traverse-and-aggregate-count",
    "cursor-pagination-with-filter-and-sort",
    "archive-cascade-and-state-guard",
    "delete-transition-admin-only",
    "stored-tenant-columns-consistent"
  ],
  "saas/py": [
    "tenant-read-isolation+field-policy",
    "create-relations-and-role-guard",
    "partial-update-optimistic-lock",
    "idempotent-replay-single-effect",
    "transitions-and-role-guards",
    "cross-tenant-negatives",
    "aggregate-cursor-delete-cascade"
  ],
  "community/ts": [
    "draft-visibility-author-only",
    "draft-to-published-bulk-transition",
    "moderation-hide-restore",
    "edit-optimistic-lock-on-post",
    "views-counter-replay",
    "comments-relations-and-count",
    "count-vs-sum-visibility-contract",
    "filter-sort-cursor-feed",
    "offset-pagination-on-comments",
    "budget-and-cursor-guard-negatives",
    "board-published-count-aggregate",
    "moderation-revokes-public-comment-paths-and-restores-visible-only"
  ],
  "community/py": [
    "draft-publish-hide-restore-lifecycle",
    "views-counter-and-cursor-feed",
    "comments-offset-aggregates-count-vs-sum"
  ],
  "orders/ts": [
    "declarative-fixed-decrement-takeOne",
    "workaround-place-order-and-lines-then-confirm",
    "workaround-idempotent-replay-no-double-decrement",
    "workaround-insufficient-stock-rolls-back-all-lines",
    "workaround-empty-order-rejected-and-orphan-left",
    "ownership-other-buyer-cannot-place",
    "workaround-concurrent-orders-never-oversell",
    "workaround-price-forgery-is-accepted"
  ],
  "orders/target-a": [
    "A1-bundle-refs-atomic-order-lines-and-input-take",
    "A2-insufficient-stock-rolls-back-order-lines-and-earlier-take",
    "A3-ref-to-missing-product-leaves-no-orphan-order",
    "A4-replay-returns-created-ids-and-decrements-once",
    "A5-input-validation-before-and-inside-transaction",
    "A6-price-forgery-unit-price-blocked-total-still-client-asserted",
    "A7a-concurrent-orders-lines-first-exact-success-count",
    "A7b-concurrent-orders-take-first-exact-success-count"
  ],
  "teamdocs/ts": [
    "D1-orgs-visible-by-membership-not-by-actor-column",
    "D2-membership-admin-adds-member-only-owner-promotes",
    "D3-draft-visibility-owner-admin-only-published-to-members",
    "D4-multi-org-user-role-is-per-org",
    "D5-share-view-edit-revoke-and-no-cross-org-share",
    "D6-field-restriction-note-and-email",
    "D7-relation-read-and-aggregate-respect-visibility",
    "D8-leave-and-remove-membership-revokes-access",
    "D9-org-removal-revokes-grants-without-affecting-other-org-admin",
    "D10-share-downgrade-removes-write-but-preserves-read"
  ],
  "storefront/ts": [
    "S0-json-extension-input-round-trip",
    "S1-checkout-multi-line-server-total-and-exact-stock",
    "S2-input-validation-leaves-no-trace",
    "S3-insufficient-stock-on-second-line-rolls-back-everything",
    "S4-same-key-replay-decrements-once",
    "S5-payment-double-confirm-amount-match-and-atomic-ledger",
    "S6-state-machine-roles-and-visibility",
    "S7-cancel-restores-stock-exactly-once-and-only-before-shipping",
    "S8a-concurrent-checkouts-never-oversell",
    "S8b-concurrent-double-cancel-restores-once",
    "S8c-concurrent-duplicate-payment-callback-pays-once",
    "S9-field-limits-and-staff-only-restock",
    "S10-direct-create-cannot-forge-total-paid-state-or-lines",
    "S11-unreserved-lines-cannot-mint-stock-and-zero-total-checkout-is-sealed",
    "S12-cancelled-order-late-payment-is-atomic-and-private"
  ],
  "calibration/ts": [
    "C1-principal-and-reference-boundary",
    "C2-row-and-field-visibility",
    "C3-concurrent-unique-slot-one-winner",
    "C4-atomic-bundle-rolls-back-before-duplicate",
    "C5-idempotent-create-replay-and-body-mismatch",
    "C6-partial-edit-and-stale-version",
    "C7-role-and-state-guarded-lifecycle"
  ],
  "orders/target-b": [
    "B1-server-priced-total-and-atomic-create-take",
    "B2-insufficient-stock-rejected-nothing-left",
    "B3-forgery-paths-closed",
    "B4-replay-same-key-one-order",
    "B5a-two-concurrent-extension-orders-invariants",
    "B5b-six-concurrent-extension-orders-invariants"
  ]
};
