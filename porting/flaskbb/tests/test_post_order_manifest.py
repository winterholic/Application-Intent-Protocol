"""Offline source-order preflight; this does not authorize or perform a DB migration."""
import copy
import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import unittest

MODULE = Path(__file__).resolve().parents[1] / "seed/post_order_manifest.py"
spec = importlib.util.spec_from_file_location("post_order_manifest", MODULE)
manifest_tool = importlib.util.module_from_spec(spec)
spec.loader.exec_module(manifest_tool)

A = "ffffffff-ffff-4fff-8fff-ffffffffffff"
B = "00000000-0000-4000-8000-000000000001"
C = "00000000-0000-4000-8000-000000000002"
SOURCE = {"namespace": "flaskbb-fixture-1", "revision": "0" * 40, "high_water": 80}


class ManifestTests(unittest.TestCase):
    def setUp(self):
        self.manifest = {"version": 1, "source": dict(SOURCE), "posts": [
            {"source_id": 41, "post_uuid": A}, {"source_id": 42, "post_uuid": B}]}
        self.snapshot = {"version": 1, "source": dict(SOURCE), "posts": [
            {"post_uuid": A, "published": True, "source_order": None},
            {"post_uuid": B, "published": True, "source_order": None},
            {"post_uuid": C, "published": False, "source_order": None}],
            "mappings": [], "generator": {"last_value": 1, "is_called": False}}

    def plan(self):
        return manifest_tool.preflight(self.manifest, self.snapshot)

    def test_inverse_uuid_order_keeps_explicit_source_ids_and_source_high_water(self):
        before = copy.deepcopy((self.manifest, self.snapshot))
        plan = self.plan()
        self.assertEqual(plan["insert_mappings"], self.manifest["posts"])
        self.assertEqual(plan["link_posts"], self.manifest["posts"])
        self.assertEqual(plan["generator_floor"], 80)
        self.assertEqual(plan["next_id_min"], 81)
        self.assertFalse(plan["activation_authorized"])
        self.assertEqual((self.manifest, self.snapshot), before)

    def test_exact_replay_is_noop_and_never_lowers_generator(self):
        self.snapshot["mappings"] = copy.deepcopy(self.manifest["posts"])
        for post, mapping in zip(self.snapshot["posts"], self.manifest["posts"]):
            post["source_order"] = mapping["source_id"]
        self.snapshot["generator"] = {"last_value": 120, "is_called": True}
        plan = self.plan()
        self.assertEqual(plan["insert_mappings"], [])
        self.assertEqual(plan["link_posts"], [])
        self.assertEqual(plan["generator_floor"], 120)
        self.assertEqual(plan["next_id_min"], 121)

    def test_existing_mapping_can_be_linked_without_reinsertion(self):
        self.snapshot["mappings"] = [dict(self.manifest["posts"][0])]
        plan = self.plan()
        self.assertEqual(plan["insert_mappings"], [self.manifest["posts"][1]])
        self.assertEqual(len(plan["link_posts"]), 2)

    def test_manifest_order_does_not_change_digest(self):
        expected = self.plan()["digest"]
        self.manifest["posts"].reverse()
        self.snapshot["posts"].reverse()
        self.assertEqual(self.plan()["digest"], expected)

    def test_snapshot_and_source_high_water_are_bound_to_digest(self):
        expected = self.plan()["digest"]
        self.snapshot["generator"]["last_value"] = 90
        self.assertNotEqual(self.plan()["digest"], expected)
        self.snapshot["generator"]["last_value"] = 1
        for obj in [self.manifest, self.snapshot]:
            obj["source"]["high_water"] = 81
        self.assertNotEqual(self.plan()["digest"], expected)

    def test_duplicate_ids_and_uuids_are_rejected(self):
        for field in ["source_id", "post_uuid"]:
            with self.subTest(field=field):
                original = self.manifest["posts"][1][field]
                self.manifest["posts"][1][field] = self.manifest["posts"][0][field]
                with self.assertRaisesRegex(ValueError, "duplicate"):
                    self.plan()
                self.manifest["posts"][1][field] = original

    def test_unknown_or_missing_posts_are_rejected_including_unmapped_published_rows(self):
        for remove in [True, False]:
            with self.subTest(remove=remove):
                old = copy.deepcopy(self.manifest)
                if remove:
                    self.manifest["posts"].pop()
                else:
                    self.manifest["posts"].append({"source_id": 43, "post_uuid": "00000000-0000-4000-8000-000000000099"})
                with self.assertRaisesRegex(ValueError, "coverage"):
                    self.plan()
                self.manifest = old

    def test_drafts_cannot_be_claimed_as_source_saved_posts(self):
        self.manifest["posts"].append({"source_id": 43, "post_uuid": C})
        with self.assertRaisesRegex(ValueError, "coverage"):
            self.plan()

    def test_source_namespace_revision_and_high_water_must_match(self):
        for field, value in [("namespace", "another-source"), ("revision", "1" * 40), ("high_water", 81)]:
            with self.subTest(field=field):
                original = self.manifest["source"][field]
                self.manifest["source"][field] = value
                with self.assertRaisesRegex(ValueError, "source"):
                    self.plan()
                self.manifest["source"][field] = original

    def test_high_water_must_cover_manifest_ids(self):
        for obj in [self.manifest, self.snapshot]:
            obj["source"]["high_water"] = 41
        with self.assertRaisesRegex(ValueError, "high_water"):
            self.plan()

    def test_existing_id_or_uuid_pair_cannot_be_reassigned(self):
        for pair in [{"source_id": 41, "post_uuid": B}, {"source_id": 77, "post_uuid": A}]:
            with self.subTest(pair=pair):
                self.snapshot["mappings"] = [pair]
                with self.assertRaisesRegex(ValueError, "mapping"):
                    self.plan()

    def test_link_must_match_the_reverse_mapping(self):
        self.snapshot["posts"][0]["source_order"] = 42
        with self.assertRaisesRegex(ValueError, "link"):
            self.plan()

    def test_unclaimed_or_dangling_existing_mapping_is_rejected(self):
        for target in [C, "00000000-0000-4000-8000-000000000099"]:
            self.snapshot["mappings"] = [{"source_id": 79, "post_uuid": target}]
            with self.assertRaisesRegex(ValueError, "mapping"):
                self.plan()

    def test_ids_are_positive_int64_and_uuids_are_canonical(self):
        for invalid in [True, 0, -1, "41", 1 << 63]:
            with self.subTest(invalid=invalid):
                self.manifest["posts"][0]["source_id"] = invalid
                with self.assertRaises(ValueError):
                    self.plan()
        self.manifest["posts"][0]["source_id"] = 41
        self.manifest["posts"][0]["post_uuid"] = A.upper()
        with self.assertRaises(ValueError):
            self.plan()

    def test_unknown_fields_duplicate_snapshot_rows_and_exhausted_sequence_rejected(self):
        self.manifest["source"]["typo"] = 1
        with self.assertRaises(ValueError):
            self.plan()
        del self.manifest["source"]["typo"]
        self.snapshot["posts"].append(dict(self.snapshot["posts"][0]))
        with self.assertRaisesRegex(ValueError, "duplicate"):
            self.plan()
        self.snapshot["posts"].pop()
        self.snapshot["generator"]["last_value"] = (1 << 63) - 1
        with self.assertRaisesRegex(ValueError, "exhausted"):
            self.plan()

    def test_json_duplicate_keys_are_rejected(self):
        with self.assertRaisesRegex(ValueError, "duplicate"):
            manifest_tool.loads('{"version":1,"version":1}')

    def test_empty_source_has_no_mapping_and_never_authorizes_allocation(self):
        self.manifest["posts"] = []
        for post in self.snapshot["posts"]:
            post["published"] = False
        for obj in [self.manifest, self.snapshot]:
            obj["source"]["high_water"] = 0
        plan = self.plan()
        self.assertEqual(plan["insert_mappings"], [])
        self.assertEqual(plan["link_posts"], [])
        self.assertEqual(plan["generator_floor"], 1)
        self.assertFalse(plan["activation_authorized"])

    def test_generator_and_published_metadata_must_not_coerce_strings_or_bools(self):
        for obj, field, value in [(self.snapshot["generator"], "last_value", True),
                                   (self.snapshot["generator"], "is_called", "false"),
                                   (self.snapshot["posts"][0], "published", 1)]:
            with self.subTest(field=field):
                original = obj[field]
                obj[field] = value
                with self.assertRaises(ValueError):
                    self.plan()
                obj[field] = original

    def test_duplicate_existing_reverse_mapping_is_rejected(self):
        self.snapshot["mappings"] = [dict(self.manifest["posts"][0])] * 2
        with self.assertRaisesRegex(ValueError, "duplicate"):
            self.plan()

    def test_deleted_source_id_high_water_and_preexisting_sequence_gap_are_preserved(self):
        for obj in [self.manifest, self.snapshot]:
            obj["source"]["high_water"] = 2000
        self.assertEqual(self.plan()["next_id_min"], 2001)
        self.snapshot["generator"] = {"last_value": 3000, "is_called": False}
        self.assertEqual(self.plan()["next_id_min"], 3001)

    def test_cli_is_stdin_only_and_fails_without_partial_plan(self):
        payload = {"manifest": self.manifest, "snapshot": self.snapshot}
        result = subprocess.run([sys.executable, str(MODULE)], input=json.dumps(payload), text=True, capture_output=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout)["generator_floor"], 80)
        del payload["manifest"]["posts"][0]
        result = subprocess.run([sys.executable, str(MODULE)], input=json.dumps(payload), text=True, capture_output=True)
        self.assertEqual(result.returncode, 1)
        self.assertEqual(result.stdout, "")
        self.assertIn("coverage", result.stderr)


class FirstPointerTests(unittest.TestCase):
    def setUp(self):
        self.source = dict(SOURCE)
        self.source["high_water"] = 99
        self.source_inventory = {"version": 1, "source": dict(self.source), "topic_count": 2, "post_count": 3,
            "topics": [{"source_topic_id": 10}, {"source_topic_id": 11}],
            "posts": [{"source_post_id": 40, "source_topic_id": 10, "published": True, "hidden": False},
                      {"source_post_id": 99, "source_topic_id": 10, "published": False, "hidden": True},
                      {"source_post_id": 77, "source_topic_id": 11, "published": True, "hidden": False}]}
        self.pointer_export = {"version": 1, "source": dict(self.source), "topic_count": 2, "post_count": 3,
            "topics": [{"source_topic_id": 10, "source_first_post_id": 99},
                       {"source_topic_id": 11, "source_first_post_id": 77}]}
        self.identity_map = {"version": 1, "source": dict(self.source), "topic_count": 2, "post_count": 3,
            "topics": [{"source_topic_id": 10, "topic_uuid": A},
                       {"source_topic_id": 11, "topic_uuid": B}],
            "posts": [{"source_post_id": 40, "post_uuid": C, "source_topic_id": 10, "published": True, "hidden": False},
                      {"source_post_id": 99, "post_uuid": B, "source_topic_id": 10, "published": False, "hidden": True},
                      {"source_post_id": 77, "post_uuid": A, "source_topic_id": 11, "published": True, "hidden": False}]}
        self.snapshot = {"version": 1, "topics": [{"topic_uuid": A}, {"topic_uuid": B}],
            "posts": [{"post_uuid": C, "topic_uuid": A}, {"post_uuid": B, "topic_uuid": A},
                      {"post_uuid": A, "topic_uuid": B}],
            "post_orders": [{"source_id": 40, "post_uuid": C}, {"source_id": 77, "post_uuid": A}],
            "post_order_allocator": {"last_value": 100, "is_called": False},
            "topic_first_posts": []}
        self.request = {"pointer_export": self.pointer_export, "source_inventory": self.source_inventory,
            "identity_map": self.identity_map,
            "snapshot": self.snapshot, "target": {"schema": "flaskbb", "facts_digest": "a" * 64,
                                                    "structure_digest": "b" * 64}}

    def make_plan(self):
        return manifest_tool.first_pointer_preflight(self.pointer_export, self.identity_map, self.source_inventory, self.snapshot)

    def test_explicit_nonminimum_hidden_unpublished_pointer_maps_and_replay_is_noop(self):
        plan = self.make_plan()
        self.assertEqual(plan["insert_first_posts"], [{"topic_uuid": B, "post_uuid": A},
                                                       {"topic_uuid": A, "post_uuid": B}])
        self.assertNotIn("source_order", json.dumps(plan))
        self.assertEqual(plan["source_pointer_digest"], manifest_tool._digest(self.pointer_export))
        self.assertEqual(len(plan["identity_map_digest"]), 64)
        self.assertEqual(len(plan["source_inventory_digest"]), 64)
        changed_identity = copy.deepcopy(self.identity_map); changed_identity["posts"][0]["hidden"] = True
        with self.assertRaisesRegex(ValueError, "inventory.*contents"):
            manifest_tool.first_pointer_preflight(self.pointer_export, changed_identity,
                                                  self.source_inventory, self.snapshot)
        self.snapshot["topic_first_posts"] = [{"topic_uuid": A, "post_uuid": B},
                                                {"topic_uuid": B, "post_uuid": A}]
        self.assertEqual(self.make_plan()["insert_first_posts"], [])

    def test_source_post_ids_above_declared_post_high_water_are_rejected(self):
        self.pointer_export["source"]["high_water"] = 80
        self.identity_map["source"]["high_water"] = 80
        self.source_inventory["source"]["high_water"] = 80
        with self.assertRaisesRegex(ValueError, "high_water"):
            self.make_plan()

    def test_topic_id_space_is_not_bounded_by_post_high_water(self):
        self.pointer_export["topics"] = [{"source_topic_id": 100, "source_first_post_id": 99},
                                          {"source_topic_id": 101, "source_first_post_id": 77}]
        self.source_inventory["topics"] = [{"source_topic_id": 100}, {"source_topic_id": 101}]
        self.identity_map["topics"] = [{"source_topic_id": 100, "topic_uuid": A},
                                        {"source_topic_id": 101, "topic_uuid": B}]
        self.identity_map["posts"][0]["source_topic_id"] = 100
        self.identity_map["posts"][1]["source_topic_id"] = 100
        self.identity_map["posts"][2]["source_topic_id"] = 101
        for row in self.source_inventory["posts"]:
            row["source_topic_id"] = 100 if row["source_post_id"] in (40, 99) else 101
        self.assertEqual(len(self.make_plan()["insert_first_posts"]), 2)

    def test_inventory_is_a_separate_complete_identity_source_and_is_digest_bound(self):
        plan = self.make_plan()
        self.source_inventory["posts"][1]["source_post_id"] = 98
        with self.assertRaisesRegex(ValueError, "inventory|coverage"):
            self.make_plan()
        self.source_inventory["posts"][1]["source_post_id"] = 99
        changed = copy.deepcopy(self.source_inventory)
        changed["posts"][1]["hidden"] = False
        changed_identity = copy.deepcopy(self.identity_map)
        changed_identity["posts"][1]["hidden"] = False
        self.assertNotEqual(plan["source_inventory_digest"],
                            manifest_tool.first_pointer_preflight(self.pointer_export, changed_identity,
                                                                  changed, self.snapshot)["source_inventory_digest"])

    def test_null_missing_unmapped_duplicate_cross_topic_and_conflicting_links_reject(self):
        cases = []
        bad = copy.deepcopy(self.pointer_export); bad["topics"][0]["source_first_post_id"] = None; cases.append((bad, self.identity_map, self.snapshot))
        bad = copy.deepcopy(self.pointer_export); bad["topics"].pop(); cases.append((bad, self.identity_map, self.snapshot))
        bad = copy.deepcopy(self.pointer_export); bad["post_count"] = 2; cases.append((bad, self.identity_map, self.snapshot))
        bad = copy.deepcopy(self.identity_map); bad["posts"].pop(1); cases.append((self.pointer_export, bad, self.snapshot))
        bad = copy.deepcopy(self.identity_map); bad["posts"][1]["source_topic_id"] = 11; cases.append((self.pointer_export, bad, self.snapshot))
        bad = copy.deepcopy(self.identity_map); bad["posts"].append(dict(bad["posts"][0])); cases.append((self.pointer_export, bad, self.snapshot))
        bad = copy.deepcopy(self.snapshot); bad["topic_first_posts"] = [{"topic_uuid": A, "post_uuid": C}]; cases.append((self.pointer_export, self.identity_map, bad))
        bad = copy.deepcopy(self.snapshot); bad["topic_first_posts"] = [{"topic_uuid": A, "post_uuid": B}, {"topic_uuid": A, "post_uuid": B}]; cases.append((self.pointer_export, self.identity_map, bad))
        bad = copy.deepcopy(self.snapshot); bad["topics"].pop(); cases.append((self.pointer_export, self.identity_map, bad))
        bad = copy.deepcopy(self.snapshot); bad["posts"].pop(); cases.append((self.pointer_export, self.identity_map, bad))
        for pointer, identity, snapshot in cases:
            with self.subTest(pointer=pointer, identity=identity, snapshot=snapshot), self.assertRaises(ValueError):
                manifest_tool.first_pointer_preflight(pointer, identity, self.source_inventory, snapshot)

    def test_native_reply_and_topic_are_allowed_only_with_post_order_native_evidence(self):
        native_topic = "00000000-0000-4000-8000-000000000003"
        native_reply = "00000000-0000-4000-8000-000000000004"
        self.snapshot["posts"].append({"post_uuid": native_reply, "topic_uuid": A})
        self.snapshot["post_orders"].append({"source_id": 100, "post_uuid": native_reply})
        self.snapshot["post_order_allocator"] = {"last_value": 100, "is_called": True}
        self.assertEqual(len(self.make_plan()["insert_first_posts"]), 2)
        self.snapshot["topics"].append({"topic_uuid": native_topic})
        self.snapshot["posts"][-1]["topic_uuid"] = native_topic
        self.snapshot["topic_first_posts"].append({"topic_uuid": native_topic, "post_uuid": native_reply})
        self.assertEqual(len(self.make_plan()["insert_first_posts"]), 2)

    def test_extra_unmapped_imported_row_is_not_misclassified_as_native(self):
        native_reply = "00000000-0000-4000-8000-000000000004"
        self.snapshot["posts"].append({"post_uuid": native_reply, "topic_uuid": A})
        self.snapshot["post_orders"].append({"source_id": 50, "post_uuid": native_reply})
        with self.assertRaisesRegex(ValueError, "origin|PostOrder|imported|high_water"):
            self.make_plan()

    def test_extra_target_post_without_native_allocator_evidence_is_rejected(self):
        native_reply = "00000000-0000-4000-8000-000000000004"
        self.snapshot["posts"].append({"post_uuid": native_reply, "topic_uuid": A})
        with self.assertRaisesRegex(ValueError, "origin|PostOrder|native"):
            self.make_plan()

    def test_extra_native_topic_without_existing_pointer_is_rejected(self):
        native_topic = "00000000-0000-4000-8000-000000000003"
        native_post = "00000000-0000-4000-8000-000000000004"
        self.snapshot["topics"].append({"topic_uuid": native_topic})
        self.snapshot["posts"].append({"post_uuid": native_post, "topic_uuid": native_topic})
        self.snapshot["post_orders"].append({"source_id": 100, "post_uuid": native_post})
        self.snapshot["post_order_allocator"] = {"last_value": 100, "is_called": True}
        with self.assertRaisesRegex(ValueError, "missing its existing first-post relation"):
            self.make_plan()

    def test_native_snapshot_change_invalidates_plan_and_replay_preserves_native_rows(self):
        native_reply = "00000000-0000-4000-8000-000000000004"
        self.snapshot["posts"].append({"post_uuid": native_reply, "topic_uuid": A})
        self.snapshot["post_orders"].append({"source_id": 100, "post_uuid": native_reply})
        self.snapshot["post_order_allocator"] = {"last_value": 100, "is_called": True}
        first = self.make_plan()
        self.snapshot["topic_first_posts"] = [{"topic_uuid": A, "post_uuid": B},
                                               {"topic_uuid": B, "post_uuid": A}]
        replay = self.make_plan()
        self.assertEqual(replay["insert_first_posts"], [])
        self.assertNotEqual(first["snapshot_digest"], replay["snapshot_digest"])
        self.snapshot["post_orders"][-1]["source_id"] = 101
        self.snapshot["post_order_allocator"] = {"last_value": 101, "is_called": True}
        changed = self.make_plan()
        self.assertNotEqual(replay["snapshot_digest"], changed["snapshot_digest"])
        spec = importlib.util.spec_from_file_location("post_order_import", MODULE.with_name("post_order_import.py"))
        importer = importlib.util.module_from_spec(spec); spec.loader.exec_module(importer)
        self.request["snapshot"] = copy.deepcopy(self.snapshot)
        reviewed = importer.pointer_preview(self.request)
        native_sql = importer.pointer_apply_sql(self.request, reviewed["digest"])
        self.assertIn(native_reply, native_sql)
        self.assertIn("post_order_allocator", native_sql)
        self.assertIn('LOCK TABLE "flaskbb".aip_migrate_meta, "flaskbb".topic, "flaskbb".post, "flaskbb".post_order, "flaskbb".topic_first_post IN ACCESS EXCLUSIVE MODE', native_sql)
        self.request["snapshot"]["post_orders"][-1]["source_id"] = 102
        self.request["snapshot"]["post_order_allocator"] = {"last_value": 102, "is_called": True}
        with self.assertRaisesRegex(ValueError, "PLAN_CHANGED"):
            importer.pointer_apply_sql(self.request, reviewed["digest"])

    def test_target_identity_and_current_snapshot_are_digest_bound(self):
        before = self.make_plan()["digest"]
        self.snapshot["posts"][0]["topic_uuid"] = B
        with self.assertRaises(ValueError):
            self.make_plan()
        self.snapshot["posts"][0]["topic_uuid"] = A
        self.snapshot["posts"].reverse()
        self.assertEqual(self.make_plan()["digest"], before)

    def test_allocator_is_snapshot_bound_and_must_be_ahead_of_existing_orders(self):
        before = self.make_plan()["snapshot_digest"]
        self.snapshot["post_order_allocator"] = {"last_value": 77, "is_called": False}
        with self.assertRaisesRegex(ValueError, "allocator"):
            self.make_plan()
        self.snapshot["post_order_allocator"] = {"last_value": 100, "is_called": True}
        self.assertNotEqual(self.make_plan()["snapshot_digest"], before)

    def test_next_allocator_value_must_exceed_source_high_water_and_existing_orders(self):
        spec = importlib.util.spec_from_file_location("post_order_import", MODULE.with_name("post_order_import.py"))
        importer = importlib.util.module_from_spec(spec); spec.loader.exec_module(importer)
        for allocator, next_value in [({"last_value": 80, "is_called": False}, 80),
                                      ({"last_value": 99, "is_called": False}, 99)]:
            with self.subTest(allocator=allocator):
                self.snapshot["post_order_allocator"] = allocator
                with self.assertRaisesRegex(ValueError, "allocator.*high_water|high_water.*allocator"):
                    self.make_plan()
                with self.assertRaisesRegex(ValueError, "allocator.*high_water|high_water.*allocator"):
                    importer.pointer_preview(self.request)
                self.assertLessEqual(next_value, self.source["high_water"])

        for allocator, next_value in [({"last_value": 99, "is_called": True}, 100),
                                      ({"last_value": 100, "is_called": False}, 100)]:
            with self.subTest(allocator=allocator):
                self.snapshot["post_order_allocator"] = allocator
                self.assertEqual(allocator["last_value"] + int(allocator["is_called"]), next_value)
                self.assertEqual(len(self.make_plan()["insert_first_posts"]), 2)
                self.assertEqual(len(importer.pointer_preview(self.request)["pointer_plan"]["insert_first_posts"]), 2)

    def test_pointer_apply_sql_rechecks_and_writes_only_missing_links(self):
        spec = importlib.util.spec_from_file_location("post_order_import", MODULE.with_name("post_order_import.py"))
        importer = importlib.util.module_from_spec(spec); spec.loader.exec_module(importer)
        report = importer.pointer_preview(self.request)
        changed_target = copy.deepcopy(self.request); changed_target["target"]["facts_digest"] = "c" * 64
        self.assertNotEqual(importer.pointer_preview(changed_target)["digest"], report["digest"])
        sql = importer.pointer_apply_sql(self.request, report["digest"])
        self.assertIn("pg_advisory_xact_lock", sql)
        self.assertIn("LOCK TABLE", sql)
        self.assertIn('LOCK TABLE "flaskbb".aip_migrate_meta, "flaskbb".topic, "flaskbb".post, "flaskbb".post_order, "flaskbb".topic_first_post IN ACCESS EXCLUSIVE MODE', sql)
        self.assertIn("topic_first_post", sql)
        self.assertIn("post_order", sql.lower())
        self.assertIn("post_order_allocator", sql.lower())
        self.assertIn("TOPIC_FIRST_POST_SNAPSHOT_CHANGED", sql)
        for forbidden in ("source_order", "RESTART", "setval", "nextval", "alter sequence",
                          "mutation_audit", "last_post", "content"):
            self.assertNotIn(forbidden, sql.lower())
        self.assertNotRegex(sql.lower(), r"(?:insert|update|delete)\s+(?:into\s+)?\"?flaskbb\"?\.post_order")
        self.assertEqual(sql.count("INSERT INTO"), 2)
        self.assertIn("BEGIN;", sql); self.assertIn("COMMIT;", sql)
        self.assertFalse(report["source_provenance_verified"])
        self.assertIn("FIRST_POST_TARGET_CHANGED", sql)
        self.assertIn("facts_digest", sql); self.assertIn("structure_digest", sql)
        self.assertIn("TOPIC_FIRST_POST_SNAPSHOT_CHANGED", sql)
        snap_sql = importer.snapshot_sql("flaskbb", None, first_posts_only=True)
        self.assertNotIn("RESTART", snap_sql)
        self.assertIn("post_order", snap_sql.lower())
        self.assertIn("post_order_allocator", snap_sql.lower())
        with self.assertRaisesRegex(ValueError, "PLAN_CHANGED"):
            importer.pointer_apply_sql(self.request, "0" * 64)

    def test_both_cli_modes_require_explicit_first_posts_flag(self):
        payload = json.dumps({"pointer_export": self.pointer_export, "source_inventory": self.source_inventory,
                              "identity_map": self.identity_map,
                              "snapshot": self.snapshot})
        result = subprocess.run([sys.executable, str(MODULE), "--first-posts-only"], input=payload,
                                text=True, capture_output=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout)["mode"], "first-posts-only")
        default = subprocess.run([sys.executable, str(MODULE)], input=payload, text=True, capture_output=True)
        self.assertEqual(default.returncode, 1)
        self.assertEqual(default.stdout, "")
        missing_inventory = copy.deepcopy(self.request)
        del missing_inventory["source_inventory"]
        result = subprocess.run([sys.executable, str(MODULE), "--first-posts-only"],
                                input=json.dumps({k: missing_inventory[k]
                                                  for k in ("pointer_export", "identity_map", "snapshot")}),
                                text=True, capture_output=True)
        self.assertEqual(result.returncode, 1)
        self.assertEqual(result.stdout, "")
        self.assertIn("source_inventory", result.stderr)


if __name__ == "__main__":
    unittest.main()
