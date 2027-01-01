import contextlib
import io
import json
from pathlib import Path
import subprocess
import tempfile
import unittest

from repository_inventory import inventory, main


class InventoryTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.repo = Path(self.tmp.name)
        self.git("init", "-q")
        self.git("config", "user.name", "Fixture")
        self.git("config", "user.email", "fixture@example.invalid")

    def git(self, *args):
        return subprocess.check_output(["git", "-C", str(self.repo), *args])

    def commit(self):
        self.git("add", ".")
        self.git("commit", "-qm", "fixture")

    def test_paths_content_and_frozen_commit(self):
        (self.repo / "Example-tag.txt").write_text("nothing\n", encoding="utf-8")
        (self.repo / "other.txt").write_text("nothing\nEXAMPLE-tag SECRET_SAMPLE\nexample-tag\n", encoding="utf-8")
        (self.repo / "no-match.txt").write_text("unrelated\n", encoding="utf-8")
        self.commit()
        sha = self.git("rev-parse", "HEAD").decode().strip()
        (self.repo / "other.txt").write_text("changed but uncommitted\n", encoding="utf-8")
        report = inventory(self.repo, sha, ["example-tag"], 1024)
        self.assertEqual(report["commit"], sha)
        self.assertEqual(report["blobs"], 3)
        self.assertEqual(report["matched_files"], 2)
        self.assertEqual(report["matches"], [
            {"path": "Example-tag.txt", "path_match": True, "line_numbers": []},
            {"path": "other.txt", "path_match": False, "line_numbers": [2, 3]},
        ])
        self.assertNotIn("SECRET_SAMPLE", json.dumps(report))
        self.assertFalse(report["clean"])

    def test_unscanned_is_not_clean_and_paths_still_checked(self):
        (self.repo / "tag-binary").write_bytes(b"\0tag")
        (self.repo / "invalid").write_bytes(b"\xff")
        (self.repo / "large").write_text("1234567890", encoding="utf-8")
        (self.repo / "small").write_text("ok", encoding="utf-8")
        self.commit()
        report = inventory(self.repo, "HEAD", ["tag"], 5)
        self.assertEqual(report["matched_files"], 1)
        self.assertEqual({x["reason"] for x in report["skipped"]}, {"binary", "non_utf8", "size_limit"})
        self.assertFalse(report["clean"])

    def test_literal_and_clean_cli_exit(self):
        (self.repo / "file").write_text("a.b\naxb\n", encoding="utf-8")
        self.commit()
        report = inventory(self.repo, "HEAD", ["a.b"], 1024)
        self.assertEqual(report["matches"][0]["line_numbers"], [1])
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(main(["--repo", str(self.repo), "--term", "absent", "--require-clean"]), 0)
            self.assertEqual(main(["--repo", str(self.repo), "--term", "a.b", "--require-clean"]), 1)
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(main(["--repo", str(self.repo)]), 2)

    def test_replacement_objects_do_not_change_pinned_inventory(self):
        path = self.repo / "original.txt"
        path.write_text("original-marker\n", encoding="utf-8")
        self.commit()
        sha = self.git("rev-parse", "HEAD").decode().strip()
        original = self.git("rev-parse", "HEAD:original.txt").decode().strip()
        path.write_text("replacement-marker\n", encoding="utf-8")
        replacement = self.git("hash-object", "-w", str(path)).decode().strip()
        self.git("replace", original, replacement)
        report = inventory(self.repo, sha, ["original-marker"], 1024)
        self.assertEqual(report["matches"], [{"path": "original.txt", "path_match": False, "line_numbers": [1]}])
        self.assertTrue(inventory(self.repo, sha, ["replacement-marker"], 1024)["clean"])

    def test_external_lfs_content_remains_unscanned(self):
        (self.repo / "asset.txt").write_text(
            "version https://git-lfs.github.com/spec/v1\noid sha256:" + "a" * 64 + "\nsize 123\n", encoding="utf-8")
        (self.repo / "ordinary.txt").write_text("version https://git-lfs.github.com/spec/v1 is documented here\n", encoding="utf-8")
        self.commit()
        report = inventory(self.repo, "HEAD", ["absent"], 1024)
        self.assertEqual(report["skipped"], [{"path": "asset.txt", "reason": "lfs_pointer"}])
        self.assertFalse(report["clean"])
        self.assertEqual(report["blobs"], 2)
        self.assertEqual(inventory(self.repo, "HEAD", ["git-lfs"], 1024)["matched_files"], 2)
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(main(["--repo", str(self.repo), "--term", "absent", "--require-clean"]), 1)

    def test_unicode_and_odd_path(self):
        (self.repo / "line\nbreak.txt").write_text("다른 말\nStraße\n", encoding="utf-8")
        self.commit()
        report = inventory(self.repo, "HEAD", ["STRASSE"], 1024)
        self.assertEqual(report["matches"][0]["path"], "line\nbreak.txt")
        self.assertEqual(report["matches"][0]["line_numbers"], [2])


if __name__ == "__main__":
    unittest.main()
