import importlib.util
import unittest
from pathlib import Path


def load_audit():
    script = Path(__file__).with_name("audit-extension-projections.py")
    spec = importlib.util.spec_from_file_location("projection_audit", script)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


AUDIT = load_audit()


def candidate(name="first", cap="5000", sort="BY_ID"):
    return f"""
async def {name}(ctx):
    rows = await helper._read_all(ctx, {{"read": "Video", "select": ["id", "title"], "sort": {sort}}},
                                  cap={cap}, cursor=True)
    return rows
"""


class ProjectionAuditTest(unittest.TestCase):
    def test_keeps_explicit_cap_and_sort_differences(self):
        report = AUDIT.audit([("a.py", candidate()), ("b.py", candidate("second", "15000", "other.BY_ID"))])
        self.assertEqual(report["candidateCalls"], 2)
        groups = report["repeatedProjectionGroups"]
        self.assertEqual(len(groups), 1)
        self.assertEqual([r["capExpression"] for r in groups[0]["occurrences"]], ["5000", "15000"])
        self.assertEqual([r["sortExpression"] for r in groups[0]["occurrences"]], ["BY_ID", "other.BY_ID"])

    def test_dynamic_filtered_or_unbounded_projections_excluded(self):
        base = candidate()
        cases = [base.replace("cursor=True", "cursor=False"),
                 base.replace("cap=5000", "cap=get_cap()"),
                 base.replace("cap=5000", "cap=0"),
                 base.replace('"sort": BY_ID', '"sort": BY_ID, "filter": SOME_POLICY'),
                 base.replace('["id", "title"]', 'FIELDS'),
                 base.replace('["id", "title"]', '["id", "id"]'),
                 base.replace("helper._read_all(ctx", "helper._read_all(other_ctx")]
        for source in cases:
            with self.subTest(source=source):
                self.assertEqual(AUDIT.audit([("dynamic.py", source)])["candidateCalls"], 0)

    def test_mixed_effects_not_recommendations(self):
        source = candidate().replace("    return rows", '    await ctx.data.apply("Video", "publish", [])\n    return rows')
        report = AUDIT.audit([("mixed.py", source), ("safe.py", candidate())])
        self.assertEqual(report["candidateCalls"], 1)
        self.assertEqual(report["repeatedProjectionGroups"], [])
        self.assertIn("ctx.data.apply", report["excludedContextEffects"][0]["operations"])

    def test_unresolved_context_and_nested_scope_are_not_candidates(self):
        base = candidate()
        cases = [
            base.replace("    return rows", "    await mutate(ctx)\n    return rows"),
            base.replace("    return rows", "    alias = ctx\n    await alias.data.apply('Video', 'delete', [])\n    return rows"),
            base.replace("    return rows", "    fn = ctx.data.apply\n    await fn('Video', 'delete', [])\n    return rows"),
            base.replace("    return rows", "    await mutate(value=ctx)\n    return rows"),
            base.replace("    return rows", "    await mutate([ctx])\n    return rows"),
            base.replace("    return rows", "    ctx = other\n    return rows"),
            base.replace("    return rows", "    async def deferred():\n        await ctx.data.apply('Video', 'delete', [])\n    return rows"),
        ]
        for source in cases:
            with self.subTest(source=source):
                report = AUDIT.audit([("mixed.py", source), ("safe.py", candidate())])
                self.assertEqual(report["candidateCalls"], 1)
                self.assertEqual(report["repeatedProjectionGroups"], [])
                self.assertIn("unresolved-context-use", [r["reason"] for r in report["excludedContextEffects"]])
        nested_only = "async def parent(ctx):\n" + "\n".join("    " + line for line in base.strip().splitlines()) + "\n"
        self.assertEqual(AUDIT.audit([("nested.py", nested_only)])["candidateCalls"], 0)

    def test_direct_read_and_reject_and_unrelated_nested_helper_still_candidates(self):
        source = candidate().replace("    return rows", "    await ctx.data.read({})\n    if not rows: raise ctx.reject('EMPTY', 'empty')\n    def identity(x):\n        return x\n    return rows")
        self.assertEqual(AUDIT.audit([("safe.py", source)])["candidateCalls"], 1)

    def test_independent_calibration_projection_and_effectful_peer(self):
        independent_read = """
async def list_calibrations(ctx):
    return await helper._read_all(ctx, {"read": "Calibration", "select": ["id", "label"], "sort": BY_ID},
                                  cap=120, cursor=True)
"""
        independent_effect = """
async def close_calibrations(ctx):
    rows = await helper._read_all(ctx, {"read": "Calibration", "select": ["id", "label"], "sort": BY_ID},
                                  cap=120, cursor=True)
    await ctx.data.apply("Calibration", "close", [])
    return rows
"""
        report = AUDIT.audit([("read.py", independent_read), ("close.py", independent_effect)])
        self.assertEqual(report["candidateCalls"], 1)
        self.assertEqual(report["repeatedProjectionGroups"], [])
        self.assertTrue(any(r["function"] == "close_calibrations" and "ctx.data.apply" in r["operations"]
                            for r in report["excludedContextEffects"]))


if __name__ == "__main__":
    unittest.main()
