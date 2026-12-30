"""Verify the copy used by the footprint and Linux build drivers."""
from pathlib import Path
import sys
import tempfile
import unittest

sys.dont_write_bytecode = True
from package_sources import copy_package


class PackageSourcesTest(unittest.TestCase):
    def test_nested_sources_keep_paths_and_contents(self):
        include = {
            "main.blood", "package.blood", "package.lock", "launch/discovery.blood",
            "worktrees/discovery.blood", "ui/input/keys.blood", "ui/input/keys_tests.blood",
        }
        exclude = {
            ".build/flimru", ".build/tmp.blood", "cache/object.blood", "vendor/lib.blood",
            "ui/.cache/data.blood", "ui/input/.temp.blood", "ui/input/keys.generated.blood",
            "ui/input/package.lock", "generated/code.blood", "docs/example.blood",
            "another/package.blood", "another/src/lib.blood", "tests/driver.py",
        }
        with tempfile.TemporaryDirectory() as tmp:
            src, dst = Path(tmp) / "src", Path(tmp) / "copy"
            for name in include | exclude:
                path = src / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(name)
            (src / "link.blood").symlink_to(src / "main.blood")
            (src / "alias").symlink_to(src / "ui", target_is_directory=True)
            copy_package(dst, src)
            copied = {str(p.relative_to(dst)): p.read_text() for p in dst.rglob("*") if p.is_file()}
            self.assertEqual(copied, {name: name for name in include})


if __name__ == "__main__":
    unittest.main()
