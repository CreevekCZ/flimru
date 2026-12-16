Start a Flutter run from an agent or the CLI, then open `flimru` to see the
same live console, colors and history. Attaching keeps the original Flutter
process running without a second build.

## What changed

- **Run setup tasks before Flutter.** Set `preLaunchTask` in
  `.vscode/launch.json` to run a foreground shell or process task from
  `.vscode/tasks.json`. Flimru supports sequential and parallel dependencies
  and task-specific working directories and environment variables. Task
  output appears in the run console and a failed task stops the launch.
- **See the main error when a run fails.** The console pins a summary above
  the transcript. The CLI and MCP expose the same summary.
- **Read logs after Flimru closes.** Open **Saved runs** from the Actions menu,
  run `flimru session history`, or call `flimru_history`. Flimru keeps up to
  10 private transcripts per checkout, with up to 256 KiB per run. It redacts
  known environment and Dart define values and collapses progress redraws
  in plain-text logs.
- **Use project tasks for setup checks.** The built-in OWNIT checks and
  device rules are removed. A checkout can still provide the optional
  Designed for iPad runner, which handles the build and launch itself.
- **Closing the terminal leaves runs active.** Press **Ctrl+T** to detach.
  In a live console, **q** stops that run. Press **Ctrl+Q** and confirm to
  stop all runs and quit. The background process exits automatically when
  idle after briefly retaining ended logs.
- **Run without a launch file.** Flimru offers Debug, Profile and Release for
  `lib/main.dart`, plus one-off entry point, mode and flavor options.
  For best results, keep project configurations in `.vscode/launch.json`.
  Discovery never creates the file or guesses a flavor.
- **See devices for your project.** A web-only app hides iPhones and Android
  devices by default. Press **u** to inspect incompatible devices. Flimru
  preserves your favorites.
- **Share runs across Git worktrees.** Linked checkouts of the same Flutter
  project share one session list. The picker appears only when there are
  multiple checkouts. Press **w** to browse another checkout's configurations.
- **Choose a checkout per agent call.** Pass the same `worktree` selector to
  `flimru_targets` and `flimru_start`, or use `--worktree` on the corresponding
  CLI commands. Each run uses its checkout's configuration and SDK. Use
  separate devices for simultaneous runs across checkouts.

## Upgrading

Finish existing runs in the previous version before switching. Reconnect your
MCP client after updating to load the new `flimru_history` tool.

The binary is for Apple Silicon Macs. Use the [Homebrew or agent setup instructions](https://github.com/CreevekCZ/flimru/blob/main/README.md#install).
For manual downloads, verify the archive with `SHA256SUMS`. MIT licensed.
