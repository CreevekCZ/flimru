#!/usr/bin/env python3
"""Measure a fresh build, a repeat and an edit in one owned disposable copy."""
from pathlib import Path
import os
import shutil
import stat
import subprocess
import tempfile
import time
import sys

PACKAGE = Path(__file__).resolve().parents[1]


def measure(label, root):
    files = 0
    sizes = {}
    for parent, _, names in os.walk(root):
        for name in names:
            path = Path(parent) / name
            info = path.lstat()
            if stat.S_ISREG(info.st_mode):
                files += 1
                key = info.st_dev, info.st_ino
                sizes[key] = info.st_size, info.st_blocks * 512, str(path.relative_to(root))
    print(label, f'{files:,} regular files, {len(sizes):,} distinct files, '
          f'{sum(n for n, _, _ in sizes.values()):,} logical bytes, '
          f'{sum(n for _, n, _ in sizes.values()):,} allocated bytes')
    for threshold in (1, 10, 100):
        total = sum(n >= threshold*1048576 for n, _, _ in sizes.values())
        print(f'  {total:,} distinct files of at least {threshold} MiB')
    for n, _, name in sorted(sizes.values(), reverse=True)[:3]:
        print(f'  {n:,} bytes  {name}')


def main():
    compiler = shutil.which('blood')
    assert compiler, 'Install Blood and put it on PATH'
    subprocess.run([compiler, '--version'], check=True)
    with tempfile.TemporaryDirectory(prefix='flimru-footprint-') as name:
        tmp = Path(name)
        project = tmp / 'flimru'
        build = project / '.build'
        build.mkdir(parents=True)
        for src in [*PACKAGE.glob('*.blood'), PACKAGE / 'package.lock']:
            shutil.copyfile(src, project / src.name)
        env = dict(os.environ, TMPDIR=str(tmp/'tmp'), BLOOD_DB=str(tmp/'db'),
                   XDG_CACHE_HOME=str(tmp/'cache'), BLOOD_PKG_CACHE=str(tmp/'packages'),
                   CLANG_MODULE_CACHE_PATH=str(tmp/'clang'))
        if sys.platform == 'darwin':
            env['MACOSX_DEPLOYMENT_TARGET'] = '14.4'
        (tmp/'tmp').mkdir()
        subprocess.run([compiler, 'pkg', 'fetch'], env=env, cwd=project, check=True)
        assert (project / "package.lock").read_bytes() == (PACKAGE / "package.lock").read_bytes()
        measure('Package cache including source mirror', tmp/'packages')
        for label in ('Clean', 'Repeat', 'One line edit'):
            if label == 'One line edit':
                source = project / 'main.blood'
                text = source.read_text()
                before = 'return output("flimru 0.3.1'
                assert text.count(before) == 1
                source.write_text(text.replace(before, before + '-measure'))
            start = time.monotonic()
            subprocess.run([compiler, '--frozen', 'build', '--offline', '-o', '.build/flimru'],
                           env=env, cwd=project, check=True)
            print(label, f'{time.monotonic() - start:.2f} s')
            subprocess.run([build/'flimru', '--version'], env=env, cwd=project, check=True)
            for path in [tmp/'db', tmp/'cache', tmp/'tmp', tmp/'clang', build]:
                if path.exists():
                    measure(path.name, path)
    if (PACKAGE.parent/'target').is_dir():
        measure('Existing Rust target, accumulated', PACKAGE.parent/'target')


if __name__ == '__main__':
    main()
