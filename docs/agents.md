# Flimru for agents

## One-time setup

On macOS or Linux, use the [setup prompt](../README.md#install), or run your
client's command below. Replace the path with the output of `command -v flimru`.

```sh
codex mcp add flimru -- /absolute/path/to/flimru mcp
claude mcp add --scope user --transport stdio flimru -- /absolute/path/to/flimru mcp
opencode mcp add flimru --global -- /absolute/path/to/flimru mcp
```

Save the Flutter rule from the setup prompt in your client's global instructions.

| Client | Default global instructions |
| --- | --- |
| Codex | [`~/.codex/AGENTS.md`](https://developers.openai.com/codex/guides/agents-md) |
| Claude Code | [`~/.claude/CLAUDE.md`](https://code.claude.com/docs/en/memory) |
| OpenCode V2 | [`~/.config/opencode/AGENTS.md`](https://opencode.ai/docs/instructions) |

In T3 Code, use the settings for your selected local provider. Start a fresh
agent session after registering the server.

## Run from any Flutter checkout

Start MCP or the CLI in the checkout or a subdirectory. To select a project
from elsewhere, use `flimru mcp --project /path/to/app` or
`flimru session --project /path/to/app list`. No open terminal is required.
Always check sessions first. An empty list means no sessions are available.
Connection failures produce an error.

The CLI accepts launcher options before the action, for example
`flimru session --fvm targets`. MCP accepts them at server startup. A new
owner uses the launch settings of the first start. An explicit `--flutter`
override applies across checkouts. Otherwise each checkout resolves its own
SDK. Flimru rejects incompatible explicit SDK or launch-file settings on an
existing owner. You can still inspect, control or attach to a live session.

| Task | MCP | Shell |
| --- | --- | --- |
| Find existing runs | `flimru_sessions` | `flimru session list` |
| Find devices and configs | `flimru_targets` | `flimru session targets` |
| Start | `flimru_start` | `flimru session start --device DEVICE_ID --config 'Launch name'` |
| Read saved runs | `flimru_history` | `flimru session history [SAVED_RUN_ID]` |
| Follow output | `flimru_logs` | `flimru session logs SESSION_ID --follow` |
| Control one run | `flimru_control` | `flimru session reload SESSION_ID`, `restart`, or `stop` |

Reuse a matching session. Pass the exact device ID and launch name, or use the
one-based `config_index` (`--config-index` in the CLI) for duplicate names.
Save the session ID and pass the returned `cursor` on the next log read.
Check logs for Flutter's reload or restart result. Failed runs include
`error_summary` in session and MCP log responses. `flimru session logs`
prints the summary to stderr and writes the transcript to stdout. Plain-text
logs collapse progress redraws and publish each completed line once. The last
unterminated line is available when the run ends. Use
`flimru_history` to list saved run IDs and then read one by ID, even after the
workspace owner exits. A history read uses the same byte-cursor convention as
`flimru_logs`. Pass `worktree` (CLI `--worktree`) to read another checkout.
When overriding `--state`, use the same parent directory as the owner.

`flimru_targets` and `flimru session targets` hide devices on unsupported
project platforms by default, including favorites. For diagnostics, pass
`show_incompatible: true` to the MCP tool or run
`flimru session targets --show-incompatible`. Look for
`incompatible_device_count`, `devices[].platform_compatible` and, on blocked
devices, `platform_reason`. This option affects only the current request.
It leaves the terminal's filter and launch checks in place.

The selected checkout may contain configurations for multiple apps.
Check each configuration's `unavailable_devices` before choosing a device.
Flimru rechecks the configuration's own working directory at launch. Custom
layouts and unknown device platforms remain visible when support cannot be
determined. See [which devices appear](usage.md#which-devices-appear).

Prefer `.vscode/launch.json` even for simple apps. The session list and
targets include `workspace` and `launch_file` with its path and status. For
Flutter projects with a missing file, both include `guidance`. MCP returns the
same result as JSON text and, where supported, in `structuredContent`.

When the file is missing, inspect Gradle product flavors, Xcode shared schemes,
Dart entry points, scripts, and project docs. When authorized, create
`.vscode/launch.json` with all verified configurations and flavors. Never
guess a flavor or write secrets. Call `flimru_targets` again immediately and
start the matching configuration with `flimru_start`.

Discovery itself is read-only. Check `configuration_source` in targets.

- `launch_file` uses the project's configurations. A malformed or unreadable
  file produces a diagnostic. An explicit `--launch` path must exist.
- `builtin` offers Debug (default), Profile, and Release for a Flutter project
  with `lib/main.dart`. Check the device's `supported_modes` and each option's
  `unavailable_devices` before starting.
- `custom_only` means the Flutter project has no default entry point. Supply
  a verified app entry point with `entry`.

For example, to start a one-off run from the CLI, use

```sh
flimru session start --device DEVICE_ID --entry lib/main_dev.dart --mode debug --flavor dev
```

MCP accepts the corresponding `entry`, `mode`, and `flavor` fields. `entry`
defaults to `lib/main.dart` and `mode` to `debug`. These fields cannot be mixed
with `config` or `config_index`. The TUI exposes the same choice as **Custom
run** from Configs.

The first start creates or reuses one background owner per Flutter project. Run
`flimru` to attach to the same session and Flutter process without a second
build. On Unix, **Ctrl+T** detaches. Closing the terminal or losing the agent
leaves runs active. **q** or **Esc** in the live console stops that run.
Confirming **Ctrl+Q** stops all runs and exits. With no terminal or live runs,
the owner retains ended sessions for 15 seconds before exiting.

In the TUI, choose the device and launch configuration. Flimru asks for a
destination when several Git worktrees exist. It uses that checkout's SDK and
launch configuration, which must match the selected name and Flutter flavor.
For a one-off run, it checks the entry point again in the selected checkout.
Console titles show where each session launched. Projects with one checkout or
outside Git run directly.

## Linked worktrees

An MCP server started in the main project can use a linked checkout created
later. Keep that server running. Each call defaults to the server's checkout,
independently of the catalog on screen. The CLI defaults to the checkout where
you run it or the project given by `--project`.

1. Call `flimru_sessions`. Match a run by `workspace`, device and configuration.
   Both sessions and targets list `worktrees`, including each checkout's name,
   root, project directory, availability and selector.
2. Copy the desired `worktrees[].selector` into `worktree` on `flimru_targets`.
   Inspect the returned `workspace`, `flutter`, devices, launch file and options.
   If a file needs creating, inspect and edit only that checkout when authorized.
   Refresh targets with the same selector.
3. Pass the returned `worktree` to `flimru_start` with that checkout's device
   and configuration, index or one-off options. A configuration can exist only
   in that checkout. No terminal, catalog switch or server restart is needed.
4. Use the resulting session ID for logs and controls from any linked checkout.

The CLI accepts the same selector. For example, inspect a branch by name and
use the returned selector for the start.

```sh
flimru session targets --worktree feature/login
flimru session start --worktree "$SELECTOR" --device "$DEVICE_ID" --config "Login debug"
```

Exact branch labels and absolute checkout or project paths also work. Prefer
the returned selector because it detects a checkout removed and recreated at
the same path. Refresh the list after an unknown, ambiguous or stale selection.
Flimru rejects a failed selection without launching elsewhere.

All linked checkouts of the same project share one owner, even when a linked
checkout starts first. Choose different devices for concurrent runs across
worktrees. Other Flutter projects at different paths within the repository
have independent sessions. Outside Git omit `worktree`.
