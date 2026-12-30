# Flimru integration tests

[Build the app](../README.md#build-from-the-repository-root) first. Run `blood --frozen test` from `blood/` for the native tests beside each feature.

## Isolated fixtures

Run these commands from `blood/` after building. The Python drivers use only the standard library, private fixture workspaces, synthetic SDK processes and local PTYs. They do not start a Flutter application. The owner tests need Unix sockets and loopback networking.

```sh
python3 -B tests/test_package_sources.py
python3 tests/protocol.py .build/flimru
python3 tests/viewer.py .build/flimru
python3 -B tests/keyboard.py .build/flimru
python3 -B tests/selection.py .build/flimru
python3 tests/owner.py .build/flimru --vm --expiry --stress --retention
python3 tests/owner.py .build/flimru --vm --direct --terminate
```

## Compare with Rust

The first command compares read-only requests against an existing Rust executable. Both programs use the same sample project.

The [terminal harness](rust_fixtures.py) needs Cargo, its dependencies and the [original tests](../../tests/terminal_flow.rs). It compiles those tests in a temporary directory. It copies one source constant and changes the socket directory in the test copy. Use `--original-endpoint` to check the original socket path. All Flutter commands point to fixture SDKs. The last test uses a real Dart VM and a fixture service extension.

```sh
python3 tests/protocol.py .build/flimru --reference /absolute/path/to/rust/flimru
python3 tests/rust_fixtures.py .build/flimru --test-threads=5
FLUTTER_TUI_TEST_DART=/absolute/path/to/dart-sdk/bin/dart DART_SUPPRESS_ANALYTICS=true \
  python3 tests/rust_fixtures.py .build/flimru --ignored --exact real_dart_vm_service_animation_shortcut_and_indicator
```

## Build checks

[The package copy helper](package_sources.py) keeps the directory structure, native tests, manifest and lock. Both build drivers use this copy. The first fixture above tests nested paths and exclusions.

Run `python3 tests/footprint.py` from `blood/` to measure a clean build, a repeat build and a one-line edit. The driver fetches dependencies into a temporary cache. It edits only the copy and counts existing Rust files without running Cargo. See [measurements](../docs/BUILD_SIZE.md).

For Linux, follow the [platform checks](../docs/PARITY.md#platforms). The [cross-link driver](linux_cross.py) checks static binaries for x86-64 and ARM64. It does not execute them.
