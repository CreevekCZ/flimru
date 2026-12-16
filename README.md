# Flimru

Pick a device, run a Flutter launch configuration, and hot reload from your terminal. Your coding agent can use the same sessions.

![Flimru device picker with iPhone and Pixel simulators selected](docs/screenshots/device-picker.png)

## Features

- **Find compatible devices.** A web-only project shows web targets and hides
  phones, including saved favorites. Press **u** to inspect incompatible devices.
  Discover Flutter targets in the background and filter by name, platform or ID.
- **Use your launch configurations.** Run Flutter apps and tests from VS Code's
  `.vscode/launch.json` with FVM support. Flimru reloads configuration changes
  automatically and explains why a configuration is unavailable. Use
  `preLaunchTask` for setup commands that must succeed before Flutter starts.
- **Run simple projects without a launch file.** For a Flutter app with
  `pubspec.yaml` and `lib/main.dart`, Flimru provides read-only Debug, Profile,
  and Release options. Use **Custom run** for a one-off entry point, mode, or
  flavor. For best results, provide `.vscode/launch.json` even for simple apps.
  Discovery never writes one or guesses flavors.
- **Run up to eight sessions.** Launch on multiple devices, add sessions while
  others are running, and switch between independent console tabs.
- **Choose a Git worktree when you run.** When several worktrees exist, choose
  the checkout after selecting a device and launch configuration. Flimru uses
  that checkout's matching configuration and SDK. Its console title shows the
  branch, and existing sessions keep running. Projects with one checkout or
  outside Git run directly.
- **Control live runs.** Hot reload, hot restart, and open DevTools on
  supported runs. Reload or restart all eligible sessions together, or slow
  animations in a supported debug or profile app.
- **Search and export console output.** Search retained logs, filter recognized
  errors and warnings, copy selected text, and export logs as plain text.
  Failed runs show an error summary. Flimru keeps a private, redacted history
  of the last ten finished runs per checkout on Unix.
- **Share sessions with coding agents.** MCP and `flimru session` work without
  an open Flimru terminal. Linked worktrees of the same Flutter project share
  one background owner. Agents can select a worktree per run. Open `flimru`
  from any linked checkout to see the same colored consoles without rebuilding.
  **Ctrl+T** detaches and leaves runs alive.

## Install

**Homebrew on Apple Silicon**

```sh
brew tap CreevekCZ/tap
brew install CreevekCZ/tap/flimru
```

**With an agent:** Paste this prompt into your local coding assistant once.

```text
Install Flimru on my PATH. On Apple Silicon with Homebrew, run
brew install CreevekCZ/tap/flimru. Otherwise, clone https://github.com/CreevekCZ/flimru
and install from that clone with cargo install --locked --path .

In my user-level MCP settings, register a stdio server named flimru. Use the
installed binary's absolute path with mcp as its only argument. Add this rule
to my global agent instructions:
For Flutter runs, call flimru_sessions first and reuse a matching session.
Match the workspace as well as the device and configuration. For a linked
worktree, pass its worktrees[].selector as worktree to both flimru_targets and
flimru_start. Use flimru_targets before starting. In the selected workspace,
prefer .vscode/launch.json even for simple apps. If missing, inspect Gradle product
flavors, Xcode shared schemes, Dart entry points, scripts, and project docs.
When authorized, create .vscode/launch.json with all verified configurations
and flavors. Never guess or write secrets. Call flimru_targets again after
creation using the same worktree. If editing is outside the task, use an
appropriate built-in or one-off option.
Use flimru_start with the chosen device and configuration, then flimru_logs
and flimru_control for logs, reload, restart, and stop. If MCP is unavailable,
use flimru session in the same checkout. No open Flimru terminal is needed.
Use device tools to view and interact with the app.

Check flimru --version and confirm the server is registered. Tell me if I need
to restart the agent.
```

**From source:** Clone [Flimru](https://github.com/CreevekCZ/flimru) and run `cargo install --locked --path .` from that clone.

Start your agent in the Flutter checkout you want to run. Open `flimru` there
whenever you want the interactive console.

![Flimru console with two live device tabs and a successful hot reload](docs/screenshots/live-console.png)

[Usage and shortcuts](docs/usage.md) · [MCP and CLI reference](docs/agents.md) · [MIT](LICENSE)
