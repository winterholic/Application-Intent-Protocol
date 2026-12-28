# PHI-02 independent reviewer comparison — 2026-12-28

Post-hoc comparison of two separately sealed independent submissions; no original score edited, no execution or new evidence introduced. Frozen source remote a384cdbbc97fce697b51aa6b6253894484e02d28, tree 81cd6bebafc675b99dae4515247334746f6cbe23; preregistration remote 854316fdc7c49e5c887bf2dbc7dc7e3a60292c0f, blob f390ee238b3ab8d66b5f15462bd54711da79a00b. Both reviewers cite these same pins. A submission SHA-256 9d4a5934f823f3ad3fdcb8a29c62921c5cf1df716aa6bf4b948b269ae7085e16; B a3908c43cc91cd223e812dd2b091dcd35c115dc8669ea2af223acac0a1cdd883; both independently rehashed before comparison. Compare all 12 preregistered cases in original order, no substitutions.

## Original classifications

For all rows, both original attained UX fields are UNKNOWN, and both fixed family labels agree. P = PARTIAL, U = UNSUPPORTED; C = EXTERNAL_COMMON, ? = UNKNOWN, N = NONE, M = MANAGED_EXTENSION, G = EXTERNAL_APP_GLUE, X = MIXED. Candidate UX is separate from attainment. The candidate wording below retains the meaningful qualification rather than treating target examples as attained.

| ID | Family | Attained A/B | Evidence A/B | Candidate UX A | Candidate UX B | Infrastructure A/B | App work A/B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| R01 | Ordinary | ?/? | P/P | UX0 direct declared action; UX3 explicit composition | UX3 | C/C | N/N |
| R02 | Ordinary | ?/? | P/P | UX3 | UX3 | C/C | N/N |
| R03 | Ordinary | ?/? | U/U | None; target UX1 only | None | ?/C | G/G |
| R04 | Ordinary | ?/? | P/P | UX1 | UX1 | C/C | N/N |
| R05 | Ordinary | ?/? | P/P | UX4 | UX4 | C/C | M/M |
| R06 | Ordinary | ?/? | P/P | UX5 external option-A sample | UX5 | C/C | G/G |
| R07 | Variant | ?/? | U/U | None; target UX2 only | None | ?/C | G/G |
| R08 | Variant | ?/? | U/U | None; client UX1 opt-in only, target UX2 | None | C/C | G/G |
| R09 | Variant | ?/? | P/P | UX4 (graph UX3, notification wrapper UX4) | UX4 | C/C | M/M |
| R10 | Variant | ?/? | U/U | None; target UX2 design only | None | C/C | ?/M |
| R11 | Special | ?/? | P/P | UX4 | UX4 | C/C | M/M |
| R12 | Special | ?/? | P/P | UX5 (UX4 integration + external special logic) | UX5 | C/C | X/X |

Agreement (fixed denominator 12, not excluding unknown): family 12/12, attained UX 12/12, evidence status 12/12, infrastructure 10/12 (R03/R07 differ), app-authored responsibility 11/12 (R10 differs). Candidate UX exact text match 4/12 (R02, R04, R05, R11). When qualifications are separated from categorical candidate value, 11/12 agree unambiguously: R03/R07/R08/R10 none, R06/R12 UX5, R09 UX4; R01 has two alternative levels in A vs one dominant level in B. Report the distinction, not artificial 12/12 candidate agreement. Shared UNKNOWN is agreement on absent complete observation, not an acceptance pass.

## Reasoned reconciliation on pinned evidence only

- **R01 candidate UX:** Both cite current native dependent create/transition/replay and separate rule/stock evidence; neither observes the exact complete compound loan and numeric quantity change with typed result. Under fixed material-requirement rule, UX0 describes default atomicity and validation; explicit reuse/composition across actions is the evidenced candidate path. Reconcile candidate UX3 (UX0 component noted), retaining A's alternative. Attained remains UNKNOWN/PARTIAL.
- **R03 and R07 infrastructure:** B labels common backing infrastructure EXTERNAL_COMMON; A labels UNKNOWN because no supported first-party session implementation or chosen backing infrastructure exists. The pinned product SUPPORT and IDP runbook distinguish supported JWT/IdP option from the required first-party session. A third-party IdP can be common infrastructure for a different supported path, not evidence for the required session. Use UNKNOWN for the fixed complete requirement; retain B's conditional common-infrastructure observation. Both agree a session-specific app would need to author currently missing lifecycle behavior, and no complete external session alternative is proved. Attained remains UNKNOWN/UNSUPPORTED, no UX5 inference.
- **R10 app work:** B assigns MANAGED_EXTENSION based on a conceivable Json plus extension validation workaround. A classifies UNKNOWN because neither the supported storage/limits documents nor current List I/O-only SDK tests establish a complete persisted typed bounded collection or bound-only change; several possible workarounds differ in app responsibility. Preregistered rule prohibits picking an unproved workaround. Use UNKNOWN for actual app path, note B's conditional managed validation possibility and the definite native typed storage gap. Attained remains UNKNOWN/UNSUPPORTED.
- R06 and R09/R12 candidate wording differs but not level: historical typed external route mapping is UX5 candidate, managed notification wrapper is UX4 candidate despite UX3 workflow graph, special external calibration algorithm is UX5 candidate despite an optional managed integration adapter. The cited historical receipts and current component checks do not establish the exact full fixed observations. R08's permitted SDK cache opt-in does not establish a 120-second declared policy; no complete supported candidate. No ordinary UI/provider request or external operation was performed.

## Reconciled illustrative distribution

| Family | Denominator | Attained UX0–5 | UNKNOWN attainment | PARTIAL | UNSUPPORTED |
| --- | ---: | ---: | ---: | ---: | ---: |
| Ordinary | 6 | 0 | 6 | 5 | 1 |
| Variant | 4 | 0 | 4 | 1 | 3 |
| Special | 2 | 0 | 2 | 2 | 0 |
| Total | 12 | 0 | 12 | 8 | 4 |

Verified complete observations 0; documented-only 0; separate unknown evidence-status 0. Candidate levels (not attainment): UX1=1, UX3=2, UX4=3, UX5=2, none=4, UX0/UX2=0 as dominant candidate. Infrastructure EXTERNAL_COMMON=10, UNKNOWN=2. App responsibility NONE=3, MANAGED_EXTENSION=3, EXTERNAL_APP_GLUE=4, MIXED=1, UNKNOWN=1. Candidate labels are provisional paths constrained by the documented product and component receipts. The observed partial paths are real: the default atomic/native compose, typed ordinary relational read and common file store components are not zero-function claims. But ordinary session issuance/lifecycle, named REST glue and ordinary confirmation job wrappers remain expression debt; cache duration and typed stored collection are concrete variant gaps. Special managed heuristic and external device service are legitimate candidate UX4/5 uses, not automatic native support or a reason to recategorize ordinary requirements. Actual current worker/provider delivery, complete compound cases and unimplemented native support remain individually tracked.

## Acceptance recommendation

Canonical PHI-02 asks for representative ordinary/variant/special requirement classification by UX0–5, distinguishing infrastructure and external app, and comparison of the same cases by two reviewers. The preregistration fixes families, denominator, unknown scoring and evidence rules; both independent submissions cover all 12 and this comparison preserves and resolves every categorical discrepancy without introducing new proof. The documentary acceptance criterion is therefore fulfilled, **recommend DONE for PHI-02 only after the exact preregistration, both unchanged submissions and this complete comparison are staged/pinned and the checklist row's evidence record includes their paths and exact SHA**, independent review, limitations, next action and dependencies per standard. The classifications document actual unknown attainment rather than manufacturing UX0–5 evidence. PHI-02 completion is not completion of any of the sampled capability rows or formal benchmark G6, productivity, provider runtime, RC, or release approval. No score or feature status was changed in this review.
