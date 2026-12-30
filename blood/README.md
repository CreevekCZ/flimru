# Flimru in Blood

A standalone Blood port of the Flimru 0.3.1 launcher, session owner, shell commands and MCP server. The Rust implementation remains in the parent directory for comparison. The app does not load or execute it.

![Wine-red device picker captured from the Blood executable with a sample Orbit project](preview.png)

The preview renders the truecolor cell data from a 106×23 tmux terminal. The test SDK supplied the fictional project and devices. The wine header, red focus border, highlighted row and warm text distinguish this build. Flutter output keeps its own ANSI colors.

## Build from the repository root

Use [Blood 0.0.26](https://github.com/anomalyco/blood/releases/tag/v0.0.26), Clang and Git on PATH. On macOS use the selected Xcode command line tools. This build requires **macOS 14.4 or newer**. Linux x86-64 and ARM64 cross-links passed. Execution tests used Apple silicon macOS. See [platform checks](PARITY.md#platforms). Run the initial fetch with network access. The compiler checks the 14 packages against [package.lock](package.lock).

```sh
cd blood
if [ "$(uname -s)" = Darwin ]; then export MACOSX_DEPLOYMENT_TARGET=14.4; fi
blood --version
blood pkg fetch
blood --frozen check
blood --frozen lint
blood --frozen test
mkdir -p .build
blood --frozen build --offline -o .build/flimru
.build/flimru --version
```

A fresh cache needs the first fetch. After that, `blood --frozen pkg fetch` verifies the cache. Use `blood --frozen build --dev -o .build/flimru` for a development build. Neither command installs Flimru. Keep using the explicit binary path to distinguish the two programs.

## Use it

From the same directory, point `project` at a Flutter workspace. The first command checks the project and prints launch diagnostics without scanning devices or starting Flutter.

```sh
project=/absolute/path/to/flutter/project
app="$PWD/.build/flimru"
"$app" "$project" --check
"$app" "$project"
```

- Choose a device, then a launch configuration or a custom run. Multiple linked checkouts add a destination picker. Press **w** to browse another checkout's catalog.
- Use **Ctrl+p** for actions and **Ctrl+g** for keyboard focus. **Ctrl+s** searches a snapshot. **Ctrl+e** selects text. **H** opens saved runs from a picker.
- **Ctrl+n** adds a session. **Ctrl+b** and **Ctrl+f** switch consoles. **r**, **R**, **h** and **v** reach the selected Flutter process. **Ctrl+a** controls animation speed for supported apps.
- **Ctrl+t** detaches the viewer. Reopen the same project to attach. **q** or **Esc** in a live console stops that run. **Ctrl+x** stops all runs. **Ctrl+q** asks to quit. Press **Enter** or **y** to confirm.
- Drag over console text to copy. You can scroll while dragging. For keyboard selection, use **Ctrl+e**, arrows to move, **Shift+arrows** to extend and **Enter** to copy. Press **Esc** once to clear the selection and see new output. A second **Esc** in the live console requests a stop.

The Blood owner uses a private Unix socket under `/tmp/flimru-blood-<uid>`. Its internal protocol differs from the original owner. Blood viewers and clients attach to Blood runs only. A matching locked Rust owner prevents a competing start. Use the original client for any already running Rust session. Do not start both implementations on the same project and device.

Favorites and saved history use the existing file formats and default directories. For an independent trial, pass the same absolute `--state` file in a separate directory to all clients. Use a directory outside an existing settings directory because history lives beside the state file.

### Shell and MCP

```sh
"$app" session --project "$project" list
"$app" session --project "$project" targets
"$app" session --project "$project" history
"$app" session start --help
"$app" mcp --project "$project"
```

The last command serves JSON-RPC over stdio. Configure a client with the absolute path to the Blood executable and arguments `["mcp", "--project", "/absolute/project"]`. No open terminal is required. The server exposes `flimru_sessions`, `flimru_targets`, `flimru_start`, `flimru_logs`, `flimru_history` and `flimru_control`. Use the selector from the target list on the matching start request. Keep session IDs and log cursors opaque. See the [original CLI and MCP guide](../docs/agents.md) and [port contract](CONTEXT.md).

## Repeat validation

Run these commands from `blood/` after building. The Python drivers use only the standard library, private fixture workspaces, synthetic SDK processes and local PTYs. They do not start a Flutter application. The owner tests need Unix sockets and loopback networking.

```sh
python3 tests/protocol.py .build/flimru
python3 tests/viewer.py .build/flimru
python3 -B tests/keyboard.py .build/flimru
python3 -B tests/selection.py .build/flimru
python3 tests/owner.py .build/flimru --vm --expiry --stress --retention
python3 tests/owner.py .build/flimru --vm --direct --terminate
```

Optional comparison tests require the original checkout alongside this directory. The first takes a path to an existing reference executable. It uses read-only requests against the same sample project. The terminal harness needs Cargo and its test dependencies. It compiles the original terminal tests in a disposable directory. It copies one source constant and changes only the endpoint directory literal in the test copy so the test inspects the Blood socket. The original source stays unchanged. Use `--original-endpoint` to see the deliberate difference. All Flutter commands point to fixture SDKs. The ignored test uses a real Dart VM and a fixture service extension.

```sh
python3 tests/protocol.py .build/flimru --reference /absolute/path/to/rust/flimru
python3 tests/rust_fixtures.py .build/flimru --test-threads=5
FLUTTER_TUI_TEST_DART=/absolute/path/to/dart-sdk/bin/dart DART_SUPPRESS_ANALYTICS=true \
  python3 tests/rust_fixtures.py .build/flimru --ignored --exact real_dart_vm_service_animation_shortcut_and_indicator
python3 tests/footprint.py
```

The last command performs three measured builds in a temporary package copy, including a one-line edit inside that copy. It requires network access to fill an empty cache. It counts existing Rust artifacts without invoking Cargo. See [measurements](BUILD_SIZE.md) and [qualification results](PARITY.md).

## Source map

| Area | Blood sources |
| --- | --- |
| Commands, RPC, schemas and errors | main, help, mcp, schema, json |
| Launch, device scan and tasks | catalog*, plan, tasks*, discovery |
| Checkout identity and start validation | worktrees, checkout_guard, dispatch |
| Owner, PTYs, transcripts and VM Service | owner, runtime*, animation |
| Settings and private history | storage |
| Terminal rendering, input and review | view, screen*, picker_keys, clipboard |

Rendering uses the official [Blood TUI package](https://github.com/anomalyco/blood/tree/v0.0.26/pkg/tui), its terminal grid and input support, plus Blood's PTY and VT packages. The [public OpenCode source inspected](https://github.com/anomalyco/opencode/tree/48847441809689c7e1362a3ac657a4d7a0034fa7) did not contain a published Blood implementation. Its reported rewrite's exact toolkit could not be verified. No custom terminal framework is required.
