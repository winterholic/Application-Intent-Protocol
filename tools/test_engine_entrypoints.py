"""Pure filesystem controls for the formal/compatibility compilation boundary."""
import copy
import importlib.util
from pathlib import Path
import tempfile
import unittest

spec = importlib.util.spec_from_file_location("ownership", Path(__file__).with_name("check-engine-ownership.py"))
guard = importlib.util.module_from_spec(spec)
spec.loader.exec_module(guard)


class EntrypointsTest(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        root = Path(directory.name).resolve()
        self.formal = root / "engine/aip-definition"
        self.wrapper = root / "spikes/spike-v1-fixture"
        (self.formal / "src").mkdir(parents=True)
        self.wrapper.mkdir(parents=True)
        (self.formal / "src/lib.rs").touch()
        self.new = {"package": {"name": "spike-v1-fixture"}}
        self.old = {"package": {"name": "spike-v1-fixture"}, "lib": {"path": "../../engine/aip-definition/src/lib.rs"}}

    def check(self, old=None, new=None):
        return guard.check_entrypoints("spike-v1-fixture", self.wrapper, self.formal,
                                       self.old if old is None else old, self.new if new is None else new)

    def test_same_formal_library_and_no_build_hook(self):
        self.assertEqual(self.check(), [])
        new = copy.deepcopy(self.new)
        new["lib"] = {"path": "src/lib.rs"}
        self.assertEqual(self.check(new=new), [])

    def test_formal_and_wrapper_redirects_are_detected(self):
        (self.formal / "src/other.rs").touch()
        new = copy.deepcopy(self.new)
        new["lib"] = {"path": "src/other.rs"}
        self.assertTrue(any("formal library" in error for error in self.check(new=new)))
        old = copy.deepcopy(self.old)
        old["lib"]["path"] = "../../engine/aip-definition/src/other.rs"
        self.assertTrue(any("historical library" in error for error in self.check(old=old)))
        new = {"package": {"name": "spike-v1-fixture", "autolib": False}}
        self.assertTrue(any("formal library" in error for error in self.check(new=new)))

    def test_missing_or_symlinked_canonical_library_is_detected(self):
        library = self.formal / "src/lib.rs"
        library.unlink()
        self.assertEqual(len(self.check()), 2)
        other = self.formal / "src/other.rs"
        other.touch()
        library.symlink_to(other)
        self.assertEqual(len(self.check()), 2)

    def test_automatic_build_hook_is_a_compile_input(self):
        (self.wrapper / "build.rs").touch()
        self.assertTrue(any("build hook differs" in error for error in self.check()))
        (self.wrapper / "build.rs").unlink()
        (self.formal / "build.rs").touch()
        self.assertTrue(any("build hook differs" in error for error in self.check()))
        (self.wrapper / "build.rs").touch()
        self.assertTrue(any("build hook differs" in error for error in self.check()))

    def test_explicit_shared_build_hook_and_disabled_default(self):
        (self.formal / "build.rs").touch()
        old = copy.deepcopy(self.old)
        old["package"]["build"] = "../../engine/aip-definition/build.rs"
        self.assertEqual(self.check(old=old), [])
        old["package"]["build"] = False
        new = copy.deepcopy(self.new)
        new["package"]["build"] = False
        (self.wrapper / "build.rs").touch()
        self.assertEqual(self.check(old=old, new=new), [])

    def test_missing_or_outside_owner_build_hook_is_detected(self):
        old = copy.deepcopy(self.old)
        old["package"]["build"] = "missing.rs"
        self.assertTrue(any("missing or invalid build script" in error for error in self.check(old=old)))
        (self.wrapper / "build.rs").touch()
        new = copy.deepcopy(self.new)
        new["package"]["build"] = "../../spikes/spike-v1-fixture/build.rs"
        self.assertTrue(any("outside its engine owner" in error for error in self.check(new=new)))


if __name__ == "__main__":
    unittest.main()
