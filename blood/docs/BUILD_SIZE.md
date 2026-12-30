# What a Blood build leaves on disk

Measured after the directory reorganization on 2026-12-30 with Blood 0.0.26 on Apple silicon macOS. The package uses the default optimizer with `MACOSX_DEPLOYMENT_TARGET=14.4`. Count regular files, ignore symbolic links and count hard-linked bytes once per device and inode. Allocated bytes are the sum of filesystem blocks. Filesystem compression, snapshots and shared APFS storage can change actual free space.

**The application directory gained one executable**, `.build/flimru`, 4,426,179 bytes. The remaining files are in the compiler's database and caches. A clean run used 1,069 files and 128,417,063 logical bytes including the executable, excluding the compiler and dependencies.

## Clean build

Run `python3 tests/footprint.py` from `blood/`. The [driver](../tests/footprint.py) uses a private database and cache. It [copies the package](../tests/package_sources.py) with its source directories, tests and lockfile intact. It fetches and verifies all dependencies once. It confirms the lockfile is unchanged and runs all three builds offline. The script edits the version text only in its temporary copy. It removes the copy when done.

| Location | Files | Logical bytes | Allocated bytes | Files ≥ 1 MiB | Files ≥ 10 MiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| Compiler database | 601 | 112,723,053 | 115,052,544 | 10 | 2 |
| Compiler cache | 466 | 11,267,831 | 12,607,488 | 0 | 0 |
| Temporary directory | 1 | 0 | 0 | 0 | 0 |
| Project output | 1 | 4,426,179 | 4,427,776 | 1 | 0 |
| Dependencies and source mirror, separately | 622 | 47,415,085 | 48,975,872 | 3 | 1 |

The largest database files were `k2-cache/build/memo.a` (38,382,590 bytes), `k2-cache/build/cursor/objects` (17,096,513) and `k2-cache/build/intern.a` (6,715,050). The largest object cache file was 587,696 bytes. The empty temporary file was a publication lock. The package cache included a 23,815,261-byte Git pack. No file reached 100 MiB.

| Same isolated project | Wall time | DB files / bytes | Cache files / bytes | Total files incl. temp and output | Change in logical bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| Clean | 5.87 s | 601 / 112,723,053 | 466 / 11,267,831 | 1,069 | — |
| Same build | 0.09 s | 605 / 112,724,560 | 466 / 11,267,831 | 1,073 | +1,507 |
| Change one line | 0.98 s | 606 / 112,868,638 | 468 / 11,384,991 | 1,076 | +261,238 |

Each build left one executable with the same size and one empty temporary lock. The edited binary printed the changed version. Large file counts stayed constant. These are single samples. They do not predict long-term retention or timing on another system. During an earlier development snapshot a separate cold DB build took 15.54 s. That snapshot had a 4,227,715-byte executable, 593 database files and 460 cached files.

## Reusable user directories

The ordinary installed compiler was also used for checks, tests, development builds and optimized builds. The following measurements predate the directory reorganization and include previous work and dependency caches. They overlap with one another. Do not add them to the clean build.

| User location | Files | Logical bytes | Largest file |
| --- | ---: | ---: | ---: |
| `~/.blood` compiler and standard library | 88 | 251,357,899 | 49,889,029 |
| `~/.cache/blood` total | 5,011 | 503,490,092 | 64,124,433 |
| ↳ `v1/ws` workspace databases and test results | 2,476 | 402,937,195 | 64,124,433 |
| ↳ `objs` shared objects | 1,898 | 54,515,476 | 587,696 |
| ↳ `v1/pkgs` shared packages including Git | 627 | 46,032,961 | 22,560,415 |

The user directories remain in place. The independent Rust terminal harness used about 100 MB of disposable build space. It is a test tool only.

## Existing Rust checkout

The original `target/` contained **157,707 file entries** referring to 57,898 distinct files. Those distinct files used 10,745,953,657 logical bytes and 10,884,349,952 allocated bytes. There were 1,921 distinct files of at least 1 MiB and 128 of at least 10 MiB. The largest was a 30,675,110-byte incremental dependency graph.

That directory accumulated across builds. The Rust application was neither rebuilt nor cleaned for the comparison. A matched clean-build ratio cannot be inferred. The Blood database also retains build and test history outside the project.
