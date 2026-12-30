"""Copy the Flimru package for isolated builds, keeping source paths intact."""
import os
from pathlib import Path
import shutil

PACKAGE = Path(__file__).resolve().parents[1]
EXCLUDED = {
    "__pycache__", "build", "cache", "dist", "docs", "generated", "node_modules",
    "out", "packages", "target", "vendor",
}


def is_source_dir(path):
    # A nested manifest starts a separate package.
    return (path.name not in EXCLUDED and not path.name.startswith(".")
            and not path.is_symlink() and not (path / "package.blood").exists())


def copy_package(destination, source=PACKAGE):
    """Include the root manifest, lock, and all in-package sources and tests."""
    for folder, dirs, files in os.walk(source):
        root = Path(folder)
        dirs[:] = [d for d in dirs if is_source_dir(root / d)]
        for name in files:
            path = root / name
            if name.startswith(".") or path.is_symlink() or not path.is_file():
                continue
            if path.suffix != ".blood" or name.endswith(".generated.blood"):
                continue
            target = destination / path.relative_to(source)
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(path, target)
    shutil.copyfile(source / "package.lock", destination / "package.lock")
