Start a Flutter run from an agent or the CLI, then open `flimru` to see the
same live console, colors and history. Attaching keeps the original Flutter
process running without a second build.

## What changed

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
MCP client after updating to use the new options on the same five tools.

The binary is for Apple Silicon Macs. Use the [Homebrew or agent setup instructions](https://github.com/CreevekCZ/flimru/blob/main/README.md#install).
For manual downloads, verify the archive with `SHA256SUMS`. MIT licensed.
