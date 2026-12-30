# Flimru in Blood

A standalone Blood port of the Flimru 0.3.1 launcher, session owner, shell commands and MCP server. The Rust implementation remains in the parent directory for comparison. The app does not load or execute it.

![Wine-red device picker captured from the Blood executable with a sample Orbit project](docs/preview.png)

The preview renders the truecolor cell data from a 106×23 tmux terminal. The test SDK supplied the fictional project and devices. The wine header, red focus border, highlighted row and warm text distinguish this build. Flutter output keeps its own ANSI colors.

## Source map

All directories share [one package](package.blood) and the `flimru` namespace. Start with [main.blood](main.blood) for CLI arguments and startup. Each feature keeps its native tests in `*_tests.blood` files.

| Directory | Contents |
| --- | --- |
| [commands/](commands/) | Command dispatch, CLI help, JSON, MCP server and tool schemas |
| [launch/](launch/) | Project and SDK resolution, device discovery, launch configurations and plans |
| [tasks/](tasks/) | Pre-launch task dependencies and execution |
| [worktrees/](worktrees/) | Checkout discovery, identity and launch validation |
| [sessions/](sessions/) | Persistent owner, child PTYs, transcripts and VM Service animation control |
| [storage/](storage/) | Settings, favorites and run history |
| [ui/](ui/) | Viewer state, event loop, actions and rendering |
| [ui/input/](ui/input/) | Keyboard, mouse, pickers and dialogs |
| [ui/console/](ui/console/) | Log review, selection, clipboard and export |
| [tests/](tests/) | Integration tests, compatibility fixtures and isolated builds |
| [docs/](docs/) | [Behavior contract](docs/CONTEXT.md), [test results](docs/PARITY.md) and [disk use](docs/BUILD_SIZE.md) |

## Build from the repository root

Use [Blood 0.0.26](https://github.com/anomalyco/blood/releases/tag/v0.0.26), Clang and Git on PATH. On macOS use the selected Xcode command line tools. This build requires **macOS 14.4 or newer**. Linux x86-64 and ARM64 cross-links passed. Execution tests used Apple silicon macOS. See [platform checks](docs/PARITY.md#platforms). Run the initial fetch with network access. The compiler checks the 14 packages against [package.lock](package.lock).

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

The last command serves JSON-RPC over stdio. Configure a client with the absolute path to the Blood executable and arguments `["mcp", "--project", "/absolute/project"]`. No open terminal is required. The server exposes `flimru_sessions`, `flimru_targets`, `flimru_start`, `flimru_logs`, `flimru_history` and `flimru_control`. Use the selector from the target list on the matching start request. Keep session IDs and log cursors opaque. See the [original CLI and MCP guide](../docs/agents.md) and [port contract](docs/CONTEXT.md).

## Repeat validation

The [test guide](tests/README.md) covers keyboard and mouse input, session lifecycle, CLI and MCP comparisons, terminal fixtures and isolated builds. See [verified behavior and limits](docs/PARITY.md).

## Terminal library

Rendering uses the official [Blood TUI package](https://github.com/anomalyco/blood/tree/v0.0.26/pkg/tui), its terminal grid and input support, plus Blood's PTY and VT packages. The [public OpenCode source inspected](https://github.com/anomalyco/opencode/tree/48847441809689c7e1362a3ac657a4d7a0034fa7) did not contain a published Blood implementation. Its reported rewrite's exact toolkit could not be verified. No custom terminal framework is required.
