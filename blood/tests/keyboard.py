#!/usr/bin/env python3
"""Exercise the keyboard contract in a real TTY with byte-recording child PTYs.

Run python3 tests/keyboard.py /absolute/path/to/flimru from blood/. Only the
synthetic SDK and a temporary loopback VM service run. SSH mode keeps OSC 52
clipboard requests inside the test's PTY, away from the system clipboard.
"""
import argparse
import base64
from contextlib import contextmanager, suppress
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import tempfile
import time

sys.dont_write_bytecode = True
from owner import alive, mock_vm
from viewer import Terminal


SDK = r"""
import json, os, signal, sys, tty
from pathlib import Path
if sys.argv[1] == "devices":
    print(json.dumps([dict(id=d, name=d.title(), targetPlatform="android-arm64",
                           isSupported=True, emulator=False) for d in ("alpha", "beta")]))
    sys.exit(0)
assert sys.argv[1] == "run" and os.isatty(0) and os.isatty(1)
device = sys.argv[sys.argv.index("--device-id")+1]
assert device in ("alpha", "beta")
if device == "beta":
    signal.signal(signal.SIGINT, signal.SIG_IGN)
tty.setraw(0)
Path("argv-" + device).write_text(json.dumps(sys.argv[1:]))
Path("pid-" + device).write_text(str(os.getpid()))
def say(text):
    os.write(1, (text + "\r\n").encode())
say("READY:" + device)
say("INFO: Needle one")
say("ERROR: Needle two")
if device == "alpha":
    say("A Dart VM Service on Alpha is available at: " + Path("vm").read_text())
with open("input-" + device, "ab", buffering=0) as records:
    while True:
        data = os.read(0, 4096)
        if not data:
            break
        records.write(data)
        if data == b"~":
            for n in range(75):
                say(f"history-{n:03}")
        if b"q" in data and device == "alpha":
            break
"""


def ctrl(letter):
    return bytes([ord(letter) & 31])


def paste(text):
    return b"\x1b[200~" + text.encode() + b"\x1b[201~"


ESC, ENTER, TAB, DEL = b"\x1b", b"\r", b"\t", b"\x1b[3~"
UP, DOWN, RIGHT, LEFT = (b"\x1b[" + bytes([i]) for i in range(65, 69))
HOME, END, PGUP, PGDN = b"\x1b[H", b"\x1b[F", b"\x1b[5~", b"\x1b[6~"
SHIFT_RIGHT, SHIFT_END = b"\x1b[1;2C", b"\x1b[1;2F"
FKEYS = b"\x1bOP\x1b[15~\x1b[24~"
DEVICES = ("alpha", "beta")


class Audit:
    def __init__(self, binary, root):
        self.binary = binary
        self.root = root
        self.env = dict(os.environ, HOME=str(root), XDG_CONFIG_HOME=str(root),
                        TMPDIR=str(root), TERM="xterm-256color",
                        SSH_CONNECTION="flimru-keyboard-fixture")
        self.errors = []
        self.steps = 0
        self.sdk = root / "fake-flutter"
        self.sdk.write_text("#!" + sys.executable + "\n" + SDK)
        self.sdk.chmod(0o700)
        for directory in ("lib", "android", ".vscode"):
            (root / directory).mkdir()
        for name in ("main", "dev"):
            (root / f"lib/{name}.dart").write_text("void main() {}\n")
        (root / "pubspec.yaml").write_text(
            "name: shortcut_fixture\ndependencies:\n  flutter:\n    sdk: flutter\n")
        (root / ".vscode/launch.json").write_text(json.dumps({"configurations": [
            dict(name="Fixture debug", type="dart", request="launch", program="lib/main.dart")
        ]}))

    def sessions(self):
        raw = subprocess.check_output(
            [self.binary, "session", "--project", self.root, "--flutter", self.sdk,
             "--state", self.root / "state.json", "list"], cwd=self.root, env=self.env,
            text=True, timeout=10)
        return {r["device"]["id"]: r for r in json.loads(raw)["sessions"]}

    def pid(self, device):
        return int((self.root / f"pid-{device}").read_text())

    def read(self, device):
        path = self.root / f"input-{device}"
        return path.read_bytes() if path.exists() else b""

    def record(self, success, reason):
        if not success:
            print("FAIL", reason, flush=True)
            self.errors.append(reason)

    def wait(self, predicate, label, timeout=5):
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            self.tty.drain()
            if predicate():
                return
        raise AssertionError(f"timeout waiting for {label}")

    def settle(self, duration=0.15):
        end = time.monotonic() + duration
        while time.monotonic() < end:
            self.tty.drain()

    def keys(self, label, data, *, alpha=b"", beta=b"", marker=None):
        """Check exact byte deltas in BOTH children, including zero bytes."""
        self.steps += 1
        before = {d: len(self.read(d)) for d in DEVICES}
        expected = {"alpha": alpha, "beta": beta}
        self.tty.output.clear()
        self.tty.send(data)
        if marker:
            try:
                self.tty.expect(marker, timeout=4)
            except AssertionError as exc:
                raise AssertionError(f"{label}: {exc}") from exc
        end = time.monotonic() + 1.2
        while time.monotonic() < end and any(
                len(self.read(d)) < before[d] + len(expected[d]) for d in DEVICES):
            self.tty.drain()
        self.settle()
        for d in DEVICES:
            actual = self.read(d)[before[d]:]
            self.record(actual == expected[d],
                        f"{label} on {d} expected {expected[d]!r}, got {actual!r}")

    def copy(self, sequence, expected):
        self.keys("Ctrl+e select", ctrl("e"), marker="Shift+arrows select")
        self.keys("selection + Enter", sequence + ENTER)
        osc = re.search(rb"\x1b\]52;[^;]*;([A-Za-z0-9+/=]+)(?:\x07|\x1b\\)", self.tty.output)
        actual = base64.b64decode(osc[1]) if osc else None
        self.record(actual == expected, f"selection expected {expected!r}, got {actual!r}")
        # A broken selection shortcut may already have left selection mode.
        if osc:
            self.keys("Esc clear selection", ESC, marker="Esc stop")

    @contextmanager
    def window(self):
        with Terminal(self.binary, self.root, self.env) as self.tty:
            try:
                yield self.tty
            finally:
                if self.tty.process.poll() is None:
                    with suppress(AssertionError):
                        self.tty.finish(ctrl("q") + b"y")
                    if self.tty.process.poll() is None:
                        self.tty.process.kill()
                        self.tty.process.wait(timeout=3)

    def cleanup(self):
        # The fixture root is unique. Never address a real checkout or SDK.
        with suppress(Exception):
            if self.sessions():
                with self.window() as tty:
                    tty.expect("Flimru")
                    tty.finish(ctrl("q") + b"y")
        for marker in self.root.glob("pid-*"):
            pid = int(marker.read_text())
            check = subprocess.run(["ps", "-p", str(pid), "-o", "command="],
                                   capture_output=True, text=True)
            if str(self.sdk) in check.stdout and alive(pid):
                os.kill(pid, signal.SIGKILL)


def forwarding(a, vm):
    with a.window() as t:
        t.expect("Alpha")
        a.keys("multi select", b"m " + DOWN + b" " + ENTER, marker="Fixture debug")
        a.keys("launch batch", ENTER, marker="READY:alpha")
        a.wait(lambda: (a.root / "pid-beta").exists(), "second PTY")
        assert set(a.sessions()) == set(DEVICES)
        a.keys("Flutter commands", b"rRhv", alpha=b"rRhv")
        for name, sequence in [
            ("UTF-8", "åž🚀".encode()), ("Backspace", b"\x7f"), ("Delete", DEL),
            ("arrows", UP + DOWN + LEFT + RIGHT), ("Tab", TAB), ("Return", ENTER),
            # Ctrl+i/m alias Tab and Return. Rust's raw crossterm reader keeps
            # Ctrl+h/j distinct from DEL and Return. Cover all free letters.
            ("Ctrl+c/h/j/k/l/o/r/u/v/y/z", b"".join(ctrl(k) for k in "chjkloruvyz")),
        ]:
            a.keys(name, sequence, alpha=sequence)
        payload = "héllo 🚀\t\nsecond\x08\r"
        a.keys("bracketed paste", paste(payload), alpha=payload.encode())
        a.keys("function keys, Insert, Shift+Tab", FKEYS + b"\x1b[2~\x1b[Z")
        a.keys("Ctrl+f next", ctrl("f"), marker="beta")
        for name, sent, expected in [
            ("Alt+x", ESC + b"x", ESC + b"x"),
            ("Alt+é", ESC + "é".encode(), ESC + "é".encode()),
            ("Alt+arrow", b"\x1b[1;3A", ESC + UP),
            ("Alt+Delete", b"\x1b[3;3~", ESC + DEL),
            ("Alt+Backspace", ESC + b"\x7f", ESC + b"\x7f"),
            ("Alt+Ctrl+h", ESC + ctrl("h"), ESC + ctrl("h")),
            ("Alt+Ctrl+j", ESC + ctrl("j"), ESC + ctrl("j")),
            ("Alt+Ctrl+x", ESC + ctrl("x"), ESC + ctrl("x")),
            ("Shift+Ctrl+f (CSI u)", b"\x1b[102;6u", ctrl("f")),
            ("Alt+q", ESC + b"q", ESC + b"q"),
        ]:
            a.keys(name, sent, beta=expected)
        a.keys("Ctrl+b previous", ctrl("b"), marker="alpha")
        a.wait(lambda: a.sessions()["alpha"]["animation_state"] == "Animations: normal",
               "verified VM service")
        a.keys("Ctrl+a animation", ctrl("a"), marker="5× slower")
        assert vm.factor == 5.0
        a.keys("Ctrl+w refuses live", ctrl("w"), marker="Session is running")
        a.keys("Ctrl+g focus", ctrl("g"), marker="›Stop")
        a.keys("toolbar consumes input", b"R" + paste("r") + END + HOME + RIGHT + LEFT)
        a.keys("leave toolbar", DOWN, marker="Ctrl+g actions")
        a.keys("Ctrl+p menu", ctrl("p"), marker="Hot reload")
        a.keys("action menu paste", paste("r") + FKEYS)
        a.keys("action menu traversal", PGDN + PGUP + END + HOME + b"jk" + TAB + b"\x1b[Z")
        a.keys("action menu reload", HOME + DOWN * 4 + ENTER, alpha=b"r")
        for n, command in enumerate(b"Rhv", 5):
            a.keys(f"action menu {chr(command)}", ctrl("p") + DOWN * n + ENTER,
                   alpha=bytes([command]))
        # From the last item, move past Quit, Help, Detach, both tabs, and Stop all.
        for steps, command in [(7, b"r"), (6, b"R")]:
            a.keys("batch controls", ctrl("p") + END + UP * steps + ENTER,
                   alpha=command, beta=command, marker="Requested/queued: 2")
            a.keys("report consumes input", ctrl("x") + b"rh" + paste("v") + ENTER)
        a.keys("menu redispatch typed key", ctrl("p") + b"v", alpha=b"v")
        a.keys("toggle closed", ctrl("p") * 2 + b"h", alpha=b"h")
        a.keys("cancel quit", ctrl("q"), marker="Quit Flimru?")
        a.keys("quit owns input", FKEYS + paste("yes") + b"rhn")
        a.keys("return to PTY", b"h", alpha=b"h")
        a.copy(RIGHT + SHIFT_RIGHT * 2, b"EAD")
        a.copy(RIGHT + HOME + SHIFT_END, b"READY:alpha")
        a.keys("Ctrl+s review", ctrl("s"), marker="Search")
        a.keys("review edit", b"mistake" + ctrl("u") + paste("Needle") + ENTER, marker="1/2")
        a.keys("review global quit", ctrl("q"), marker="Quit Flimru?")
        a.keys("cancel back to review", b"N")
        a.keys("review navigation", PGDN + PGUP + END + HOME + RIGHT + LEFT + DOWN + UP)
        a.keys("review controls", b"nNfr" + ctrl("a") + ctrl("x") + paste("h"))
        a.keys("review source", b"i", marker="Frozen source details")
        a.keys("close source", ESC)
        a.keys("resume", ESC, marker="Resumed")
        a.keys("fill scrollback", b"~", alpha=b"~", marker="history-0")
        a.keys("Home and PageUp", HOME + PGUP, marker="scrollback")
        a.keys("PageDown and End", PGDN + END, marker="Animations:")
        a.keys("Ctrl+d devices", ctrl("d"), marker="Enter next")
        a.keys("Ctrl+n add", ctrl("n"), marker="Choose a device")
        a.keys("return to console", ctrl("f"))
        a.keys("still Alpha", b"v", alpha=b"v")
        a.keys("next tab", ctrl("f"), marker="READY:beta")
        a.keys("Beta only", b"R", beta=b"R")
        pid = a.pid("beta")
        a.keys("confirm quit before detach", ctrl("q"), marker="Quit Flimru?")
        t.finish(ctrl("t"))
    assert alive(pid) and alive(a.pid("alpha"))
    with a.window() as t:
        t.expect("READY:beta")
        assert a.pid("beta") == pid
        a.keys("reattached tab", b"v", beta=b"v")
        a.keys("Ctrl+x stop all", ctrl("x"), alpha=b"q", beta=b"q")
        a.wait(lambda: a.sessions()["beta"]["state"] == "stopping", "stopping Beta")
        a.settle(0.35)
        a.keys("Esc force second stop", ESC)
        a.wait(lambda: not alive(pid) and not alive(a.pid("alpha")), "both children reaped", 3)
        a.settle(0.4)
        a.keys("Ctrl+w close ended tab", ctrl("w"))
        assert set(a.sessions()) == {"alpha"}
        t.finish(ctrl("q") + ENTER)
    assert not a.sessions()


def picker(a, _vm):
    with a.window() as t:
        t.expect("Alpha")
        a.keys("Ctrl+c quit from picker", ctrl("c"), marker="Quit Flimru?")
        a.keys("cancel", b"n")
        a.keys("favorite", b"f", marker="added to favorites")
        assert json.loads((a.root / "state.json").read_text())["favorites"][0]["id"] == "alpha"
        a.keys("filter and backspace", b"/" + paste("Alphx") + b"\x7fa" + ENTER, marker="Alpha")
        a.keys("clear filter", ESC, marker="Beta")
        a.keys("help", b"?", marker="Help · Flimru")
        a.keys("close help", ESC)
        a.keys("diagnostics", b"d", marker="Why blocked?")
        a.keys("configuration info", b"i", marker="Configuration Diagnostics")
        a.keys("scroll and dismiss info", DOWN + UP + HOME + b"i")
        a.keys("back to devices", ESC, marker="Multi: off")
        a.keys("toggle incompatible", b"u", marker="Showing incompatible")
        a.keys("hide incompatible", b"u", marker="Incompatible devices hidden")
        a.keys("picker navigation", END + HOME + b"jk" + ENTER, marker="Fixture debug")
        a.keys("custom", b"o", marker="Custom run")
        a.keys("custom entry", ctrl("u") + paste("lib/dv.dart") + HOME + RIGHT * 5 + b"e")
        a.keys("Ctrl+h/j cannot erase or submit", ctrl("h") + ctrl("j"))
        a.keys("quit over custom draft", ctrl("q"), marker="Quit Flimru?")
        a.keys("cancel back to custom", b"n", marker="Custom run")
        a.keys("profile mode", TAB + RIGHT, marker="profile")
        a.keys("edit flavor", TAB + paste("rXed") + HOME + RIGHT + DEL + END + b"Z\x7f")
        a.keys("backtab to mode then return to flavor", b"\x1b[Z" + TAB)
        a.keys("run custom", ENTER, marker="READY:alpha")
        argv = json.loads((a.root / "argv-alpha").read_text())
        assert "--profile" in argv and argv[argv.index("--target") + 1] == "lib/dev.dart", argv
        assert argv[argv.index("--flavor") + 1] == "red", argv
        a.keys("q normal stop", b"q", alpha=b"q")
        a.wait(lambda: not alive(a.pid("alpha")), "normal stop")
        a.settle(0.4)
        a.keys("saved runs", b"H", marker="Saved runs")
        a.keys("inspect history", ENTER, marker="READY:alpha")
        a.keys("scroll history", PGDN + END + HOME + PGUP)
        a.keys("close history", ESC)
        a.keys("return to devices", ESC, marker="Multi: off")
        a.keys("last console", b"l", marker="READY:alpha")
        a.keys("navigate last console", HOME + PGUP + DOWN + b"jk" + UP + PGDN + END + FKEYS)
        a.keys("close last console", ctrl("w"), marker="Closed saved console")
        assert not a.sessions()
        t.finish(ctrl("q") + b"y")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("--case", choices=["forwarding", "picker"])
    args = parser.parse_args()
    failures = []
    for case in [forwarding, picker]:
        if args.case and args.case != case.__name__:
            continue
        with tempfile.TemporaryDirectory(prefix="flimru-keys-") as tmp:
            root = Path(tmp).resolve()
            audit = Audit(args.binary, root)
            try:
                with mock_vm(root, True) as vm:
                    case(audit, vm)
            except (AssertionError, KeyError, ValueError, subprocess.SubprocessError) as exc:
                audit.record(False, f"{case.__name__}: {exc}")
            finally:
                audit.cleanup()
            failures.extend(audit.errors)
            print(f"{case.__name__}: {audit.steps} key sequences, {len(audit.errors)} failures", flush=True)
    if failures:
        raise SystemExit(f"{len(failures)} keyboard regression(s)")


if __name__ == "__main__":
    main()
