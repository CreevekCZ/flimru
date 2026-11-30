# Flimru

Pick a device, run a Flutter launch configuration, and hot reload from your terminal. Your coding agent can use the same sessions.

![Flimru device picker with iPhone and Pixel simulators selected](docs/screenshots/device-picker.png)

## Features

- **Find devices.** Discover Flutter targets in the background, save favorites,
  and filter the device list with your keyboard or mouse.
- **Use your launch configurations.** Run Flutter apps and tests from VS Code's
  `.vscode/launch.json` with FVM support. Flimru reloads configuration changes
  automatically and explains why a configuration is unavailable.
- **Run up to eight sessions.** Launch on multiple devices, add sessions while
  others are running, and switch between independent console tabs.
- **Switch Git worktrees.** Pick a linked checkout to use its launch
  configurations and SDK. Existing sessions keep running, and their tabs show
  the branches they launched from.
- **Control live runs.** Hot reload, hot restart, and open DevTools on
  supported runs. Reload or restart all eligible sessions together, or slow
  animations in a supported debug or profile app.
- **Search and export console output.** Search retained logs, filter recognized
  errors and warnings, copy selected text, and export logs as plain text.
- **Share sessions with coding agents.** Use MCP or the `flimru session` CLI
  to start runs from the window's original checkout. List sessions across
  worktrees and use their IDs to inspect them, read logs, reload, restart, or stop.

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
For Flutter runs, reuse a matching Flimru session. Use Flimru to start runs,
read logs, and reload, restart, or stop. If MCP is unavailable, use
flimru session from the Flutter checkout.

Check flimru --version and confirm the server is registered. Tell me if I need
to restart the agent.
```

**From source:** Clone [Flimru](https://github.com/CreevekCZ/flimru) and run `cargo install --locked --path .` from that clone.

Open `flimru` and your agent in the Flutter checkout you want to run. The setup works across your projects.

![Flimru console with two live device tabs and a successful hot reload](docs/screenshots/live-console.png)

[Usage and shortcuts](docs/usage.md) · [MCP and CLI reference](docs/agents.md) · [MIT](LICENSE)
