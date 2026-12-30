#!/usr/bin/env python3
"""Preview an explicit original-ID import, or emit its approval-bound SQL.

Default input is {manifest, snapshot, target:{schema,facts_digest,structure_digest}}.
Pointer mode additionally requires an independently exported source_inventory and
a complete target snapshot including PostOrder and its allocator state.
Default: JSON preview. --apply DIGEST: SQL for psql -X -v ON_ERROR_STOP=1.
--snapshot-sql takes {schema,source} and emits a read-only export query.
No connection or activation is performed by this stdlib tool. Source provenance
must be reviewed externally; copied namespace/revision claims are not proof.
Only an initialized, AIP-owned PostgreSQL schema with CACHE 1 is supported.
"""
import argparse
import importlib.util
import json
from pathlib import Path
import re
import sys

_spec = importlib.util.spec_from_file_location('post_order_manifest', Path(__file__).with_name('post_order_manifest.py'))
manifest_tool = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(manifest_tool)


def _schema(value):
    if not isinstance(value, str) or not re.fullmatch(r'[a-z_][a-z0-9_]{0,42}', value):
        raise ValueError('schema: expected a lowercase AIP schema identifier, at most 43 characters')
    return value


def _literal(value):
    return "'" + str(value).replace("'", "''") + "'"


def _json(value):
    return json.dumps(value, sort_keys=True, separators=(',', ':'), ensure_ascii=True)


def _snapshot_expr(schema, source):
    q = '"' + _schema(schema) + '"'
    source = manifest_tool._source(source)
    return f"""jsonb_build_object('version',1,'source',{_literal(_json(source))}::jsonb,
 'posts',COALESCE((SELECT jsonb_agg(jsonb_build_object('post_uuid',id::text,'published',published,
   'source_order',source_order_id) ORDER BY id) FROM {q}.post),'[]'::jsonb),
 'mappings',COALESCE((SELECT jsonb_agg(jsonb_build_object('source_id',id,'post_uuid',post_id::text)
   ORDER BY id) FROM {q}.post_order),'[]'::jsonb),
 'generator',(SELECT jsonb_build_object('last_value',last_value,'is_called',is_called)
   FROM {q}.post_order_id_seq))"""


def _pointer_snapshot_expr(schema):
    q = '"' + _schema(schema) + '"'
    return f"""jsonb_build_object('version',1,
 'topics',COALESCE((SELECT jsonb_agg(jsonb_build_object('topic_uuid',id::text) ORDER BY id) FROM {q}.topic),'[]'::jsonb),
 'posts',COALESCE((SELECT jsonb_agg(jsonb_build_object('post_uuid',id::text,'topic_uuid',topic_id::text) ORDER BY id) FROM {q}.post),'[]'::jsonb),
 'post_orders',COALESCE((SELECT jsonb_agg(jsonb_build_object('source_id',id,'post_uuid',post_id::text) ORDER BY id) FROM {q}.post_order),'[]'::jsonb),
 'post_order_allocator',(SELECT jsonb_build_object('last_value',last_value,'is_called',is_called) FROM {q}.post_order_id_seq),
 'topic_first_posts',COALESCE((SELECT jsonb_agg(jsonb_build_object('topic_uuid',topic_id::text,'post_uuid',post_id::text) ORDER BY topic_id,post_id) FROM {q}.topic_first_post),'[]'::jsonb))"""


def snapshot_sql(schema, source, first_posts_only=False):
    if first_posts_only:
        expression = _pointer_snapshot_expr(schema)
    else:
        expression = _snapshot_expr(schema, source)
    return 'SET standard_conforming_strings=on;\nSELECT ' + expression + ';\n'


def preview(request):
    manifest_tool._object(request, 'manifest snapshot target', 'request')
    target = manifest_tool._object(request['target'], 'schema facts_digest structure_digest', 'target')
    _schema(target['schema'])
    for key in ('facts_digest', 'structure_digest'):
        if not isinstance(target[key], str) or not re.fullmatch('[a-f0-9]{64}', target[key]):
            raise ValueError(key + ': expected lowercase SHA-256')
    plan = manifest_tool.preflight(request['manifest'], request['snapshot'])
    payload = {'version': 1, 'target': dict(target), 'import_plan': plan,
               'activation_authorized': False, 'source_provenance_verified': False}
    return {**payload, 'digest': manifest_tool._digest(payload)}


def pointer_preview(request):
    manifest_tool._object(request, 'pointer_export source_inventory identity_map snapshot target', 'request')
    target = manifest_tool._object(request['target'], 'schema facts_digest structure_digest', 'target')
    _schema(target['schema'])
    for key in ('facts_digest', 'structure_digest'):
        if not isinstance(target[key], str) or not re.fullmatch('[a-f0-9]{64}', target[key]):
            raise ValueError(key + ': expected lowercase SHA-256')
    plan = manifest_tool.first_pointer_preflight(request['pointer_export'], request['identity_map'],
                                                 request['source_inventory'], request['snapshot'])
    payload = {'version': 1, 'mode': 'first-posts-only', 'target': dict(target),
               'pointer_plan': plan, 'activation_authorized': False,
               'source_provenance_verified': False}
    return {**payload, 'digest': manifest_tool._digest(payload)}


def pointer_apply_sql(request, acknowledgement):
    report = pointer_preview(request)
    if acknowledgement != report['digest']:
        raise ValueError('PLAN_CHANGED: reviewed target, source export, identity map or snapshot changed')
    plan, target = report['pointer_plan'], report['target']
    schema = target['schema']
    q = '"' + schema + '"'
    snapshot = request['snapshot']
    expected = {'version': 1,
                'topics': sorted(snapshot['topics'], key=lambda row: row['topic_uuid']),
                'posts': sorted(snapshot['posts'], key=lambda row: row['post_uuid']),
                'post_orders': sorted(snapshot['post_orders'], key=lambda row: row['source_id']),
                'post_order_allocator': snapshot['post_order_allocator'],
                'topic_first_posts': sorted(snapshot['topic_first_posts'], key=lambda row: (row['topic_uuid'], row['post_uuid']))}
    body = f"""DECLARE actual jsonb;
BEGIN
 IF NOT EXISTS (SELECT 1 FROM {q}.aip_migrate_meta WHERE singleton=true
   AND facts_digest={_literal(target['facts_digest'])} AND structure_digest={_literal(target['structure_digest'])}
   AND (facts->'externalStorage' IS NULL OR facts->'externalStorage'='null'::jsonb)) THEN
   RAISE EXCEPTION 'FIRST_POST_TARGET_CHANGED';
 END IF;
 SELECT {_pointer_snapshot_expr(schema)} INTO actual;
 IF actual IS DISTINCT FROM {_literal(_json(expected))}::jsonb THEN
   RAISE EXCEPTION 'TOPIC_FIRST_POST_SNAPSHOT_CHANGED';
 END IF;
"""
    for row in plan['insert_first_posts']:
        body += f" INSERT INTO {q}.topic_first_post(topic_id,post_id) VALUES ({_literal(row['topic_uuid'])}::uuid,{_literal(row['post_uuid'])}::uuid);\n"
    body += "END;"
    return f"""BEGIN;
SET LOCAL standard_conforming_strings=on;
SET LOCAL lock_timeout='2s';
SET LOCAL statement_timeout='20s';
SELECT pg_advisory_xact_lock(1095323725,hashtext({_literal(schema)}));
LOCK TABLE {q}.aip_migrate_meta, {q}.topic, {q}.post, {q}.post_order, {q}.topic_first_post IN ACCESS EXCLUSIVE MODE;
DO {_literal(body)};
COMMIT;
"""

def apply_sql(request, acknowledgement):
    report = preview(request)
    if acknowledgement != report['digest']:
        raise ValueError('PLAN_CHANGED: reviewed target, snapshot or manifest changed')
    plan, target = report['import_plan'], report['target']
    schema = target['schema']
    q = '"' + schema + '"'
    snapshot = request['snapshot']
    # Match the SQL export's deterministic row ordering, independent of JSON key order.
    expected = {**snapshot, 'posts': sorted(snapshot['posts'], key=lambda row: row['post_uuid']),
                'mappings': sorted(snapshot['mappings'], key=lambda row: row['source_id'])}
    body = f"""DECLARE actual jsonb;
BEGIN
 IF NOT EXISTS (SELECT 1 FROM {q}.aip_migrate_meta WHERE singleton=true
   AND facts_digest={_literal(target['facts_digest'])} AND structure_digest={_literal(target['structure_digest'])}
   AND (facts->'externalStorage' IS NULL OR facts->'externalStorage'='null'::jsonb)) THEN
   RAISE EXCEPTION 'POST_ORDER_TARGET_CHANGED';
 END IF;
 IF NOT EXISTS (SELECT 1 FROM pg_sequence WHERE seqrelid={_literal(q+'.post_order_id_seq')}::regclass
   AND seqincrement=1 AND seqcache=1 AND NOT seqcycle AND seqmax=9223372036854775807) THEN
   RAISE EXCEPTION 'POST_ORDER_ALLOCATOR_UNSUPPORTED';
 END IF;
 SELECT {_snapshot_expr(schema, plan['source'])} INTO actual;
 IF actual IS DISTINCT FROM {_literal(_json(expected))}::jsonb THEN
   RAISE EXCEPTION 'POST_ORDER_SNAPSHOT_CHANGED';
 END IF;
"""
    for row in plan['insert_mappings']:
        body += f" INSERT INTO {q}.post_order(id,post_id) OVERRIDING SYSTEM VALUE VALUES ({row['source_id']},{_literal(row['post_uuid'])}::uuid);\n"
    for row in plan['link_posts']:
        body += f" UPDATE {q}.post SET source_order_id={row['source_id']} WHERE id={_literal(row['post_uuid'])}::uuid;\n"
    # Transactional restart avoids setval's non-transactional rollback behavior.
    # The approved live generator is rechecked above while holding the product
    # deployment fence; CACHE 1 prevents another listener retaining older IDs.
    body += f" ALTER SEQUENCE {q}.post_order_id_seq RESTART WITH {plan['next_id_min']};\nEND;"
    return f"""BEGIN;
SET LOCAL standard_conforming_strings=on;
SET LOCAL lock_timeout='2s';
SET LOCAL statement_timeout='20s';
SELECT pg_advisory_xact_lock(1095323725,hashtext({_literal(schema)}));
LOCK TABLE {q}.aip_migrate_meta, {q}.post, {q}.post_order IN ACCESS EXCLUSIVE MODE;
DO {_literal(body)};
COMMIT;
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__.split('\n\n')[0])
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument('--apply', metavar='DIGEST')
    modes.add_argument('--snapshot-sql', action='store_true')
    parser.add_argument('--first-posts-only', action='store_true')
    args = parser.parse_args()
    try:
        payload = sys.stdin.buffer.read(manifest_tool.MAX_INPUT_BYTES + 1)
        if len(payload) > manifest_tool.MAX_INPUT_BYTES:
            raise ValueError('input too large')
        request = manifest_tool.loads(payload)
        if args.snapshot_sql:
            if args.first_posts_only:
                manifest_tool._object(request, 'schema', 'pointer snapshot request')
                result = snapshot_sql(request['schema'], None, first_posts_only=True)
            else:
                manifest_tool._object(request, 'schema source', 'snapshot request')
                result = snapshot_sql(request['schema'], request['source'])
        elif args.apply is not None:
            result = pointer_apply_sql(request, args.apply) if args.first_posts_only else apply_sql(request, args.apply)
        else:
            result = _json(pointer_preview(request) if args.first_posts_only else preview(request)) + '\n'
    except (ValueError, RecursionError) as error:
        print(f'PostOrder import rejected: {error}', file=sys.stderr)
        return 1
    sys.stdout.write(result)
    return 0


if __name__ == '__main__':
    sys.exit(main())
