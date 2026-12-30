import io
from pathlib import Path
import tarfile
import tempfile
import unittest

from replay_safety import may_allocate, stage_regular_archive, verify_owned_scope


class FixtureSafetyTest(unittest.TestCase):
    def exercise(self, startup, workload, teardown):
        trace = []
        def step(label, status):
            def call():
                trace.append(label)
                return status
            return call
        receipt = verify_owned_scope(step("prepare", startup), step("observe", workload),
                                     step("dispose", teardown))
        return receipt, trace

    def test_happy_scope_orders_and_disposes(self):
        receipt, trace = self.exercise(0, 0, 0)
        self.assertEqual(trace, ["prepare", "observe", "dispose"])
        self.assertTrue(receipt.passed)
        self.assertEqual((receipt.startup, receipt.workload, receipt.teardown), (0, 0, 0))

    def test_failed_preparation_still_disposes_and_skips_workload(self):
        receipt, trace = self.exercise(14, 0, 0)
        self.assertEqual(trace, ["prepare", "dispose"])
        self.assertEqual((receipt.startup, receipt.workload, receipt.teardown), (14, None, 0))
        self.assertFalse(receipt.passed)

    def test_two_failures_are_both_visible(self):
        receipt, trace = self.exercise(0, 7, 8)
        self.assertEqual((receipt.workload, receipt.teardown), (7, 8))
        self.assertFalse(receipt.passed)
        self.assertEqual(trace[-1], "dispose")

    def test_raised_workload_and_startup_each_cleanup_once(self):
        def raise_fixture():
            raise RuntimeError("local fixture error")
        for startup, workload in ((lambda: 0, raise_fixture), (raise_fixture, lambda: 0)):
            trace = []
            with self.assertRaisesRegex(RuntimeError, "local fixture error"):
                verify_owned_scope(startup, workload, lambda: trace.append("dispose") or 0)
            self.assertEqual(trace, ["dispose"])

    def test_existing_resource_identifiers_fail_closed(self):
        for occupied in ("resource-12\n", " resource-12 ", "a\nb"):
            self.assertFalse(may_allocate(occupied))
        self.assertTrue(may_allocate(""))
        self.assertTrue(may_allocate(" \n\t"))

    @staticmethod
    def archive(entries):
        memory = io.BytesIO()
        with tarfile.open(fileobj=memory, mode="w") as archive:
            for name, kind, value in entries:
                member = tarfile.TarInfo(name)
                member.type = kind
                if kind == tarfile.REGTYPE:
                    member.size = len(value)
                    archive.addfile(member, io.BytesIO(value))
                elif kind in (tarfile.SYMTYPE, tarfile.LNKTYPE):
                    member.linkname = value
                    archive.addfile(member)
                else:
                    archive.addfile(member)
        return memory.getvalue()

    def test_escape_links_and_special_entries_fail_before_writing(self):
        refusals = [("../outside", tarfile.REGTYPE, b"x"),
                    ("/outside", tarfile.REGTYPE, b"x"),
                    ("nested/alias", tarfile.SYMTYPE, "outside"),
                    ("nested/alias", tarfile.LNKTYPE, "ok"),
                    ("device", tarfile.FIFOTYPE, b""),
                    ("nested\\outside", tarfile.REGTYPE, b"x")]
        with tempfile.TemporaryDirectory() as folder:
            home = Path(folder)
            target = home / "fixture"
            target.mkdir()
            for forbidden in refusals:
                with self.subTest(forbidden=forbidden[0]), self.assertRaises(ValueError):
                    stage_regular_archive(self.archive([("valid", tarfile.REGTYPE, b"safe"), forbidden]), target)
                self.assertEqual(list(target.iterdir()), [])
                self.assertEqual(list(home.iterdir()), [target])

    def test_normal_regular_archive_is_published(self):
        with tempfile.TemporaryDirectory() as folder:
            target = Path(folder) / "scope"
            target.mkdir()
            stage_regular_archive(self.archive([
                ("measurements", tarfile.DIRTYPE, b""),
                ("measurements/reference.txt", tarfile.REGTYPE, b"42"),
                ("report.txt", tarfile.REGTYPE, b"complete")]), target)
            self.assertEqual((target / "measurements/reference.txt").read_bytes(), b"42")
            self.assertEqual((target / "report.txt").read_text(), "complete")

    def test_duplicate_paths_and_byte_budget_never_leave_partial_output(self):
        with tempfile.TemporaryDirectory() as folder:
            target = Path(folder) / "scope"
            target.mkdir()
            good = ("reference.txt", tarfile.REGTYPE, b"42")
            for entries, kwargs in (([good, good], {}), ([good], {"byte_limit": 1}),
                                    ([good], {"member_limit": 0})):
                with self.assertRaises(ValueError):
                    stage_regular_archive(self.archive(entries), target, **kwargs)
                self.assertEqual(list(target.iterdir()), [])

    def test_nonempty_or_link_destination_is_not_overwritten(self):
        with tempfile.TemporaryDirectory() as folder:
            home = Path(folder)
            target = home / "scope"
            target.mkdir()
            item = target / "receipt.txt"
            item.write_text("original")
            archive = self.archive([("receipt.txt", tarfile.REGTYPE, b"replacement")])
            with self.assertRaises(ValueError):
                stage_regular_archive(archive, target)
            self.assertEqual(item.read_text(), "original")
            alias = home / "alias"
            alias.symlink_to(target, target_is_directory=True)
            with self.assertRaises(ValueError):
                stage_regular_archive(archive, alias)
            self.assertEqual(item.read_text(), "original")
