# SDK-02 / AI-01 / DX-03 / RC-01 — nested public declaration contract and executable task map

Base `634313093c462e3e36cf92f1b133c239a45608e9`; implementation candidate `568c8f19c6739dcc2ab298e01a4fbbf6a890ab8b`. Incremental work; no acceptance promotion.

## Changes
- Embed the original public declaration JSON Schema in both caller SDKs, synchronized by a checked generator. Validate resource, scalar, operation and workflow nesting according to the existing schema and retain the prior operation-level guards. No external SDK dependency or schema version change.
- Generator rejects unsupported schema keywords, references and unsupported unique item/constant forms. It is a deliberately limited interpreter for the checked-in schema, not a general JSON Schema library. Constraints absent from the source schema and actual authorization are not proven by this validation.
- A compact shared corpus (42 cases, 4 accepted and 38 rejected) covers valid mixed/empty/recursive catalogs and malformed resource, field, workflow, extension and operation shapes. It is consumed by the portable TS/Python parity suite and the reference Draft 2020-12 schema test. Correct the old read fixture to include the required descriptor fields.
- RC-01 planner preserves all task titles, acceptance and verification criteria in an ID-keyed task map, with existing statuses, dependency information and work batches. Missing metadata fails; no state is changed.

## Actual executed scope
- The exact new TS matcher was copied from the candidate into an isolated local file, fingerprinted against the connector text (length 2756, FNV-1a 12b5313a), compiled with `tsc --strict --target es2022 --module commonjs` and run against the 42 cases on Node 22.16.0: 42/42.
- Exact Python matcher (length 3386, FNV-1a ef2d1e57) and the same schema and compact corpus were checked in Python 3.13.5: 42/42. Independent reference validator jsonschema 4.26.0, Draft 2020-12: 42/42. Schema and corpus serialized fingerprints match the connector source (b4cfbec8 and 57d4fe0b). These non-cryptographic fingerprints are copy consistency checks, not provenance.
- Compared embedded schema text with the fixed source; both match. Executed the task metadata/map helpers in the connector JS isolate on all 103 current checklist rows; exact criteria retained, empty criterion rejected. The full queue subprocess and regression suite have not been executed in a complete checkout.
- Network DNS to GitHub is unavailable in the local sandbox, and cargo is absent. No real service, Rust build, installed SDK, full checkout tests, hosted CI or independent review was run in this turn. The strict schema could surface additional producer/schema drift; execute the existing real CLI schema tests and SDK service parity on both wires before acceptance.

No DONE increments, release changes or published artifacts. Next: portable/full verification, real producer and installed SDK tests, independent review.