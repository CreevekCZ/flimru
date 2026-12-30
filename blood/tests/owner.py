#!/usr/bin/env python3
"""Exercise the Blood owner with isolated shell-free fake SDKs and real PTYs.

Run python3 tests/owner.py /absolute/path/to/flimru-blood. The default tests
start from the public CLI and use the Blood viewer protocol for terminal events.
--direct starts the same owner explicitly for transport-only qualification.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing, contextmanager, suppress
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time

SDK = r'''
import json, os, signal, sys, tty
from pathlib import Path
if sys.argv[1] == "devices":
    print(json.dumps([{"id": name, "name": name, "isSupported": True,
                       "targetPlatform": "android-arm64", "emulator": False}
                      for name in ("alpha","beta","slow","stuck","excess",
                                   *(f"slot{i}" for i in range(6)))]))
    sys.exit(0)
assert sys.argv[1] == "run" and os.isatty(0) and os.isatty(1)
device = sys.argv[sys.argv.index("--device-id") + 1]
if device in {"slow", "stuck"}:
    signal.signal(signal.SIGINT, signal.SIG_IGN)
tty.setraw(0)
Path("child-" + device).write_text(str(os.getpid()))
def say(s):
    os.write(1, (s+"\r\n").encode())
say("\x1b[38;2;12;200;99mREADY:"+device+"\x1b[0m")
say("progress:10%\rprogress:90%\r\x1b[2Kdone 🚀")
if device == "alpha" and Path("vm").exists():
    say("A Dart VM Service on Alpha is available at: " + Path("vm").read_text())
flood = 0
while True:
    c = os.read(0, 1)
    if not c: break
    if c == b'z':
        cols,rows = os.get_terminal_size(0)
        say(f"SIZE:{rows} {cols}")
    elif c == b'f':
        for i in range(1200):
            os.write(1, b"x"*70 + b"\r\n")
        flood += 1
        say("flood-end-%d" % flood)
    else:
        say("key:"+device+":"+c.decode())
    if c == b'q' and device not in {"slow", "stuck"}: break
'''


def wait_for(predicate, seconds=6):
    deadline = time.monotonic() + seconds
    while True:
        result = predicate()
        if result:
            return result
        if time.monotonic() >= deadline:
            raise AssertionError(f"timeout waiting for {predicate!r}")
        time.sleep(0.03)


def alive(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    return True


@contextmanager
def mock_vm(project, enabled):
    """Provide one VM isolate on an ephemeral loopback port, or no service."""
    if not enabled:
        yield None
        return

    class Service(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_GET(self):
            if service.stalled.is_set():
                service.received.set()
                service.resume.wait(2)
            if self.path == "/fixture/getVM":
                result = {"isolates": [{"id": "isolates/1"}]}
            elif self.path.startswith("/fixture/ext.flutter.timeDilation?"):
                if "&timeDilation=" in self.path:
                    service.factor = float(self.path.split("&timeDilation=")[1])
                result = {"timeDilation": str(service.factor)}
            else:
                self.send_error(404)
                return
            body = json.dumps({"result": result}).encode()
            with suppress(BrokenPipeError, ConnectionResetError):
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

    with ThreadingHTTPServer(("127.0.0.1", 0), Service) as service:
        service.factor = 1.0
        service.stalled = threading.Event()
        service.received = threading.Event()
        service.resume = threading.Event()
        (project / "vm").write_text(f"http://127.0.0.1:{service.server_port}/fixture/")
        thread = threading.Thread(target=service.serve_forever)
        thread.start()
        try:
            yield service
        finally:
            service.resume.set()
            service.shutdown()
            thread.join()


def exercise(binary, project, direct, retention, stress, terminate, vm, expiry):
    root = str(project.resolve())
    state = project / "state.json"
    sdk = project / "fake-flutter"
    sdk.write_text("#!" + sys.executable + "\n" + SDK)
    sdk.chmod(0o700)
    for folder in (".vscode", "android", "lib"):
        (project / folder).mkdir()
    (project / "lib/main.dart").write_text("void main() {}\n")
    (project / "pubspec.yaml").write_text("name: owner_fixture\ndependencies:\n  flutter:\n    sdk: flutter\n")
    (project / ".vscode/launch.json").write_text(json.dumps({"configurations": [
        {"name": "Demo", "request": "launch", "type": "dart", "program": "lib/main.dart"}]}))
    stem = hashlib.sha256(os.fsencode(root)).hexdigest()[:32]
    base = Path("/tmp") / f"flimru-blood-{os.geteuid()}" / stem
    path = base.with_suffix(".sock")
    lock = base.with_suffix(".lock")
    assert not path.exists() and not lock.exists()
    opts = dict(key=root, project=root, exe=binary, state=str(state), flutter=str(sdk))
    command = [binary, "session", "--project", root, "--flutter", str(sdk), "--state", str(state)]
    viewer = os.getpid()
    owner_proc = None

    def connect():
        s = socket.socket(socket.AF_UNIX)
        s.settimeout(12)
        try:
            s.connect(str(path))
            return s
        except BaseException:
            s.close()
            raise

    def request(action, ui=False, **fields):
        with closing(connect()) as s:
            data = dict(action=action, **fields)
            if ui:
                data["_viewer"] = viewer
            s.sendall(json.dumps(data).encode() + b"\n")
            with s.makefile("rb") as stream:
                return json.loads(stream.readline(16777217))

    def ok(action, ui=False, **fields):
        response = request(action, ui, **fields)
        assert "error" not in response, (action, response)
        return response

    def cli(*args):
        p = subprocess.run([*command, *args], cwd=root, capture_output=True, text=True, timeout=15)
        if p.returncode:
            return {"error": p.stderr}
        return json.loads(p.stdout)

    def start(device):
        return cli("start", "--device", device, "--config", "Demo")

    def batch(devices):
        targets = cli("targets", "--show-incompatible")
        return request("start", True, intent=dict(device=devices[0], config="Demo", devices=devices),
                       destination=dict(workspace=root), devices=targets["devices"],
                       _options=dict(project=root), trees=[],
                       sdk=dict(flutter=targets["flutter"], flutter_prefix=targets["flutter_prefix"]))

    def log(sid):
        return ok("logs", id=sid)["text"]

    def process_id(device):
        child_file = project / ("child-" + device)
        return int(wait_for(lambda: child_file.read_text() if child_file.exists() else ""))

    def ended(sid):
        return ok("sessions", id=sid)["state"] == "ended"

    try:
        if direct:
            owner_proc = subprocess.Popen([binary, "--blood-owner", json.dumps(opts)],
                                          cwd=root, start_new_session=True, stdin=subprocess.DEVNULL)
            wait_for(path.exists)
        else:
            listing = cli("list")
            assert listing.get("sessions") == [], listing
        with ThreadPoolExecutor(2) as pool:
            race = list(pool.map(start, ("alpha", "alpha")))
        assert sum("id" in result for result in race) == 1, race
        assert "Already running" in next(result["error"] for result in race if "error" in result), race
        a = next(result["id"] for result in race if "id" in result)
        a_pid = process_id("alpha")
        assert alive(a_pid)
        assert "error" in request("control", id="stale-1", control="stop")
        assert path.stat().st_mode & 0o777 == 0o600
        assert path.parent.stat().st_mode & 0o777 == 0o700
        assert ok("attach", True)["active"] == a
        ok("file-backed", file_workspace=root)
        ok("file-backed", file_workspace=root)
        assert ok("settings")["file_backed"] == [root]
        # A caller cannot supply a prepared command to bypass owner validation.
        untrusted = dict(executable=str(sdk), args=["run", "--device-id", "excess"], cwd=root,
                         device={"id": "excess", "name": "excess"}, workspace=root,
                         configuration="Demo", env={})
        assert "error" in request("start", plan=untrusted, plans=[untrusted])
        assert not (project / "child-excess").exists()
        assert "error" in request("attach", _viewer=viewer + 1)
        ok("tick", True, blocked=True)
        assert "Finish or dismiss" in start("beta")["error"]
        ok("tick", True, blocked=False)
        b = start("beta")["id"]
        b_pid = process_id("beta")
        assert b_pid != a_pid
        wait_for(lambda: "done 🚀" in log(a))
        assert log(a).startswith("READY:alpha\ndone 🚀\n")
        if vm:
            def label():
                return ok("sessions", id=a)["animation_state"]

            wait_for(lambda: label() == "Animations: normal")
            ok("control", id=a, control="toggle-animations")
            wait_for(lambda: label() == "Animations: 5× slower")
            assert vm.factor == 5.0
            vm.factor = 1.0
            ok("control", id=a, control="restart")
            wait_for(lambda: vm.factor == 5.0)
            vm.stalled.set()
            ok("control", id=a, control="reconnect-animations")
            assert vm.received.wait(4)
            started = time.monotonic()
            ok("input", True, id=b, text="h")
            wait_for(lambda: "key:beta:h" in log(b))
            assert time.monotonic() - started < 0.6, "VM polling blocked another PTY"
            vm.resume.set()
        assert ok("logs", id=a, cursor=0, limit=4)["text"] == "READ"
        frame = ok("screen", True, id=a)
        assert "READY:alpha" in frame["plain"] and "\x1b[" in frame["text"]
        assert ok("screen", True, id=a, version=frame["version"]) == {"version": frame["version"]}
        ok("resize", True, rows=15, cols=87)
        assert "error" in request("input", True, id=a, text="x" * 65537)
        ok("input", True, id=a, text="z")
        wait_for(lambda: "SIZE:15 87" in log(a))
        ok("focus", True, id=a)
        assert ok("sessions", True)["active"] == a
        assert "active" not in ok("sessions")
        ok("detach", True)
        assert alive(a_pid) and alive(b_pid)
        if direct:
            ok("control", id=a, control="reload")
            ok("control", id=b, control="restart")
        else:
            assert cli("reload", a)["message"] == "Hot reload requested"
            assert cli("restart", b)["message"] == "Hot restart requested"
        wait_for(lambda: "key:alpha:r" in log(a) and "key:beta:R" in log(b))
        assert log(a).count("key:alpha:R") == int(vm is not None) and "key:beta:r" not in log(b)
        # Simulate the death of a terminal after its attach handshake. A new
        # viewer must reclaim the console immediately, even before expiry.
        with subprocess.Popen([sys.executable, "-c", "pass"]) as gone:
            assert ok("attach", _viewer=gone.pid)["active"] == a
        if expiry:
            # A stalled but live viewer cannot renew its lease by PID alone.
            with subprocess.Popen([sys.executable, "-c", "import sys; sys.stdin.read()"],
                                  stdin=subprocess.PIPE) as hung:
                ok("attach", _viewer=hung.pid)
                ok("tick", _viewer=hung.pid, blocked=True)
                assert "error" in request("attach", True)
                assert "Finish or dismiss" in start("slow")["error"]
                time.sleep(10.2)
                assert hung.poll() is None
                assert "error" in request("sessions", _viewer=hung.pid)
                assert "Already running" in start("beta")["error"]
                assert ok("attach", True)["active"] == a
                for action, cmd in (("control", {"id": a, "control": "stop"}),
                                    ("start", {}), ("quit", {}), ("detach", {})):
                    rejected = request(action, _viewer=hung.pid, **cmd)
                    assert "no longer attached" in rejected["error"], (action, rejected)
                assert alive(a_pid) and alive(b_pid)
        assert ok("attach", True)["active"] == a
        assert process_id("alpha") == a_pid
        assert "key:alpha:r" in ok("screen", True, id=a)["plain"]
        # A partial request must time out without delaying another connection.
        with closing(connect()) as slow:
            slow.sendall(b'{"action":')
            started = time.monotonic()
            ok("input", True, id=b, text="f")
            wait_for(lambda: "flood-end" in log(b))
            assert time.monotonic() - started < 2
            slow.settimeout(4)
            assert slow.recv(1) == b""
        if stress:
            pid = int(a.split(".")[0])

            def rss():
                return int(subprocess.check_output(["ps", "-p", str(pid), "-o", "rss="], text=True))

            def flood(index):
                ok("input", True, id=b, text="f")
                wait_for(lambda: f"flood-end-{index}\n" in log(b))

            for index in range(2, 17):
                flood(index)
            before = rss()
            # Exhaust the socket write window on a large reply and leave the
            # reader stalled. Other clients and hidden PTYs must keep moving.
            with closing(connect()) as stalled:
                stalled.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 4096)
                frame = {"action": "screen", "id": b, "_viewer": viewer}
                stalled.sendall(json.dumps(frame).encode() + b"\n")
                for index in range(17, 33):
                    flood(index)
            page = ok("logs", id=b, cursor=0, limit=65536)
            assert page["truncated"] and page["cursor"] > 65536
            assert len(page["text"].encode()) <= 65536
            assert page["end_cursor"] > 2 * 1048576
            assert alive(a_pid) and alive(b_pid)
            after = rss()
            print(f"Resident KiB after initial fill and sustained traffic: {before}, {after}")
            assert after - before < 64 * 1024, "unbounded growth after transcript saturation"
            # Validate the batch as a whole before starting even one new PTY.
            extras = [f"slot{i}" for i in range(6)]
            assert "Already running" in batch([*extras[:-1], "alpha"])["error"]
            assert len(ok("sessions")["sessions"]) == 2
            launched = batch(extras)
            assert "id" in launched, launched
            children = [process_id(device) for device in extras]
            slots = ok("sessions")["sessions"]
            assert len(slots) == 8 and all(alive(pid) for pid in children)
            assert "Only 0" in start("excess")["error"]
            for slot in slots[2:]:
                ok("control", id=slot["id"], control="stop")
            for slot in slots[2:]:
                wait_for(lambda: ended(slot["id"]))
                ok("close", True, id=slot["id"])
            assert not any(alive(pid) for pid in children)
            # A build that ignores q and SIGINT must still terminate after 8 s.
            stuck = start("stuck")["id"]
            stuck_pid = process_id("stuck")
            started = time.monotonic()
            ok("control", id=stuck, control="stop")
            wait_for(lambda: ok("sessions", True, id=stuck)["state"] == "ended", seconds=11)
            assert 7.9 <= time.monotonic() - started < 11
            assert not alive(stuck_pid)
            ok("close", True, id=stuck)
        assert "error" in request("close", True, id=a)
        ok("control", id=a, control="stop")
        wait_for(lambda: ended(a))
        assert not alive(a_pid) and not ended(b)
        assert "key:alpha:q" in log(a)
        ok("close", True, id=a)
        assert len(ok("sessions")["sessions"]) == 1
        slow_id = start("slow")["id"]
        slow_pid = process_id("slow")
        ok("control", id=slow_id, control="stop")
        assert ok("control", id=slow_id, control="stop")["message"] == "Stop already requested"
        ok("control", True, id=slow_id, control="stop", force=True)
        wait_for(lambda: ended(slow_id))
        assert not alive(slow_pid)
        if terminate:
            assert owner_proc is not None
            owner_proc.send_signal(signal.SIGTERM)
            assert owner_proc.wait(timeout=12) == 0
            wait_for(lambda: not path.exists() and not lock.exists())
        elif retention:
            ok("control", id=b, control="stop")
            wait_for(lambda: ended(b))
            ok("detach", True)
            assert "key:beta:q" in log(b)
            started = time.monotonic()
            wait_for(lambda: not path.exists() and not lock.exists(), 20)
            assert time.monotonic() - started >= 14
        else:
            # A pending reader must not keep an old socket alive after quit.
            with closing(connect()) as stalled:
                stalled.sendall(b'{"action":')
                ok("sessions", True)
                ok("quit", True)
                assert not path.exists() and not lock.exists()
                assert stalled.recv(1) == b""
        assert not alive(b_pid)
        if not direct:
            listing = cli("list")
            assert listing.get("sessions") == [], listing
        print("PASS owner lifecycle, PTYs, concurrency, logs, controls, resize, timeout, cleanup")
    finally:
        if path.exists():
            with suppress(Exception):
                request("attach", True)
                request("quit", True)
        if owner_proc is not None:
            try:
                owner_proc.wait(timeout=4)
            except subprocess.TimeoutExpired:
                owner_proc.terminate()
                owner_proc.wait(timeout=12)
        # Last resort for an assertion failure in the test binary itself. Check
        # fixture identity before touching a process, even with a recorded PID.
        for marker in project.glob("child-*"):
            pid = int(marker.read_text())
            check = subprocess.run(["ps", "-p", str(pid), "-o", "command="], capture_output=True, text=True)
            if str(sdk) in check.stdout and alive(pid):
                os.kill(pid, signal.SIGKILL)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=lambda p: str(Path(p).resolve()))
    parser.add_argument("--direct", action="store_true")
    parser.add_argument("--expiry", action="store_true", help="wait for a hung viewer's 10-second lease")
    parser.add_argument("--vm", action="store_true", help="test VM control and stall a loopback service")
    parser.add_argument("--stress", action="store_true", help="fill scrollback and check memory during another fill")
    shutdown = parser.add_mutually_exclusive_group()
    shutdown.add_argument("--retention", action="store_true", help="wait for actual owner idle expiration")
    shutdown.add_argument("--terminate", action="store_true", help="test SIGTERM on an explicitly owned --direct child")
    args = parser.parse_args()
    if args.terminate and not args.direct:
        parser.error("--terminate requires --direct")
    with tempfile.TemporaryDirectory(prefix="flimru-owner-") as root:
        project = Path(root).resolve()
        with mock_vm(project, args.vm) as vm:
            exercise(args.binary, project, args.direct, args.retention, args.stress, args.terminate, vm, args.expiry)


if __name__ == "__main__":
    main()
