# FlaskBB 2019 AIP porting track

## Settings fixture upgrade (G-15)

After applying the definition through the normal service migration procedure, run the authenticated settings updater with the official Python SDK installed:

```sh
export AIP_FLASKBB_ADMIN_TOKEN='<activated admin or super-mod access token>'
python3 porting/flaskbb/seed/upgrade_settings.py --url http://127.0.0.1:58081
# Explicitly restore existing values from the pinned fixture:
python3 porting/flaskbb/seed/upgrade_settings.py --url http://127.0.0.1:58081 --force
```

Only the pinned `settings` fixture is accepted. The default adds missing groups and settings and preserves operator edits; `--force` also replaces changed fields. Existing unrelated rows remain. Groups commit before settings so generated IDs can be resolved; an interrupted run can have partial progress, as upstream can. Any refusal or unconfirmed write exits nonzero. For an unconfirmed write, preserve the printed key/request and resolve it using the SDK before rerunning. The command reads its token from the named environment variable (`--token-env`), never from a command argument. Existing transition audit records cover edits; creates retain the product's current no-create-audit limitation. Linux focused run `42129502839` at `4d42e27` passed the three real HTTP/PostgreSQL tests for settings additions, force, reruns, permissions, audit and migration preservation. This verifies the settings fixture path; the full port remains open.

This track keeps the original FlaskBB source snapshot under `upstream/` and does not edit it. Read [the source decision](../../plan-docs/porting/FLASKBB-SELECTION.md), then [status](STATUS.md) and the forthcoming [full inventory](INVENTORY.md).

To build and run the upstream baseline, see the commands recorded in `STATUS.md` after the first actual run. All users, data, credentials, service ports, and databases are test-only and isolated. This application is not the FaceReview port and does not close its open WBS.

`runtime/aip-introspect.json` uses only test configuration and a no-key JWKS file. `tests/aip-read.test.mjs` creates its own ephemeral RSA key/JWKS, database schema and principal mapping per run; the empty fixture JWKS is not an identity provider and cannot authenticate a user.

## Isolated port tests

Tests require the same explicit `AIP_TEST_DATABASE_URL` used by the main test harness: a database named `aip_test_*`, an explicit user and a non-default port. No DB URL is inferred. A legacy `AIP_FLASKBB_TEST_DATABASE_URL`, if set, must be identical. `PG*` environment fallbacks are rejected before any fixture is created.

For a new, run-owned Compose fixture, choose an unused `FLASKBB_FIX_PG_PORT` and a unique Compose project name, start only `aip-postgres`, then source `tests/env.sh`. The fixture database is `aip_test_flaskbb`; this change does not rename or modify an existing database. The upstream `flaskbb_baseline` database stays separate. CI uses its own disposable PostgreSQL database rather than a local fallback.

The two live UI suites (`aip-read.test.mjs`, `features.test.mjs`) also require `AIP_FLASKBB_TEST_PYTHON` to point to a Python environment owned by that run. Install `ui/requirements.txt` there. A historical Mac temporary venv is never selected implicitly. CI creates its environment under `RUNNER_TEMP`. `mail-jobs.test.mjs` requires an explicit loopback `AIP_FLASKBB_TEST_MAILPIT_URL`; CI owns its Mailpit service and removes it after the job. Tests stop only their child processes, drop their application and derived infrastructure schemas, and remove their own temporary directories. A cleanup failure fails the suite.

All suites that parse `app.aip` require `AIP_BINARY` to name the CLI built from the current checkout. They never fall back to `target/debug/aip`, which can be a stale host binary with an older grammar.

## Source-order import preflight (G-6)

Focused Linux run [42139333310](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/42139333310) at `46e33d3` verified Topic pointer updates during native publish and strict Topic unhide restoration, including first-post visibility metadata, nullable Topic author, older/equal dates, missing Forum pointer and replay/denial preservation. It also verified server-selected effect targets and rollback on missing selection through apply, bundle and compose. The follow-up [42141043631](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/42141043631) at `a695d40` passed compiler 4, generated-reference 21, selected-target PG 1 and app HTTP/PG 13 tests, including five Topic.hide boundaries for pre-state ordering, NULL pointers and first-post metadata. The next [42154597803](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/42154597803) at `92a3016` passed compiler 4, generated-reference 21, PG 1 and app HTTP/PG 23 tests. Its nine Topic.delete cases verify conditional Forum recalculation, actor-dependent hidden Post candidates, pointer preservation and maximal-date tie membership. The expanded [42155532950](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/42155532950) at `4873f03` passed import Python 5, compiler 4, generated-reference 21, selected-target PG 1, app HTTP/PG 25 and UI host 27 tests. This includes actual SDK/UI topic and reply persistence and readonly write denial after removing the redundant Topic.bump from the already-atomic Post.publish path. Its synthetic last-post regression does not establish upstream Post hide/unhide/delete ordering or retention parity. Post hide/unhide/delete source parity, physical retention and complete port coverage remain open.

`seed/post_order_manifest.py` checks the explicit source `Post.id` ↔ public UUID mapping before a future PostOrder import. It emits an offline plan only. Focused Linux run `42133821900` at `cf90975` verified the additive PostOrder schema upgrade, native publish/replay/denial/legacy allocation fence, and fresh welcome installation using the same server allocator. Focused run `42136991305` at `209b8bd` additionally verified the explicit historical import SQL emitter, shared writer fence, reviewed live snapshot checks, transactional sequence restart/rollback and subsequent native allocation. Actual source provenance/freshness, full live catalog drift and source-equivalent projection activation remain unverified; the offline digest is not migration approval. This initial-import check also supports exact replay before native allocation is enabled.

Pass a JSON object with `manifest` and `snapshot` on stdin:

```json
{
  "manifest": {
    "version": 1,
    "source": {"namespace": "source-export-name", "revision": "0885238df7c54826adda8cfbe8a831e846e2cb64", "high_water": 80},
    "posts": [{"source_id": 42, "post_uuid": "00000000-0000-4000-8000-000000000001"}]
  },
  "snapshot": {
    "version": 1,
    "source": {"namespace": "source-export-name", "revision": "0885238df7c54826adda8cfbe8a831e846e2cb64", "high_water": 80},
    "posts": [{"post_uuid": "00000000-0000-4000-8000-000000000001", "published": true, "source_order": null}],
    "mappings": [],
    "generator": {"last_value": 1, "is_called": false}
  }
}
```

```sh
python3 porting/flaskbb/seed/post_order_manifest.py < verified-export.json
PYTHONDONTWRITEBYTECODE=1 python3 -W error::ResourceWarning -m unittest porting.flaskbb.tests.test_post_order_manifest -v
```

The source namespace identifies the original database/export, not merely the upstream code revision. `high_water` is the original allocator high-water, including IDs of deleted posts; the current maximum live row ID is insufficient. A verified exporter must capture this metadata and every target post (including hidden/deleted tombstones and drafts) plus both directions of any existing mapping. The example's numbers are synthetic. Matching metadata proves consistency of the supplied exports, not their authenticity, completeness or freshness relative to a live DB.

The checker rejects duplicate source IDs/UUIDs/JSON keys, source metadata mismatch, missing published posts, unknown targets, reassigned or dangling mappings, inconsistent reverse links, unknown fields and exhausted signed-int64 generators. Drafts cannot be assigned an imported ID. It keeps explicit source ordering even when UUID or timestamp ordering differs, proposes only missing mappings/links, and never proposes a generator floor below the source high-water or its exported current value. Sorted input digests bind the full exports to the plan; `activation_authorized` is always false. A future executor must revalidate under the product writer fence and retain the existing migration/rollback safeguards from [the G-6 contract](PRODUCT-GAPS.md#g-6-후속-결정--공개-uuid--내부-postorder-2026-10-30).

## Existing duplicate mailbox copies (WBS 7.5.5)

`unique user, shared_id` prevents two copies for the same mailbox; the sender and recipient may each retain one copy. An existing source database needs the corresponding physical unique constraint before external adoption. AIP must refuse the missing constraint and must not silently create it or delete data.

Before adding the constraint, keep a restorable snapshot and inspect duplicates in a read-only transaction against the source table from the external mapping:

```sql
BEGIN READ ONLY;
SELECT user_id, shared_id, count(*) AS copies, array_agg(id ORDER BY id) AS conversation_ids
FROM legacy_app.conversation
GROUP BY user_id, shared_id
HAVING count(*) > 1;
ROLLBACK;
```

Replace `legacy_app` with the actual mapped source schema. This inspection does not read message bodies. Any duplicate group blocks adoption. Keep every conversation id and its message links while the application owner decides the correct correspondence between mailbox copies. Blindly deleting one copy, merging messages, or generating a new `shared_id` for one side can destroy the sender/recipient pairing and is not an automatic migration.

Apply an approved repair to an isolated restored copy first, check both mailbox histories and message authors, then verify zero duplicate groups and create the physical unique index with the database owner. Failure to create the index leaves source rows intact. Re-run external adoption planning after the source constraint exists. The inspection never repairs an existing source; automated regressions use only synthetic schemas owned by their test run.

### Historical import SQL emitter

`seed/post_order_import.py` accepts `{manifest, snapshot, target}` where target is `{schema, facts_digest, structure_digest}` from the initialized AIP-owned deployment. `--snapshot-sql` accepts `{schema, source}` and emits a read-only snapshot query. Run the default preview on the complete reviewed request, then use `--apply <that-preview-digest>` to emit transactional SQL for `psql -X -v ON_ERROR_STOP=1`. The tool does not connect or activate a deployment. Review source provenance separately; output flags remain false. Only a server-owned PostgreSQL allocator with CACHE 1 is supported. The approval binds the exact pre-import snapshot; a consumed approval is refused rather than resetting an allocator after new native writes. A changed snapshot requires a new review. The migration marker check does not certify the entire live catalog.
