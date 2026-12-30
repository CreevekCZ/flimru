#!/usr/bin/env python3
"""Check static Linux links without executing them. Run blood pkg fetch first.

Pass --download for disposable, SHA256-checked Debian sysroots, or --sysroots DIR
for existing DIR/{amd64,arm64}/usr trees. Use --lld PATH if ld.lld is off PATH.
"""
import argparse
import hashlib
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile

PACKAGE = Path(__file__).resolve().parents[1]
# https://packages.debian.org/trixie/{amd64,arm64}/{musl-dev,libgcc-14-dev}/download
TARGETS = {
    "amd64": ("x86_64", 62, "a3f7d47e452129bb65aae201d6c115abf4d5d3efb136b38b7c6b4fa03ec065e9",
              "ca6f2d36d96b19b3eb71405b0b80134d8c89380b02204a2512e5c58ceb090628"),
    "arm64": ("aarch64", 183, "384ea029e3694baac696d3993d93246f9a4b3741c493697e1ceb7256d8820748",
              "64b8ebc7182a69aa9525df6eab5e7eb849b947e350d821549f8a8a3e9b19e5ba"),
}


def unpack(tmp, package, sha, dest):
    deb = tmp / Path(package).name
    url = "https://deb.debian.org/debian/pool/main/" + package
    subprocess.run(["curl", "-q", "-fsS", "--max-time", "90", "-o", deb, url], check=True)
    if hashlib.sha256(deb.read_bytes()).hexdigest() != sha:
        raise ValueError(f"SHA256 mismatch for {deb.name}")
    dest.mkdir()
    data = subprocess.check_output(["ar", "p", deb, "data.tar.xz"])
    subprocess.run(["tar", "-xJf", "-", "-C", dest], input=data, check=True)


def prepare(tmp, arch, cpu, musl, gcc):
    root, runtime = tmp / arch, tmp / ("gcc-" + arch)
    unpack(tmp, f"m/musl/musl-dev_1.2.5-3.1~deb13u1_{arch}.deb", musl, root)
    unpack(tmp, f"g/gcc-14/libgcc-14-dev_14.2.0-19_{arch}.deb", gcc, runtime)
    for name in ("crtbeginT.o", "crtend.o", "libgcc.a", "libgcc_eh.a"):
        shutil.copyfile(runtime / f"usr/lib/gcc/{cpu}-linux-gnu/14" / name,
                        root / f"usr/lib/{cpu}-linux-musl" / name)
    return root


def verify(binary, machine):
    data = binary.read_bytes()
    magic, kind, cpu, _, entry, offset, _, _, _, size, count = struct.unpack_from("<16sHHIQQQIHHH", data)
    if not magic.startswith(b"\x7fELF\x02\x01") or (kind, cpu) != (2, machine):
        raise ValueError(f"{binary} is not the expected ELF64 executable")
    segments = [struct.unpack_from("<IIQQQQQQ", data, offset + i*size) for i in range(count)]
    if any(p[0] in (2, 3) for p in segments):  # PT_DYNAMIC or PT_INTERP
        raise ValueError(f"{binary} is not static")
    if not any(p[0] == 1 and p[1] & 1 and p[3] <= entry < p[3]+p[5] for p in segments):
        raise ValueError(f"{binary} has no executable entry point")
    symbols = subprocess.check_output(["nm", "-g", binary], text=True)
    for op in ("spawn", "resize", "signal", "try_wait", "reap"):
        if f" T blood_pty_{op}\n" not in symbols:
            raise ValueError(f"{binary} is missing the PTY {op} implementation")
    print(f"{binary.name} static ELF + PTY verified, {len(data):,} bytes with symbols")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--sysroots", type=Path)
    source.add_argument("--download", action="store_true")
    parser.add_argument("--lld", default=os.environ.get("BLOOD_LD", "ld.lld"))
    args = parser.parse_args()
    lld = shutil.which(args.lld)
    if not lld:
        parser.error("Pass --lld with the path to LLVM ld.lld")
    cc = subprocess.check_output(["xcrun", "--find", "clang"], text=True).strip() if sys.platform == "darwin" else "clang"
    with tempfile.TemporaryDirectory(prefix="flimru-linux-") as work:
        tmp = Path(work).resolve()
        src = tmp / "package"
        src.mkdir()
        for path in [*PACKAGE.glob("*.blood"), PACKAGE / "package.lock"]:
            shutil.copyfile(path, src / path.name)
        env = dict(os.environ, CC=cc, BLOOD_LD=os.path.abspath(lld), TMPDIR=str(tmp),
                   PATH=os.path.dirname(os.path.abspath(lld)) + os.pathsep + os.environ["PATH"],
                   CLANG_MODULE_CACHE_PATH=str(tmp / "clang"), BLOOD_DB=str(tmp / "db"))
        if "BLOOD_PKG_CACHE" in env:
            env["XDG_CACHE_HOME"] = str(tmp / "cache")
        for arch, (cpu, machine, musl, gcc) in TARGETS.items():
            root = prepare(tmp, arch, cpu, musl, gcc) if args.download else args.sysroots.resolve() / arch
            env["BLOOD_MUSL_SYSROOT"] = str(root)
            binary = tmp / f"flimru-{cpu}"
            subprocess.run(["blood", "build", "--offline", "--target", f"{cpu}-unknown-linux-musl",
                            "--opt", "0", "--symbols", "-o", binary], cwd=src, env=env, check=True)
            verify(binary, machine)


if __name__ == "__main__":
    main()
