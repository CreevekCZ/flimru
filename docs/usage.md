# Usage guide

`flimru` is a small terminal launcher for Flutter projects. It reads
VS Code style `.vscode/launch.json` files, discovers devices without requiring
an open TUI, and starts Flutter in an interactive Ratatui console. It targets
macOS and Linux. Windows support is currently unqualified.

Flimru was previously named `flutter-run-tui`. Favorites and last selections
keep their original configuration location, so the rename preserves them.

## Install

See [Install in the README](../README.md#install).

## Run Flutter

Install Flutter and the tooling for your target device. For best results, use
`.vscode/launch.json` even for simple apps. A minimal file looks like this.

```json
{
  "configurations": [
    {"name": "Flutter debug", "type": "dart", "request": "launch", "program": "lib/main.dart"}
  ]
}
```

See the [example file](../examples/launch.json) for flavors and additional targets.
From the Flutter checkout, run:

```sh
flimru --check
flimru
```

Run from the project or a subdirectory. Flimru finds the closest launch file
or Flutter project within the checkout. From elsewhere, use
`flimru /path/to/flutter/project`. The `--check` option reports the project,
SDK, launch configurations and diagnostics without scanning devices or starting
Flutter. Use `--flutter
/path/to/flutter` to select an executable explicitly, or `--fvm` to use FVM even without
a version file. Flimru prefers the linked SDK under `.fvm/flutter_sdk` and
otherwise runs `fvm flutter`. A project with `.fvmrc` or `.fvm/fvm_config.json` uses its FVM SDK
automatically. `--state /path/to/state.json` overrides the favorites file, and
`--refresh-interval 10` changes the background device refresh interval (in
seconds, minimum 2). `--launch path/to/launch.json` selects a launch file
explicitly; relative paths are resolved from the project. `--no-project-helpers`
disables the checkout’s optional Designed for iPad runner.

If `.vscode/launch.json` is missing, Flimru looks for the Flutter SDK dependency
in `pubspec.yaml` and an app entry point at `lib/main.dart`. It offers Debug
(first and default), Profile, and Release in memory. The picker shows which
modes are unavailable on the selected devices. Discovery never creates a launch
file or guesses a flavor. Malformed or unreadable launch files report errors.
An explicit `--launch` path must exist.

A Flutter project without `lib/main.dart` can still use **Custom run**.
On the configuration screen, press **o** to set an entry point, mode and
optional flavor for this run. Use **Tab**
to move between fields, **Ctrl+U** to clear text and **←/→** to change mode.
Press **Enter** to run. If several worktrees exist, choose one. Flimru
validates the project-relative Dart file again in the selected checkout.

```sh
flimru session start --device DEVICE_ID --entry lib/main_dev.dart --mode debug --flavor dev
```

MCP exposes the same `entry`, `mode` and `flavor` fields. Defaults are
`lib/main.dart` and `debug`. These fields cannot be combined with `config`
or `config_index`.

### Which devices appear

The device picker hides targets on platforms missing from the selected Flutter
project. A web-only app shows discovered browsers and any configured web
targets. Saved phones stay in your favorites and appear again in projects that
support them. Press **u** on the device screen or choose **Actions → Show
incompatible devices** to see hidden rows and their platforms. These rows are
for inspection only. Press **u** again to hide them.

Flimru checks the platform directories for Android, iOS, macOS and Linux,
`web/index.html` for web and `windows/CMakeLists.txt` for Windows. Flutter
modules support iOS and Android. If Flimru cannot identify a project layout
or a custom target's platform, it keeps the target visible. Platform support
doesn't guarantee that a disconnected favorite, SDK or build is ready.

When launch configurations use different app directories, the picker includes
devices for any of those apps. Each launch checks its own working directory
in the chosen checkout. Device-free tests remain available through **Flutter
tests (no device)**. Press **r** to refresh the picker after adding a platform.

### Choose a device and configuration

On the device screen, `↑`/`↓` or `j`/`k` selects a device and `Enter` opens its
compatible configurations. Press `f` to toggle a favorite; favorites are
saved immediately and cached devices remain selectable while discovery runs.
`r` requests a refresh, `c` reloads `launch.json`, `/` filters, and `l` opens
the last console. Click a row to select it, click its star to toggle favorites,
and use the buttons to proceed. The wheel moves through picker items.
On the configuration screen, `r` or `c` reloads `launch.json`; the Reload button
and Actions menu offer the same command. Flimru also checks the selected launch
file every 500 ms and applies changes after two matching observations, typically
0.5–1 second after the final write. A file read, JSONC, or schema error keeps the
last good configurations and shows a persistent Config error until corrected.
If the selected configuration is removed or cannot be identified unambiguously,
select a configuration again before running. Existing sessions keep their
launch-time settings.

For a project launch file, the picker shows runnable entries by default. Press `u` to show
or hide unavailable entries. Press `i` or Enter to see why a selected entry is
unavailable. On a ready entry, Enter starts the run directly in a sole
checkout or outside Git. When there are several worktrees, Enter opens the
worktree picker.
Press `d` on the device screen for **Configuration diagnostics**, even when no
device is selected; some compatibility reasons need a target selection.
`Esc` goes back or requests exit from the device screen. `Ctrl+q` and the Quit
button open a confirmation. Press `Enter` or `y`, or click Quit to confirm.
Press `Esc` or `n`, or click Cancel to dismiss it. Confirming also stops an
active session. `?` opens help in pickers. The Help button and Actions menu
work everywhere.
Drag across console text and release to automatically copy the highlighted range.
This works in live output, scrollback, and saved consoles. New logs continue to be
processed while the selected viewport stays stable. Esc clears selection without
stopping Flutter; a click, scrolling after release, switching consoles, or resizing
also clears it.
A click without dragging does not copy anything. Borders and the scrollbar are
excluded. While dragging, hold at the top or bottom text edge to scroll through
older or newer output, or use the mouse wheel without releasing the button. The
range stays anchored in a snapshot of the available history when the drag began.
ANSI formatting is omitted, Unicode is preserved, and soft-wrapped rows
are joined when copying. Clipboard text is limited to 128 KiB.

For keyboard selection, press **Ctrl+e** or choose **Actions → Select text**.
Arrows position the cursor, Shift+arrows extend the range, Enter copies, and Esc
clears it. Other launcher/Flutter keys leave selection mode and retain their usual action.

macOS uses the system clipboard. SSH and other platforms request copying through
OSC52; terminal support and clipboard permission are required, so the status says
“Copy requested” rather than claiming the terminal accepted it. Use `--no-mouse`
to keep your terminal's own selection behavior instead; many terminals also allow
native selection while holding Shift.

On macOS and Linux, **Ctrl+T** detaches the terminal and keeps runs alive.
Closing the terminal has the same effect. Run `flimru` in the same workspace to
return to the colored console history and the original Flutter process. Only
one terminal can attach at a time. Multiple runs remain available as tabs.
Use **q** or **Esc** in the live console to stop the selected run. Confirm
**Ctrl+Q** to stop all runs and exit. Once the last run ends and no terminal
is attached, the owner keeps ended logs for 15 seconds before exiting.

Function keys are not used. Shortcuts use the **Control** key, not Command (⌘),
and do not require changing macOS keyboard settings.

Every page has an **Actions** button (**Menu** in narrow terminals), also opened
with **Ctrl+p**. It includes all page commands: filtering, favorites, refreshing,
configuration reload, saved logs, Flutter reload/restart/help/DevTools, animation
speed, and exit. Commands remain reachable at the minimum 34 × 12 size.
Use arrows, Tab/Shift+Tab, Home/End or PageUp/PageDown to navigate the menu;
Enter/Space activates, and Esc/Ctrl+p closes. The mouse supports clicks, wheel
scrolling, and scrollbar dragging.

The top action bar supports direct keyboard focus. **Tab/Shift+Tab** enters it
from a picker or saved console; **Ctrl+g** works on every page. **Left/Right** moves
through every top command and clickable navigation step, **Home/End** jumps to
the first/last target, and **Enter/Space** activates. **Down**, **Esc**, **Tab**,
or **Ctrl+g** returns to content without running a command. Up from the first list
item also focuses the top bar. A `›` marker and contrasting background show
focus, with a visible text cue. Keyboard-opened menus and
confirmation dialogs restore their trigger focus when dismissed.

In narrow windows the contextual actions scroll into view as focus moves;
Actions/Menu, Help, and Quit stay visible. Click the overflow chevron or scroll
the wheel over the header to reach hidden actions with a mouse. Pointer commands
return to content so mouse and keyboard input can be mixed naturally. Navigation
and paste are not sent to Flutter while the bar has focus; **Tab inside the
unfocused live console still goes directly to Flutter**. Use Ctrl+g to leave or
re-enter its command bar.

Click **Filter /** or press `/` to edit the list filter. Type or paste the
query, then click **Apply** or press Enter. **Clear** or Esc clears it. Search
input is bounded to 512 characters. The compact help fits the smallest supported
terminal; even smaller windows retain a clickable exit when space permits.

In the console, Flutter receives normal typing directly. `r`, `R`, `h`, and
`v` are forwarded to Flutter for reload, restart, help, and DevTools. `q` or
`Esc` requests a graceful stop; builds and tests receive an interrupt after
one second if they do not exit. A second press force-stops it, and a stop is
forcefully completed automatically after eight seconds. `PgUp`/`PgDn` scroll a
10,000-line console history and `End` follows current output. The mouse wheel
scrolls the console, and its scrollbar supports clicks and dragging.
In single-device mode only the latest console is retained. Starting the next
batch releases previous histories. Background discovery and console output
queues are bounded.

For multiple devices, press **m** in the device picker or use **Actions →
Multi-device**. `--multi` enables this mode at startup. Check devices with
**Space**, their `[ ]` checkbox, or the menu, then press Enter and choose one
launch configuration. Only configurations compatible with **every** checked
device can run; an explicit `deviceId` remains a constraint. Tests that do
not need a device cannot be duplicated across several devices. Selection uses
device IDs and survives filtering and discovery, including cached devices.

A batch supports up to **eight** instances. Each has its own PTY, bounded output
queue, 10,000-row history, scroll position, and animation control. All instances
receive output processing and terminal resize updates while hidden. Use
**Ctrl+b/Ctrl+f** or the clickable session tabs to switch; the Actions menu
also lists each console directly. Tabs remain available in the device and
configuration pickers while sessions exist. **●** means running and **○** means
ended. The selected console has a highlighted tab. All eight tabs fit in the
minimum terminal width; labels shorten to their number and state as needed.
Tabs show the device and Flutter flavor, or the launch configuration when no
flavor is set. The console title shows the configuration, device and launch
branch. Use Ctrl+g, Left/Right and Enter to select tabs from the keyboard.
Ordinary reload, restart, DevTools, animation changes, typing and paste affect only
the displayed instance. For an explicit batch request, choose **Reload all eligible** or
**Restart all eligible** in Actions. The number in each action shows the current
eligible count. These target eligible launch-time debug app sessions; unsupported,
ended, and stopping sessions are skipped. The result reports requests queued, skipped, and failed,
not whether Flutter completed the operation.

**q/Esc** stops the displayed instance; pressing it again forces that instance.
Completed consoles remain available for review. **Ctrl+w**, the tab's **×**, or
**Actions → Close ended session** removes an ended tab and releases its history.
Closing the selected tab reveals its neighbor; closing the last tab returns
to the device picker. Ctrl+w leaves running sessions intact: stop one with
q/Esc first, then close its tab. The saved console from a single-device run
also has a tab and can be closed the same way. **Ctrl+d** returns
to the device picker without stopping the batch. **Ctrl+x** or **Actions → Stop all
sessions** stops every instance. Ctrl+x again forces any remaining ones.
Confirmed Quit stops every running instance, even from the picker. The default single-device flow still returns to the picker
automatically after the session ends.

**Ctrl+n**, the **Add** button in wide consoles, or **Actions → Add session** opens
a fresh device selection while existing sessions keep running. Choose a device
or check several devices in multi-device mode, then choose a configuration.
If several worktrees exist, choose the destination. New consoles join the
existing ones and the first new console becomes active. Each addition may use
a different launch configuration. Changing selection mode leaves running
sessions open. Ctrl+d also lets you choose additional runs.
Launching the same configuration on a device where it is already running is
blocked to avoid accidental duplicates; a stopped session can be launched again.

There are at most eight active sessions and eight retained console slots. A
launch that would exceed the active limit is rejected before any child starts.
When adding runs, completed consoles are removed oldest first only if slots
are needed; running consoles are preserved. Once all sessions have ended,
starting a new batch replaces the previous histories. An unsuccessful addition
in single-device mode leaves existing sessions and their history unchanged.

Commands are validated before any instance starts. A startup failure is shown
in that device's console, and other instances can continue. Each addition uses
its selected configuration's arguments and environment; fixed application/server
ports in your configuration must support simultaneous runs.

## Choose a Git worktree for a run

Choose your device and launch configuration first. When several Git worktrees
exist, press **Enter** or click **Worktree** to list checkouts. Filter by branch
or path with **/**, press **i** for the full checkout path, or press **r** to
refresh the list. Press **Enter** or click **Run** to launch in the selected
checkout. **Esc** returns to the configuration picker.

Flimru looks for the same relative Flutter project and launch file in the
selected checkout and resolves its Flutter SDK and FVM settings unless you set
an explicit SDK. When running in a different checkout, the launch configuration
must match a unique name and use the same Flutter flavor. To see configurations
defined only in another checkout, press **w** in a picker or use **Actions →
Switch catalog**. This returns you to device selection in that catalog.

Existing sessions stay open, and each console title shows its launch branch.
To run two worktrees at once, choose different devices. Flimru reports a device
conflict before starting a run in another worktree.

All linked checkouts of the same Flutter project share one owner. A project
in another subdirectory of the same repository has its own sessions. Run
`flimru` from any linked checkout to attach. Returning to the picker shows
the local checkout's catalog.

The CLI and MCP default to the caller's project. Use
`flimru session targets --worktree feature/login` to inspect another checkout.
On start, pass the same `--worktree` and select a configuration from that
checkout. This works even for a configuration defined only there and leaves
the open picker catalog unchanged. See [the agent guide](agents.md#linked-worktrees).

## Search and export console output

Press **Ctrl+s** or choose **Actions → Search console** on a live, ended, or saved
console. This freezes a snapshot of retained output while live sessions continue
running. Search is literal and case-insensitive, with highlighted matches and a
current/total count. Queries are limited to 512 characters.

Type or paste a query, then press Enter to read. In reading mode, `/` or Ctrl+s
edits the query; `n` and `N` move to the next and previous match; `f` cycles All,
Errors, Warnings, and Errors + warnings; `r` refreshes the snapshot; and `i`
shows source details. Arrow keys and Page Up/Down scroll. Severity filters use
recognized line prefixes; unclassified continuation lines are not inferred to
belong to an error or warning. While editing, these letters are query text. Esc
first leaves editing and then resumes the live console; **Actions → Resume live
console** also leaves review. Review input does not reach Flutter; use Actions
for process controls while reviewing. **Actions → Operation details** shows the
latest operation message and the full saved path and byte count, including after
resuming live output. Exceptionally long messages are marked as shortened.

Choose **Actions → Export retained console log** to save UTF-8 text. The editable
destination defaults to a generated name in the project's `flimru-logs/`
directory; an existing file is never overwritten. In review, export uses the
frozen snapshot; otherwise it captures retained output when invoked. It includes
all retained content regardless of the query or severity filter, but not output
already evicted from history. The log text may contain sensitive information.

Console ANSI colors (including 256-color and RGB), backgrounds, and emphasis are
preserved in live output and saved history. Plain recognized severity prefixes
receive fallback colors: errors red, warnings amber, info cyan, and debug gray.
This includes Android logcat priorities and `[logger] LEVEL:` / `[LEVEL]` forms.
Lines with supplied ANSI colors keep their original styling; ordinary messages
are not classified from words buried in their text.

Colors are always enabled, including when the shell sets `NO_COLOR`. New sessions
request colored child output and advertise a truecolor-capable PTY. Explicit
`launch.json` environment values are applied last. Home/End and the matching menu
commands jump to oldest/latest output in both the live and saved console.

Press **Ctrl+a** or click the animation speed button to toggle normal / **5× slower**,
using the same Flutter `timeDilation` control as DevTools. The button displays
the app's confirmed value, including changes made in DevTools. Each console
remembers its selected factor and restores it when hot restart replaces the
isolate or reconnects the VM Service. Restart polling is temporarily faster;
delayed extension registration shows **restoring 5×…** and transient errors do
not erase the preference. Choosing normal speed cancels slowdown restoration.
It becomes available once a debug/profile app reports its local VM
Service and registers the extension. Release apps and standard Flutter tests
show it as unavailable; connection failures show disconnected rather than
claiming a speed change succeeded.

For normal debug/profile runs, Flimru asks Flutter to write its VM Service
address into a private file owned by that session. This allows animation control
to connect even when the startup URL was missed in console output. The file is
monitored for address changes and removed after the session closes. Addresses
are not reused across sessions or saved in favorites. An explicitly configured
`--vmservice-out-file` is preserved; custom runners and those configurations
continue to discover addresses from console output.

If animation control is waiting or disconnected, click **Reconnect**, or choose
**Actions → Reconnect animation control**. This retries the connection and sends
Flutter's help command to print its current debugger addresses without restarting
the app. Once the speed is available, use **Ctrl+a** to toggle it. Connection
failures show a short diagnostic without exposing the authenticated URL. A
reachable service without the Flutter animation extension remains unavailable;
reconnecting cannot enable that extension in release apps or ordinary tests.

Restoration uses Flutter's VM Service extension and happens when that extension
becomes callable. It cannot guarantee slowdown before the first frame or before
`main()` runs. Testing those earliest animations at a guaranteed slow speed
requires a debug-only startup hook in the Flutter app which sets `timeDilation`
before `runApp`. A new session starts by observing that app's current value;
animation choices are not shared across consoles or saved globally.

## Shared CLI and MCP sessions

The five MCP tools and `flimru session` commands work without an open terminal.
With no owner, `flimru session list` returns an empty list and
`flimru session targets` scans devices and configurations on demand. A start
creates or reuses the workspace owner. The same session ID works across
detachments for logs, reload, restart and stop.

Put shared settings before the action, for example
`flimru session --project /path/to/app --fvm targets`. The first launcher sets
the owner's explicit overrides, favorites file and refresh interval. Each
checkout otherwise resolves its own SDK, launch file and project helpers.
A conflicting explicit SDK or launch file is rejected. Existing runs remain controllable even if a launch file
becomes invalid.

## `launch.json`

The launcher accepts JSONC, including comments and trailing commas. Supported
configuration fields are `name`, `type`, `request`, `cwd`, `program`, `args`,
`toolArgs`, `env`, `flutterMode`, `deviceId`, `preLaunchTask`,
`runTestsOnDevice`. The `presentation` field is accepted but its sorting and
grouping options are ignored. `type: "dart"` and
`request: "launch"` are the supported values. `toolArgs` is preferred for
Flutter command options. For compatibility, `args` is also forwarded as
Flutter CLI flags. A literal `--` ends option parsing across both arrays.
Flimru preserves every following argument verbatim.
Test configurations use a `program` such as `test` and run `flutter test`.

The supported variables are `${workspaceFolder}` (also
`${workspaceRoot}`), `${workspaceFolderBasename}`, and `${env:NAME}`.
Configurations containing unsupported variables are unavailable and their
explanations identify the unsupported variable.
Debugger breakpoints are not implemented. `customTool`, `customToolReplacesArgs`,
`vmAdditionalArgs`, and `dartAdditionalArgs` are unsupported and block the
configuration when supplied.

`deviceId` pins a configuration to its matching target, so it is offered only
when that device is selected. Widgetbook configurations commonly pin a nested
`cwd` to `widgetbook` and use the `web-server` target. On Apple Silicon, a checkout can provide
`scripts/run_mac_designed_for_ipad.sh` for **My Mac (Designed for iPad)**.
This runner takes Flutter build arguments and performs the build and launch
itself. Use `preLaunchTask` for project setup or validation such as checking
input files before the launch.

### Pre-launch tasks

Set `preLaunchTask` to a label in the selected checkout's `.vscode/tasks.json`
or use `${defaultBuildTask}` with one task marked as the default build task.
Flimru runs the task once per launch, before Flutter, and shows its output in
the same console. A failed task or dependency prevents Flutter from starting. When a run fails,
its console shows the main error above the transcript. When Flimru cannot
identify a specific error, it shows the last few relevant lines.

On Unix, Flimru supports version `2.0.0` JSONC catalogs, foreground `shell` and
`process` tasks, and dependency-only tasks. Dependencies run in parallel by
default. Set `"dependsOrder": "sequence"` to run them in declaration order.
Shared dependencies run once per launch. Task `options.cwd` defaults to the
checkout and `options.env` overrides the task's inherited environment.
Use the same variable substitutions as in `launch.json`. Shell tasks default to
`/bin/sh -c`. You can specify a POSIX-compatible `options.shell` executable
with arguments ending in `-c`. Process tasks keep argument boundaries.
Shell arguments support shell expansion, such as `$NAME` from `options.env`.
Use a single command string for scripts or a `{ "value": "...", "quoting":
"strong" }` argument to pass shell syntax literally. Background tasks, problem matchers, task
providers, platform overrides, and interactive variable substitutions are
unsupported. Flimru reports unsupported execution settings before starting.

### Saved runs

On Unix, open **Saved runs** from the Actions menu or press **H** in the picker.
Choose a run to read its saved transcript, including after Flimru restarts.
Flimru keeps the 10 most recent finished runs per checkout, with up to 256 KiB
of transcript per run. It stores them in a private `flimru-run-history`
directory beside the settings file, so a custom `--state` also sets the
history location.

Saved transcripts collapse progress redraws into the final text for each line.
The live console continues to render the full terminal output.

Saved transcripts redact known environment and Dart define values, including
values read from JSON and dotenv define files. If Flimru cannot read a define
file it withholds the saved transcript. Live output and explicit console
exports may still contain secrets printed by the app or its tasks.

State is stored as JSON in the platform configuration directory. If the file
is corrupt, the launcher warns and disables persistence so the original file
is preserved until repaired.

For project checks, install the audit tool with `make setup-tools`, then run
`make check`. This enforces formatting, all-target Clippy warnings, regression
tests, and dependency advisories (including warnings). Rust's `rustfmt` and
`clippy` components are required. The lint configuration denies production
`unwrap`/`expect`, explicit panics, undocumented unsafe blocks,
`std::sync::mpsc::channel`, `std::mem::forget`, and direct process exit.
All checks run locally. GitHub Actions is disabled for this repository.

The optional real Dart VM Service test can also be run with:

```sh
FLUTTER_TUI_TEST_DART=/path/to/dart cargo test --test terminal_flow real_dart_vm -- --ignored
```

The VM test uses an isolated extension fixture; it does not launch your project.

Further reading: [Ratatui](https://ratatui.rs/) and the [Dart launch
configuration documentation](https://dartcode.org/docs/launch-configuration/).
