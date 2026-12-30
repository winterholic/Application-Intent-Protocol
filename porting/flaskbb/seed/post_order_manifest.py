#!/usr/bin/env python3
"""Validate a FlaskBB source-ID/UUID import against an exported target snapshot.

Read {"manifest": ..., "snapshot": ...} from stdin; emit a deterministic offline
plan or exit 1 without a plan. No DB connections, SQL, files, sequence changes,
writer-fence acquisition or activation are performed. The snapshot and source
metadata must come from a verified export: matching claims do not prove their
provenance or freshness. Revalidate under the product writer fence before apply.

All published posts, including hidden/deleted tombstones, need explicit source
IDs. Drafts are excluded. UUID/date order never supplies a missing source ID.
This is the preflight for initial import (or exact replay before native writes),
not a tool to append a second source namespace to an already active allocator.
"""
import argparse
import hashlib
import json
import re
import sys
import uuid

MAX_INT64 = (1 << 63) - 1
MAX_ROWS = 100_000
MAX_INPUT_BYTES = 16 * 1024 * 1024


def _object(value, keys, label):
    if not isinstance(value, dict) or set(value) != set(keys.split()):
        raise ValueError(f"{label}: expected fields {keys}")
    return value


def _int(value, label, minimum=1):
    if type(value) is not int or not minimum <= value <= MAX_INT64:
        raise ValueError(f"{label}: expected integer {minimum}..{MAX_INT64}")
    return value


def _bool(value, label):
    if type(value) is not bool:
        raise ValueError(f"{label}: expected boolean")
    return value


def _uuid(value):
    if not isinstance(value, str):
        raise ValueError("post_uuid: expected canonical UUID")
    try:
        parsed = uuid.UUID(value)
    except ValueError as error:
        raise ValueError("post_uuid: expected canonical UUID") from error
    if str(parsed) != value:
        raise ValueError("post_uuid: expected canonical lowercase UUID")
    return value


def _rows(value, label):
    if not isinstance(value, list) or len(value) > MAX_ROWS:
        raise ValueError(f"{label}: expected array of at most {MAX_ROWS} rows")
    return value


def _source(value):
    _object(value, "namespace revision high_water", "source")
    namespace = value["namespace"]
    if not isinstance(namespace, str) or not 1 <= len(namespace) <= 200 or any(ord(c) < 32 for c in namespace):
        raise ValueError("source namespace: expected nonempty name without control characters")
    if not isinstance(value["revision"], str) or not re.fullmatch(r"(?:[a-f0-9]{40}|[a-f0-9]{64})", value["revision"]):
        raise ValueError("source revision: expected lowercase SHA-1 or SHA-256")
    _int(value["high_water"], "source high_water", minimum=0)
    return dict(value)


def _pairs(value, label):
    by_id, by_uuid = {}, {}
    for row in _rows(value, label):
        _object(row, "source_id post_uuid", label)
        key, target = _int(row["source_id"], label + " source_id"), _uuid(row["post_uuid"])
        if key in by_id or target in by_uuid:
            raise ValueError(f"{label}: duplicate source_id or post_uuid")
        by_id[key], by_uuid[target] = target, key
    return by_id, by_uuid


def _pair_rows(by_id):
    return [{"source_id": key, "post_uuid": value} for key, value in sorted(by_id.items())]


def _digest(value):
    return hashlib.sha256(json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=True).encode()).hexdigest()


def preflight(manifest, snapshot):
    """Return an offline plan. Neither input is mutated; every mismatch is fatal."""
    _object(manifest, "version source posts", "manifest")
    _object(snapshot, "version source posts mappings generator", "snapshot")
    for obj in (manifest, snapshot):
        if type(obj["version"]) is not int or obj["version"] != 1:
            raise ValueError("version: expected 1")
    source = _source(manifest["source"])
    if source != _source(snapshot["source"]):
        raise ValueError("source namespace/revision/high_water mismatch")
    desired, desired_by_uuid = _pairs(manifest["posts"], "manifest")
    if max(desired, default=0) > source["high_water"]:
        raise ValueError("source high_water is below an imported source_id")
    existing, existing_by_uuid = _pairs(snapshot["mappings"], "mapping")
    posts = {}
    for row in _rows(snapshot["posts"], "snapshot posts"):
        _object(row, "post_uuid published source_order", "snapshot post")
        target = _uuid(row["post_uuid"])
        _bool(row["published"], "published")
        if row["source_order"] is not None:
            _int(row["source_order"], "source_order")
        if target in posts:
            raise ValueError("snapshot posts: duplicate post_uuid")
        posts[target] = dict(row)
    if set(desired_by_uuid) != {key for key, row in posts.items() if row["published"]}:
        raise ValueError("coverage: manifest must cover exactly all published posts; drafts remain unmapped")
    for key, target in existing.items():
        if desired.get(key) != target or desired_by_uuid.get(target) != key:
            raise ValueError("mapping conflict: existing pair is different, unclaimed or dangling")
    for target, row in posts.items():
        current = row["source_order"]
        if current is not None and (desired_by_uuid.get(target) != current or existing_by_uuid.get(target) != current):
            raise ValueError("link conflict: source_order does not match the existing reverse mapping")
    generator = _object(snapshot["generator"], "last_value is_called", "generator")
    _int(generator["last_value"], "generator last_value")
    _bool(generator["is_called"], "generator is_called")
    # Conservatively reserve last_value even if is_called=false. Gaps are allowed;
    # a preflight must never suggest moving a sequence backwards after rollback.
    floor = max(source["high_water"], generator["last_value"], max(existing, default=0))
    if floor == MAX_INT64:
        raise ValueError("generator exhausted: no greater signed int64 ID remains")
    normalized_manifest = {"version": 1, "source": source, "posts": _pair_rows(desired)}
    normalized_snapshot = {
        "version": 1, "source": source, "posts": [posts[key] for key in sorted(posts)],
        "mappings": _pair_rows(existing), "generator": dict(generator),
    }
    plan = {
        "version": 1, "source": source,
        "manifest_digest": _digest(normalized_manifest), "snapshot_digest": _digest(normalized_snapshot),
        "insert_mappings": _pair_rows({key: value for key, value in desired.items() if key not in existing}),
        "link_posts": _pair_rows({key: value for key, value in desired.items() if posts[value]["source_order"] is None}),
        "generator_floor": floor, "next_id_min": floor + 1,
        "activation_authorized": False,
    }
    return {**plan, "digest": _digest(plan)}


def first_pointer_preflight(pointer_export, identity_map, source_inventory, snapshot):
    """Plan source-bound TopicFirstPost reconciliation without modifying PostOrder."""
    _object(pointer_export, "version source topic_count post_count topics", "pointer_export")
    _object(identity_map, "version source topic_count post_count topics posts", "identity_map")
    _object(source_inventory, "version source topic_count post_count topics posts", "source inventory")
    _object(snapshot, "version topics posts post_orders post_order_allocator topic_first_posts", "pointer snapshot")
    for obj in (pointer_export, identity_map, source_inventory, snapshot):
        if type(obj["version"]) is not int or obj["version"] != 1:
            raise ValueError("pointer version: expected 1")
    source = _source(pointer_export["source"])
    if source != _source(identity_map["source"]) or source != _source(source_inventory["source"]):
        raise ValueError("pointer, source inventory and identity-map source mismatch")
    topic_count = _int(pointer_export["topic_count"], "pointer topic_count", minimum=0)
    if topic_count != _int(identity_map["topic_count"], "identity topic_count", minimum=0):
        raise ValueError("topic coverage count mismatch")
    if topic_count != _int(source_inventory["topic_count"], "inventory topic_count", minimum=0):
        raise ValueError("source inventory topic count mismatch")
    post_count = _int(pointer_export["post_count"], "source post_count", minimum=0)
    if post_count != _int(identity_map["post_count"], "identity post_count", minimum=0):
        raise ValueError("full post identity coverage count mismatch")
    if post_count != _int(source_inventory["post_count"], "inventory post_count", minimum=0):
        raise ValueError("source inventory post count mismatch")

    inventory_topics = {}
    for row in _rows(source_inventory["topics"], "source topic inventory"):
        _object(row, "source_topic_id", "source topic inventory row")
        topic_id = _int(row["source_topic_id"], "inventory source_topic_id")
        if topic_id in inventory_topics:
            raise ValueError("source topic inventory: duplicate source_topic_id")
        inventory_topics[topic_id] = True
    if len(inventory_topics) != topic_count:
        raise ValueError("source topic inventory coverage mismatch")

    inventory_posts = {}
    for row in _rows(source_inventory["posts"], "source post inventory"):
        _object(row, "source_post_id source_topic_id published hidden", "source post inventory row")
        post_id = _int(row["source_post_id"], "inventory source_post_id")
        topic_id = _int(row["source_topic_id"], "inventory source_topic_id")
        if post_id > source["high_water"]:
            raise ValueError("source high_water is below an inventory source_post_id")
        if topic_id not in inventory_topics:
            raise ValueError("source post inventory references an unknown topic")
        _bool(row["published"], "inventory post published")
        _bool(row["hidden"], "inventory post hidden")
        if post_id in inventory_posts:
            raise ValueError("source post inventory: duplicate source_post_id")
        inventory_posts[post_id] = {"source_topic_id": topic_id,
                                    "published": row["published"], "hidden": row["hidden"]}
    if len(inventory_posts) != post_count:
        raise ValueError("source post inventory coverage mismatch")

    pointers = {}
    for row in _rows(pointer_export["topics"], "source topics"):
        _object(row, "source_topic_id source_first_post_id", "source topic pointer")
        topic_id = _int(row["source_topic_id"], "source_topic_id")
        first_id = row["source_first_post_id"]
        if first_id is None:
            raise ValueError("source first pointer is NULL; refusing to infer")
        first_id = _int(first_id, "source_first_post_id")
        if first_id > source["high_water"]:
            raise ValueError("source high_water is below a source first-post ID")
        if topic_id in pointers:
            raise ValueError("duplicate source topic pointer")
        pointers[topic_id] = first_id
    if len(pointers) != topic_count:
        raise ValueError("source topic pointer coverage mismatch")

    topic_ids, topic_uuids = {}, {}
    for row in _rows(identity_map["topics"], "topic identity map"):
        _object(row, "source_topic_id topic_uuid", "topic identity")
        source_id, target = _int(row["source_topic_id"], "topic source_id"), _uuid(row["topic_uuid"])
        if source_id in topic_ids or target in topic_uuids:
            raise ValueError("duplicate topic identity")
        topic_ids[source_id], topic_uuids[target] = target, source_id
    if (len(topic_ids) != topic_count or set(topic_ids) != set(pointers)
            or set(topic_ids) != set(inventory_topics)):
        raise ValueError("source topic identity coverage mismatch")

    posts, post_uuids = {}, {}
    for row in _rows(identity_map["posts"], "full post identity map"):
        _object(row, "source_post_id post_uuid source_topic_id published hidden", "post identity")
        source_id = _int(row["source_post_id"], "post source_id")
        target = _uuid(row["post_uuid"])
        source_topic_id = _int(row["source_topic_id"], "post source_topic_id")
        _bool(row["published"], "source post published")
        _bool(row["hidden"], "source post hidden")
        if source_id in posts or target in post_uuids:
            raise ValueError("duplicate post identity")
        if source_topic_id not in topic_ids:
            raise ValueError("post identity is outside declared source topic scope")
        if source_id > source["high_water"]:
            raise ValueError("source high_water is below an identity-map source_post_id")
        posts[source_id] = {"post_uuid": target, "source_topic_id": source_topic_id,
                            "published": row["published"], "hidden": row["hidden"]}
        post_uuids[target] = source_id
    if len(posts) != post_count:
        raise ValueError("full post identity coverage mismatch")
    if set(posts) != set(inventory_posts):
        raise ValueError("source inventory and identity-map post ID coverage mismatch")
    for source_id, post in posts.items():
        if (post["source_topic_id"] != inventory_posts[source_id]["source_topic_id"]
                or post["published"] != inventory_posts[source_id]["published"]
                or post["hidden"] != inventory_posts[source_id]["hidden"]):
            raise ValueError("source inventory and identity-map post contents mismatch")

    desired = {}
    for source_topic_id, source_post_id in pointers.items():
        post = posts.get(source_post_id)
        if post is None:
            raise ValueError("source first pointer is unmapped or dangling")
        if post["source_topic_id"] != source_topic_id:
            raise ValueError("source first pointer crosses topics")
        desired[topic_ids[source_topic_id]] = post["post_uuid"]

    if type(snapshot["version"]) is not int:
        raise ValueError("pointer snapshot version: expected integer")
    target_topics = {}
    for row in _rows(snapshot["topics"], "target topics"):
        _object(row, "topic_uuid", "target topic")
        target = _uuid(row["topic_uuid"])
        if target in target_topics:
            raise ValueError("duplicate target topic")
        target_topics[target] = True
    target_posts = {}
    for row in _rows(snapshot["posts"], "target posts"):
        _object(row, "post_uuid topic_uuid", "target post")
        post_uuid, topic_uuid = _uuid(row["post_uuid"]), _uuid(row["topic_uuid"])
        if post_uuid in target_posts:
            raise ValueError("duplicate target post")
        target_posts[post_uuid] = topic_uuid
    for source_id, post in posts.items():
        mapped_topic = topic_ids[post["source_topic_id"]]
        if target_topics.get(mapped_topic) is not True or target_posts.get(post["post_uuid"]) != mapped_topic:
            raise ValueError("target Post.topic differs from mapped source Topic")

    post_orders = {}
    ordered_posts = {}
    for row in _rows(snapshot["post_orders"], "target PostOrder"):
        _object(row, "source_id post_uuid", "target PostOrder row")
        source_id = _int(row["source_id"], "target PostOrder source_id")
        post_uuid = _uuid(row["post_uuid"])
        if source_id in post_orders or post_uuid in ordered_posts:
            raise ValueError("duplicate target PostOrder mapping")
        if post_uuid not in target_posts:
            raise ValueError("dangling target PostOrder mapping")
        if source_id <= source["high_water"]:
            identity_target = posts.get(source_id, {}).get("post_uuid")
            inventory_row = inventory_posts.get(source_id)
            if identity_target != post_uuid or inventory_row is None or not inventory_row["published"]:
                raise ValueError("unmapped or conflicting imported PostOrder row")
        post_orders[source_id] = post_uuid
        ordered_posts[post_uuid] = source_id
    allocator = _object(snapshot["post_order_allocator"], "last_value is_called", "target PostOrder allocator")
    allocator_last_value = _int(allocator["last_value"], "target PostOrder allocator last_value")
    allocator_is_called = _bool(allocator["is_called"], "target PostOrder allocator is_called")
    max_order = max(post_orders, default=0)
    if allocator_last_value < max_order or (allocator_last_value == max_order and not allocator_is_called):
        raise ValueError("target PostOrder allocator is behind or can reuse an existing order")
    if allocator_is_called and allocator_last_value == MAX_INT64:
        raise ValueError("target PostOrder allocator is exhausted")
    next_allocator_value = allocator_last_value + int(allocator_is_called)
    if next_allocator_value <= max(source["high_water"], max_order):
        raise ValueError("target PostOrder allocator next value must exceed source high_water and existing orders")
    for source_id, post in posts.items():
        order_id = ordered_posts.get(post["post_uuid"])
        if post["published"] and order_id != source_id:
            raise ValueError("published source post is missing its exact imported PostOrder mapping")
        if not post["published"] and order_id is not None and order_id <= source["high_water"]:
            raise ValueError("unpublished source post has an imported PostOrder mapping")
    mapped_post_uuids = set(post_uuids)
    for post_uuid in set(target_posts) - mapped_post_uuids:
        order_id = ordered_posts.get(post_uuid)
        if order_id is None or order_id <= source["high_water"]:
            raise ValueError("extra target post origin is unproven by native PostOrder allocation")
    native_topics = set(target_topics) - set(topic_uuids)
    for topic_uuid in native_topics:
        children = {post_uuid for post_uuid, target_topic in target_posts.items()
                    if target_topic == topic_uuid}
        if (not children or not children <= (set(ordered_posts) - mapped_post_uuids)
                or any(ordered_posts[post_uuid] <= source["high_water"] for post_uuid in children)):
            raise ValueError("extra target topic origin is unproven by native PostOrder allocation")

    existing = {}
    used_posts = set()
    for row in _rows(snapshot["topic_first_posts"], "current TopicFirstPost"):
        _object(row, "topic_uuid post_uuid", "current first-post relation")
        topic_uuid, post_uuid = _uuid(row["topic_uuid"]), _uuid(row["post_uuid"])
        if topic_uuid not in target_topics or post_uuid not in target_posts:
            raise ValueError("dangling TopicFirstPost relation")
        if topic_uuid in existing or post_uuid in used_posts:
            raise ValueError("duplicate TopicFirstPost relation")
        if target_posts[post_uuid] != topic_uuid:
            raise ValueError("cross-topic TopicFirstPost relation")
        existing[topic_uuid] = post_uuid
        used_posts.add(post_uuid)
    if any(topic_uuid not in existing for topic_uuid in native_topics):
        raise ValueError("extra target native topic is missing its existing first-post relation")
    for topic_uuid, current in existing.items():
        if topic_uuid in desired and desired[topic_uuid] != current:
            raise ValueError("conflicting existing TopicFirstPost pointer")

    normalized_pointer = {"version": 1, "source": source, "topic_count": topic_count,
                          "post_count": post_count,
                          "topics": [{"source_topic_id": key, "source_first_post_id": value}
                                     for key, value in sorted(pointers.items())]}
    normalized_identity = {"version": 1, "source": source, "topic_count": topic_count,
                           "post_count": post_count,
                           "topics": [{"source_topic_id": key, "topic_uuid": value}
                                      for key, value in sorted(topic_ids.items())],
                           "posts": [{"source_post_id": key, **posts[key]} for key in sorted(posts)]}
    normalized_inventory = {"version": 1, "source": source, "topic_count": topic_count,
                            "post_count": post_count,
                            "topics": [{"source_topic_id": key} for key in sorted(inventory_topics)],
                            "posts": [{"source_post_id": key, **inventory_posts[key]}
                                      for key in sorted(inventory_posts)]}
    normalized_snapshot = {"version": 1,
                           "topics": [{"topic_uuid": key} for key in sorted(target_topics)],
                           "posts": [{"post_uuid": key, "topic_uuid": target_posts[key]}
                                     for key in sorted(target_posts)],
                           "post_orders": [{"source_id": key, "post_uuid": value}
                                           for key, value in sorted(post_orders.items())],
                           "post_order_allocator": {"last_value": allocator_last_value,
                                                    "is_called": allocator_is_called},
                           "topic_first_posts": [{"topic_uuid": key, "post_uuid": value}
                                                 for key, value in sorted(existing.items())]}
    plan = {"version": 1, "mode": "first-posts-only", "source": source,
            "source_pointer_digest": _digest(normalized_pointer),
            "source_inventory_digest": _digest(normalized_inventory),
            "identity_map_digest": _digest(normalized_identity),
            "snapshot_digest": _digest(normalized_snapshot),
            "insert_first_posts": [{"topic_uuid": key, "post_uuid": desired[key]}
                                   for key in sorted(desired) if key not in existing],
            "noop_first_posts": [{"topic_uuid": key, "post_uuid": value}
                                 for key, value in sorted(existing.items())],
            "activation_authorized": False}
    return {**plan, "digest": _digest(plan)}


def _unique_object(pairs):
    out = {}
    for key, value in pairs:
        if key in out:
            raise ValueError("duplicate JSON object key")
        out[key] = value
    return out


def loads(text):
    return json.loads(text, object_pairs_hook=_unique_object)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--first-posts-only", action="store_true")
    args = parser.parse_args(argv)
    try:
        payload = sys.stdin.buffer.read(MAX_INPUT_BYTES + 1)
        if len(payload) > MAX_INPUT_BYTES:
            raise ValueError(f"input exceeds {MAX_INPUT_BYTES} bytes")
        request = loads(payload)
        if args.first_posts_only:
            _object(request, "pointer_export source_inventory identity_map snapshot", "request")
            plan = first_pointer_preflight(request["pointer_export"], request["identity_map"],
                                           request["source_inventory"], request["snapshot"])
        else:
            _object(request, "manifest snapshot", "request")
            plan = preflight(request["manifest"], request["snapshot"])
    except (ValueError, RecursionError) as error:
        print(f"PostOrder preflight rejected: {error}", file=sys.stderr)
        return 1
    print(json.dumps(plan, sort_keys=True))
    return 0


if __name__ == "__main__":
    sys.exit(main())
