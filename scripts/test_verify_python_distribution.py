import importlib.util
import io
from pathlib import Path
import tarfile
import tempfile
import unittest
import warnings
import zipfile

SCRIPT = Path(__file__).with_name("verify-python-distribution.py")
spec = importlib.util.spec_from_file_location("verify_dist", SCRIPT)
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
NAME = "Neutral.Probe_SDK"
VERSION = "1.0.0rc1"
STEM = "neutral_probe_sdk-1.0.0rc1"
INFO = STEM + ".dist-info"
METADATA = (f"Metadata-Version: 2.4\nName: {NAME}\nVersion: {VERSION}\nRequires-Python: >=3.9\n"
            "Description-Content-Type: text/markdown\n\n# AIP Python SDK\n").encode()
WHEEL = b"Wheel-Version: 1.0\nRoot-Is-Purelib: true\nTag: py3-none-any\n"


def wheel_members():
    return [(INFO + "/METADATA", METADATA), (INFO + "/WHEEL", WHEEL), (INFO + "/licenses/LICENSE", b"MIT"),
            (INFO + "/RECORD", b"record"), ("aip_sdk/__init__.py", b"pass"), ("aip_sdk/py.typed", b"")]


def sdist_members():
    return [(STEM + "/" + name, data) for name, data in [("PKG-INFO", METADATA), ("LICENSE", b"MIT"),
            ("README.md", b"# AIP Python SDK"), ("pyproject.toml", b"[project]"), ("aip_sdk/__init__.py", b"pass"), ("aip_sdk/py.typed", b"")]]


class DistributionTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.wheel = self.root / (STEM + "-py3-none-any.whl")
        self.sdist = self.root / (STEM + ".tar.gz")

    def build(self, kind, members):
        if kind == "wheel":
            with warnings.catch_warnings():
                warnings.simplefilter("ignore", UserWarning)
                with zipfile.ZipFile(self.wheel, "w") as archive:
                    for name, data in members:
                        archive.writestr(name, data)
        else:
            with tarfile.open(self.sdist, "w:gz") as archive:
                for name, data in members:
                    entry = tarfile.TarInfo(name)
                    entry.size = len(data)
                    archive.addfile(entry, io.BytesIO(data))

    def verify(self, kind):
        module.verify(NAME, VERSION, "aip_sdk", **{kind: getattr(self, kind)})

    def test_both_exact_distributions_and_independent_checks(self):
        self.build("wheel", wheel_members())
        self.build("sdist", sdist_members())
        module.verify(NAME, VERSION, "aip_sdk", self.wheel, self.sdist)
        self.verify("wheel")
        self.verify("sdist")

    def test_metadata_identity_dependency_and_duplicate_headers(self):
        for kind, members in (("wheel", wheel_members()), ("sdist", sdist_members())):
            for bad in (METADATA.replace(NAME.encode(), b"NeutralXProbe_SDK"), METADATA.replace(VERSION.encode(), b"1.0.0"),
                        METADATA.replace(b"Requires-Python: >=3.9", b"Requires-Python: >=3.12"),
                        METADATA.replace(b"\n\n", b"\nRequires-Dist: extra\n\n"),
                        METADATA.replace(b"\n\n", b"\nName: duplicate\n\n")):
                with self.subTest(kind=kind, bad=bad):
                    self.build(kind, [(members[0][0], bad)] + members[1:])
                    with self.assertRaises(ValueError):
                        self.verify(kind)

    def test_duplicate_unexpected_and_missing_members(self):
        for kind, members in (("wheel", wheel_members()), ("sdist", sdist_members())):
            for bad in (members + [members[0]], members + [("unexpected/file", b"x")], members + [("../file", b"x")], members[:-1]):
                with self.subTest(kind=kind, bad=bad[-1][0]):
                    self.build(kind, bad)
                    with self.assertRaises((ValueError, KeyError)):
                        self.verify(kind)

    def test_non_regular_members(self):
        self.build("wheel", wheel_members())
        with zipfile.ZipFile(self.wheel, "a") as archive:
            info = zipfile.ZipInfo("aip_sdk/link")
            info.create_system = 3
            info.external_attr = 0o120777 << 16
            archive.writestr(info, "target")
        with self.assertRaisesRegex(ValueError, "non-regular"):
            self.verify("wheel")
        self.build("sdist", sdist_members())
        with tarfile.open(self.sdist, "w:gz") as archive:
            entry = tarfile.TarInfo(STEM + "/link")
            entry.type = tarfile.SYMTYPE
            entry.linkname = "target"
            archive.addfile(entry)
        with self.assertRaisesRegex(ValueError, "non-regular"):
            self.verify("sdist")

    def test_wheel_platform_tag_and_filename(self):
        self.build("wheel", [(name, WHEEL.replace(b"py3-none-any", b"cp313-none-linux_x86_64") if name.endswith("/WHEEL") else data)
                             for name, data in wheel_members()])
        with self.assertRaisesRegex(ValueError, "Tag"):
            self.verify("wheel")
        with self.assertRaisesRegex(ValueError, "filename"):
            module.verify(NAME, VERSION, "aip_sdk", self.root / "wrong.whl")


if __name__ == "__main__":
    unittest.main()
