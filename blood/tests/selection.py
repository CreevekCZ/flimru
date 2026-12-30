#!/usr/bin/env python3
"""Exercise selection against a PTY generating output during a held mouse press."""
import base64
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time

sys.dont_write_bytecode = True
from viewer import Terminal

SDK = r'''#!/usr/bin/env python3
import os, select, sys, tty
from pathlib import Path
if sys.argv[1] == "devices":
    print('[{"id":"fixture-a","name":"Fixture Alpha","targetPlatform":"ios","isSupported":true}]')
    raise SystemExit
tty.setraw(0)
def line(s):
    os.write(1, ("\033[32m" + s + "\033[0m\r\n").encode())
line("FIRST 界 café e\u0301")
line("SECOND")
line("WAITING")
n = 0
while True:
    if Path("signal").exists():
        Path("signal").unlink()
        n += 1
        for i in range(45):
            line("row-%02d-%02d" % (n, i))
        line(chr(64+n)*12)
    if select.select([0], [], [], .01)[0]:
        key = os.read(0, 1)
        if not key or key == b"q":
            break
        with open("keys", "ab") as f:
            f.write(key)
'''

OSC = re.compile(rb"\x1b\]52;c;([A-Za-z0-9+/=]+)\x1b\\")


def mouse(button, x, y, release=False):
    return f"\x1b[<{button};{x};{y}{'m' if release else 'M'}".encode()


def exercise(binary, project):
    env = dict(os.environ, HOME=str(project), TERM="xterm-256color",
               SSH_CONNECTION="flimru-pty-fixture")
    (project / ".vscode").mkdir()
    (project / ".vscode/launch.json").write_text(json.dumps({
        "configurations": [{"type": "dart", "request": "launch", "name": "Fixture debug"}]}))
    sdk = project / "fake-flutter"
    sdk.write_text(SDK)
    sdk.chmod(0o700)

    def cli(*args):
        return subprocess.check_output(
            [binary, "session", "--project", project, "--flutter", sdk,
             "--state", project / "state.json", *args],
            cwd=project, env=env, text=True, timeout=10)

    def wait(seconds=.24):
        until = time.monotonic() + seconds
        while time.monotonic() < until:
            term.drain()

    def copies():
        return [base64.b64decode(m).decode() for m in OSC.findall(term.transcript)]

    def burst(n, frozen=True):
        marker = chr(64+n)*12
        (project / "signal").touch()
        until = time.monotonic() + 5
        while marker not in cli("logs", sid):
            assert time.monotonic() < until, f"SDK failed to produce {marker}"
            term.drain()
        wait()
        # The owner already received it. The viewer must still show the frozen rows.
        if frozen:
            assert marker.encode() not in term.transcript, f"selection drifted on {marker}"

    def running():
        assert json.loads(cli("inspect", sid))["state"] == "running"
        assert not (project / "keys").exists(), (project / "keys").read_bytes()

    try:
        with Terminal(binary, project, env) as term:
            term.expect("Fixture Alpha")
            term.send(b"\r")
            term.expect("Fixture debug")
            term.send(b"\r")
            term.expect("WAITING")
            sid = json.loads(cli("list"))["sessions"][0]["id"]
            term.send(mouse(0, 2, 5))
            wait()
            burst(1)    # No drag event yet.
            term.send(mouse(32, 7, 6))
            wait()
            burst(2)
            term.send(mouse(0, 7, 6, True))
            wait()
            expected = "FIRST 界 café e\u0301\nSECOND"
            assert copies() == [expected], copies()
            burst(3)    # Highlight remains frozen after button release.
            assert copies() == [expected]
            term.send(b"\x1b")
            term.expect("C"*10)
            running()

            # An ordinary click must neither copy a cell nor leave the UI frozen.
            term.send(mouse(0, 5, 9) + mouse(0, 5, 9, True))
            wait()
            burst(4, frozen=False)
            term.expect("D"*10)
            assert copies() == [expected], copies()
            running()

            # Drag into older rows using the wheel, then release on the new viewport.
            term.send(mouse(0, 2, 10) + mouse(32, 10, 11) + mouse(64, 10, 11))
            wait()
            burst(5)
            term.send(mouse(0, 10, 11, True))
            wait()
            scroll = copies()
            assert len(scroll) == 2, scroll
            rows = scroll[1].splitlines()
            assert rows == ["7", "row-04-28", "r"], rows
            term.send(b"\x1b")
            term.expect("E"*10)
            running()

            term.send(b"\x05\x1b[1;2F")
            wait()
            burst(6)
            term.send(b"\r")
            wait()
            assert len(copies()) == 3 and copies()[2].startswith("row-05-"), copies()
            burst(7)
            term.send(b"\x1b")
            term.expect("G"*10)
            running()
            term.finish(b"\x11y")
    finally:
        for run in json.loads(cli("list"))["sessions"]:
            if run["state"] == "running":
                cli("stop", run["id"])


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="flimru-select-") as root:
        exercise(Path(sys.argv[1]).resolve(strict=True), Path(root).resolve())
    print("Passed held press, concurrent output, drag, scroll, no-drag click, keyboard, Unicode, OSC 52 and Esc")
