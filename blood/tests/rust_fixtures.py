"""Compile only the original terminal tests. Direct them at a supplied Blood executable."""
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]


def build(harness, binary, *, isolated_endpoint=False):
    harness.mkdir(exist_ok=True)
    tests = ROOT / 'tests'
    if isolated_endpoint:
        # Keep the installed owner's private socket and all live sessions separate.
        tests = Path(shutil.copytree(tests, harness / 'tests', dirs_exist_ok=True))
        support = tests / 'support/shared_sessions_pty.rs'
        original = support.read_text()
        assert original.count('/tmp/flimru-{uid}') == 1
        support.write_text(original.replace('/tmp/flimru-{uid}', '/tmp/flimru-blood-{uid}'))
    source = (tests / 'terminal_flow.rs').read_text()
    assert 'flimru::config_reload::MAX_LAUNCH_FILE_BYTES' in source
    # The tests reference one Rust library constant. Preserve its value without
    # linking or building the launcher or changing the test source.
    value = re.search(r'pub const MAX_LAUNCH_FILE_BYTES: usize = ([0-9 *]+);',
                      (ROOT / 'src/config_reload.rs').read_text()).group(1)
    (harness / 'lib.rs').write_text('pub mod config_reload { pub const MAX_LAUNCH_FILE_BYTES: usize = ' + value + '; }\n')
    deps = {'portable-pty', 'tempfile', 'vt100', 'sha2', 'libc', 'serde_json', 'crossterm'}
    lines = [line for line in (ROOT / 'Cargo.toml').read_text().splitlines() if line.split(' = ')[0] in deps and 'use-dev-tty' not in line]
    (harness / 'Cargo.toml').write_text(f"""
[package]
name = "flimru"
version = "0.3.1"
edition = "2024"
[lib]
path = "lib.rs"
[[test]]
name = "terminal_flow"
path = "{tests / 'terminal_flow.rs'}"
[dependencies]
{os.linesep.join(lines)}
[profile.test]
debug = 0
incremental = false
""")
    if not (harness / 'Cargo.lock').exists():
        (harness / 'Cargo.lock').write_bytes((ROOT / 'Cargo.lock').read_bytes())
    env = dict(os.environ, CARGO_BIN_EXE_flimru=str(binary), CARGO_TARGET_DIR=str(harness / 'target'))
    result = subprocess.run(['cargo', 'test', '--test', 'terminal_flow', '--no-run',
                             '--message-format=json'], cwd=harness, text=True, capture_output=True, env=env)
    import json
    for line in result.stdout.splitlines():
        msg = json.loads(line)
        if msg.get('reason') == 'compiler-message':
            print(msg['message']['rendered'], file=sys.stderr)
        if msg.get('executable') and msg['target']['name'] == 'terminal_flow':
            return msg['executable']
    raise RuntimeError(result.stderr)


if __name__ == '__main__':
    binary = Path(sys.argv[1]).resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='flimru-harness-') as tmp:
        flags = sys.argv[2:]
        use_original = '--original-endpoint' in flags
        if use_original:
            flags.remove('--original-endpoint')
        exe = build(Path(tmp), binary, isolated_endpoint=not use_original)
        guard = Path(tmp) / 'guard'
        guard.mkdir()
        for name in ['flutter', 'fvm']:
            tool = guard / name
            tool.write_text('#!/bin/sh\nexit 79\n')
            tool.chmod(0o700)
        scratch = Path(tmp) / 'fixtures'
        scratch.mkdir()
        env = dict(os.environ, TMPDIR=str(scratch), HOME=tmp, XDG_CONFIG_HOME=tmp,
                   SSH_CONNECTION="fixture", PATH=str(guard)+os.pathsep+os.environ['PATH'])
        if '--ignored' not in flags:
            env.pop('FLUTTER_TUI_TEST_DART', None)
        sys.exit(subprocess.call([exe, *flags], cwd=ROOT, env=env))
