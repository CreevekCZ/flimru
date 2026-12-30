#!/usr/bin/env python3
"""Exercise the compiled viewer in real Unix PTYs with an isolated fake SDK."""

import errno
import fcntl
import json
import os
from pathlib import Path
import pty
import re
import select
import signal
import struct
import subprocess
import sys
import tempfile
import termios
import time

SDK = r"""#!/bin/sh
set -eu
if [ "$1" = devices ]; then
    printf '%s\n' '[{"id":"fixture-a","name":"Fixture Alpha","targetPlatform":"ios","isSupported":true},{"id":"fixture-b","name":"Fixture Beta","targetPlatform":"ios","isSupported":true}]'
    exit 0
fi
exec python3 -u -c '
import os, sys, tty
tty.setraw(0)
with open("children", "a") as out:
    print(os.getpid(), *sys.argv[1:], file=out)
print("\033[32mFIXTURE READY\033[0m\r")
while True:
    c = os.read(0, 1)
    if not c or c == b"q":
        break
    with open("keys", "ab") as out:
        out.write(c)
    print("GOT=" + c.decode("utf-8", "replace") + "\r")
' "$@"
"""


class Terminal:
    def __init__(self, binary, root, env, controlling=False):
        self.master, self.slave = pty.openpty()
        self.process = None
        self.output = bytearray()
        self.transcript = bytearray()
        try:
            self.resize(112, 32)
            self.process = subprocess.Popen(
                [binary, root, "--flutter", root / "fake-flutter", "--state", root / "state.json"],
                cwd=root, env=env, stdin=self.slave, stdout=self.slave, stderr=self.slave,
                start_new_session=True,
                preexec_fn=(lambda: fcntl.ioctl(0, termios.TIOCSCTTY, 0)) if controlling else None,
            )
        except BaseException:
            self.close()
            raise

    def resize(self, cols, rows):
        size = struct.pack("HHHH", rows, cols, 0, 0)
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, size)
        if self.process is not None:
            self.process.send_signal(signal.SIGWINCH)

    def send(self, data):
        os.write(self.master, data)

    def drain(self):
        if select.select([self.master], [], [], 0.03)[0]:
            try:
                chunk = os.read(self.master, 65536)
                self.output.extend(chunk)
                self.transcript.extend(chunk)
            except OSError as exc:
                if exc.errno != errno.EIO:
                    raise

    def expect(self, marker, timeout=7):
        end = time.monotonic() + timeout
        token = marker.encode()
        while time.monotonic() < end:
            self.drain()
            pos = self.output.find(token)
            if pos >= 0:
                del self.output[:pos + len(token)]
                return
            if self.process.poll() is not None:
                break
        raise AssertionError(f"Missing {marker!r}, exit={self.process.poll()}, output={self.output[-1600:]!r}")

    def finish(self, keys):
        self.send(keys)
        end = time.monotonic() + 10
        while self.process.poll() is None and time.monotonic() < end:
            self.drain()
        assert self.process.poll() == 0, (self.process.poll(), self.output[-600:])
        assert termios.tcgetattr(self.slave)[3] & termios.ICANON, "canonical input was not restored"

    def close(self):
        if self.process is not None and self.process.poll() is None:
            if self.master is not None:
                self.send(b"\x11y")
            try:
                self.process.wait(timeout=3)
            except subprocess.TimeoutExpired:
                self.process.terminate()
                self.process.wait(timeout=3)
        os.close(self.slave)
        if self.master is not None:
            os.close(self.master)

    def hang_up(self):
        os.close(self.master)
        self.master = None
        assert self.process.wait(timeout=5) == 0

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()


def exercise(binary, project):
    env = dict(os.environ, HOME=str(project), TERM="xterm-256color", NO_COLOR="1",
               SSH_CONNECTION="flimru-pty-fixture")
    project.joinpath(".vscode").mkdir()
    project.joinpath(".vscode/launch.json").write_text(json.dumps({
        "configurations": [{"type": "dart", "request": "launch", "name": "Fixture debug"}],
    }))
    sdk = project / "fake-flutter"
    sdk.write_text(SDK)
    sdk.chmod(0o700)

    def cli(*args):
        return subprocess.check_output(
            [binary, "session", "--project", project, "--flutter", sdk,
             "--state", project / "state.json", *args],
            cwd=project, env=env, text=True, timeout=10,
        )

    try:
        with Terminal(binary, project, env) as tty:
            tty.expect("Fixture Alpha")
            for color in (
                b"48;2;83;27;43",    # wine header
                b"48;2;106;34;52",   # selected device
                b"38;2;255;152;140", # warm red accent
                b"38;2;206;88;103",  # focused border
            ):
                assert color in tty.transcript, f"Missing truecolor sequence {color!r}"
            tty.send(b"\x1b[<0;5;5M")
            tty.expect("added to favorites")
            assert json.loads(project.joinpath("state.json").read_text())["favorites"][0]["id"] == "fixture-a"
            tty.send(b"\r")
            tty.expect("Fixture debug")
            tty.send(b"\r")
            tty.expect("FIXTURE READY")
            assert re.search(rb"\x1b\[(?:[0-9;]*;)?(?:32|38;5;2)(?:;[0-9;]*)?mFIXTURE READY", tty.transcript), \
                "child ANSI green was lost"
            session = json.loads(cli("list"))["sessions"][0]
            assert session["state"] == "running"
            tty.send(b"r")
            tty.expect("GOT=r")
            tty.send(b"\x13")
            tty.expect("Search")
            tty.send(b"\x1b[200~READY\x1b[201~\r")
            tty.expect("1/1")
            assert project.joinpath("keys").read_bytes() == b"r"
            tty.send(b"\x10")
            tty.expect("Export retained console log")
            tty.send(b"\x1b[B" * 8 + b"\r")
            tty.expect("Destination (no overwrite)")
            tty.send(b"\x15\x1b[200~output.txt\x1b[201~\r")
            tty.expect("Saved console log")
            dest = project / "output.txt"
            assert dest.stat().st_mode & 0o777 == 0o600
            text = dest.read_text()
            assert "Device: Fixture Alpha" in text and "Configuration: Fixture debug" in text
            assert "FIXTURE READY" in text and "GOT=r" in text and "\x1b" not in text
            assert not list(project.glob(".flimru-export-*.partial"))
            assert not (project / "flimru-logs").exists()
            tty.send(b"\x1b")
            tty.expect("Resumed")
            tty.resize(34, 12)
            tty.expect("Menu")
            tty.send(b"\x10")
            tty.expect("Actions")
            tty.send(b"\x1b")
            tty.expect("Menu")
            tty.finish(b"\x14")

        assert json.loads(cli("inspect", session["id"]))["state"] == "running"
        with Terminal(binary, project, env, controlling=True) as tty:
            tty.expect("FIXTURE READY")
            tty.hang_up()

        assert json.loads(cli("inspect", session["id"]))["state"] == "running"
        with Terminal(binary, project, env) as tty:
            tty.expect("FIXTURE READY")
            tty.send(b"\x11")
            tty.expect("Quit Flimru?")
            tty.send(b"nR")
            tty.expect("GOT=R")
            assert project.joinpath("keys").read_bytes() == b"rR"
            assert len(project.joinpath("children").read_text().splitlines()) == 1
            tty.finish(b"\x11\r")
    finally:
        # Only the private fixture workspace can be addressed by this CLI.
        for run in json.loads(cli("list"))["sessions"]:
            if run["state"] == "running":
                cli("stop", run["id"])


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit("usage: python3 tests/viewer.py /absolute/path/to/blood-flimru")
    with tempfile.TemporaryDirectory(prefix="flimru-viewer-") as root:
        exercise(Path(sys.argv[1]).resolve(strict=True), Path(root).resolve())
    print("Passed theme, controls, resize, review, export, detach, terminal loss, reattach and confirmed quit")
