# Run Flutter from Git worktrees

Proposed for Flimru on macOS and Linux. Start Flimru in a Flutter checkout, then use the same window to launch that app from any linked worktree with the corresponding Flutter workspace. A developer can switch checkouts from the picker while an agent launches from its own checkout. Flimru keeps each console attached to the checkout that started it.

## Where it fits in the TUI

This extends the existing toolbar, device and configuration pickers, and session tabs. The launch sequence stays **Device → Configuration → Run**. The worktree sets the context for that sequence.

- **Launcher header.** Show `Flimru / app · main` on Devices and Configurations when the repository has linked worktrees. Put **Worktrees** immediately after the primary Next or Run action on the toolbar. Include **Switch worktree** in Actions and bind `w` on both pickers. In the console, offer **Switch worktree** in Actions. **Add session** (`Ctrl+n`) still opens Devices, with Worktrees available there.
- **Worktree picker.** Open a modal over the current page. Start with the current worktree focused. Put it first, followed by other worktrees with active runs, then the rest by display name. Show the branch or `Detached · <short SHA>`, a disambiguating path, the active run count where relevant, and one reason for any unavailable row. Use the existing focused-row style and a plain-text `Current` marker. Keep the full path reachable through **Details** even at the minimum size.
- **Selection.** Use arrows or the wheel to move, click a row to focus it, and use Enter or **Use worktree** to confirm. `/` and the Filter button open a branch/path filter with paste support. `i` and Details open the selected row’s path and any recovery instructions. On a blocked row, Enter opens Details and the footer offers Details as the primary action. `r` and Refresh update the Git list while preserving focus by path. Escape closes Details or filter editing first, then dismisses the picker and restores its trigger. Choosing the current row also dismisses the picker.
- **After switching.** Commit the change when Flimru has loaded the new checkout’s launch context. Return to Devices with the new branch visible. Restore a previously used device only if it is still available in that checkout. Clear checked devices, the previous configuration selection, and the previous picker filter. The user can then choose the device and configuration without re-opening Flimru.
- **Run identity.** On a console page, show the run’s worktree in its console heading, even if the launcher is pointed elsewhere. Use branch and device on tabs where they fit. Keep the existing number, running/ended marker, and close target at 34 × 12. Add **Session details** with the full checkout path, launch directory, device and configuration for live, ended and saved consoles. Include the worktree in Actions’ console entries and batch reports where sessions would otherwise look identical.
- **Focus and layout.** Reuse the existing `Ctrl+g` toolbar focus, `Ctrl+p` Actions menu, contextual overflow, and Ratatui colors. Derive hit areas from the same layout as rendering. The picker owns typing, paste and scrolling while open. A session ending leaves the picker open. On cancel, return to the original console by ID if retained, or Devices if it was released. Ordinary console typing stays available to Flutter with the picker closed. At 34 × 12 use one-line rows, a pinned action footer and scrolling details. At wider sizes use the space for paths and reasons. Preserve the focused row and scroll position on resize. Strip terminal control characters from display labels and truncate by terminal cells.

### Proposed terminal layouts

Device picker with a launch checkout selected and two runs already open (80 × 24 excerpt).

```text
Flimru / app · feature/profile                                         2 running
 Next  Worktrees  Multi: off  Refresh  Configs  │ Actions  Help  Quit
 1● main · iPhone 16       2● feature/profile · Pixel 9
┌ Devices (3) ─────────────────────────────────────────────────────────────────┐
│ › ☆ iPhone 16                                                                │
│     iOS · simulator · running main                                           │
│   ☆ Pixel 9                                                                  │
│     Android · emulator                                                       │
│   ☆ iPad mini                                                                │
│     iOS · simulator                                                          │
└──────────────────────────────────────────────────────────────────────────────┘
↑↓ select · Enter next · w worktrees
```

The same picker at the supported 34 × 12 minimum. A blocked row can still be focused to read its details.

```text
┌ Worktrees ─────────────────────┐
│ [Filter /] [Refresh r]         │
│   main                 Current │
│ › feature/profile      1 run   │
│   fix/login     No launch file │
│   Detached · 8f31b2a           │
│                                │
│ ↑↓ select                      │
│ [Use worktree] [Details i]     │
│ Enter use · Esc cancel         │
│                                │
└────────────────────────────────┘
```

### Feedback and recovery

| Situation | What Flimru shows and does |
| --- | --- |
| Git is refreshing or the destination is loading | Keep the old launcher context and selection visible. Show `Finding worktrees…` or `Loading feature/profile…`. Allow Escape to cancel the selection. A late result may update cached data and can never complete a canceled switch. |
| There is one worktree, no Git, or the folder is outside a repository | Keep the existing launcher and its density. For a Git project with one worktree, Actions still offers **Switch worktree** and its Refresh action so a newly created checkout is discoverable. |
| A row lacks a launch file, has invalid JSONC, or cannot resolve Flutter | Keep the row visible and focusable. Details show the expected file or SDK and how to fix it. Refresh retries after repair. A failed switch leaves the user’s existing picker or console intact. |
| The filter matches zero rows | Show `No worktrees match “…”` and offer Clear. Git errors and an empty filter result get distinct messages. |
| A worktree moves or is removed | Refresh removes the old choice or shows it as unavailable when Git still lists it. If it was selected for launch, keep its label and disable Run until the user selects a valid checkout. Existing consoles retain their launch-time paths. |
| Another worktree has a live run on the selected device in this window | Label the occupied target with its worktree. Preflight explains which run to stop or that another device can be used. Leave it available for configurations that do not use the device. |

## Agent and CLI behavior

The host window owns the pool of sessions. The client’s `--project` or startup directory locates the host and supplies the default launch checkout. An explicit worktree selects a checkout inside that host’s catalog. Each request resolves independently of the TUI picker.

| Operation | Proposed interface |
| --- | --- |
| Discover | `flimru_worktrees` or `flimru session worktrees` lists registered worktrees with a selector, branch or detached commit, path, readiness and active run count. |
| Read targets | `flimru_targets({worktree})` or `flimru session targets --worktree PATH` returns the effective checkout, configuration revision, readiness, and that checkout’s configuration and device catalog. Omit the selector to use the client’s checkout. Use the same revision for subsequent pages of a worktree-aware listing. |
| Start | `flimru_start` and `flimru session start --worktree PATH --device DEVICE --config NAME` accept the same optional worktree selector and the existing device plus name or index. Require the checkout’s current `config_revision` (`--config-revision` in the CLI) for a worktree-aware start by index. Accept it as an additional check for a start by name. A mismatch asks the caller to refresh targets. Return the session ID and resolved launch checkout. |
| List | `flimru_sessions` and `flimru session list` identify the connected host and show its live and retained sessions with worktree metadata. Add an optional worktree filter to find a match before launching. |
| Inspect, logs and control | Continue using the full session ID and existing log cursor. Route to the window that issued the ID. Picker changes and a new window opening in the client’s checkout leave that ID and cursor valid while the issuing window retains the session. For a session issued by a separate exact window, `--project` can identify that window’s checkout. |

Use the exact checkout path returned by discovery as the selector. Resolve it against the host’s Git catalog. An explicit selector or a request routed through the group socket uses the worktree-aware contract. Keep paths byte-safe internally and list paths the JSON interface cannot represent with a display label and an unavailable reason. In the TUI, block affected worktree launches if a path would be altered when building an argument or expanding a workspace variable. Show which field or path needs an encoding Flimru can pass to Flutter.

Keep the existing quit, search and export guards. While the worktree picker is open, put any allowed agent launch in the background. Otherwise, keep legacy foreground behavior. For a worktree-aware start, bring the new run to the foreground only when it matches the selected checkout and the user is on Devices with no filter, selection gesture, toolbar focus, or menu active. A background launch reports its worktree in the status line and preserves keyboard focus, the picker or filter, and the displayed console.

For background starts, pin the displayed console by session ID, including the saved console. Reclaim the oldest unviewed ended console only when a slot is needed. If the slot limit can only be met by closing the displayed console or a live session, report the capacity conflict before spawning. Restore the active tab by ID after any eviction.

## Checkout and session model

- **Discover related checkouts.** Run `git worktree list --porcelain -z` off the UI thread. Anchor the group on the canonical Git common directory plus the Flutter workspace’s path relative to the repository top level. A linked worktree uses the same relative directory. This keeps `apps/mobile` and `apps/admin` separate in a monorepo. Use the canonical checkout path for identity and the branch for display. Detect detached, prunable, missing or moved entries and revalidate membership when starting a run.
- **Resolve within the checkout.** Load the checkout’s own launch file, Flutter/FVM selection, helper availability, and device catalog. Resolve relative `--launch` and workspace variables inside that checkout. An explicit launch file inside the startup workspace maps by its relative path. An external absolute `--launch` stays scoped to the startup workspace and shows a clear diagnostic on sibling rows. Retain explicit SDK flags and helper opt-outs. Block configurations whose launch working directory or local Dart entry point resolves into another registered worktree, including symlink targets, with a path-specific reason.
- **Keep the UI responsive.** Maintain the existing watcher for the selected launch file. Validate other contexts on demand through bounded, coalescing workers. Key file, SDK and discovery results by checkout and generation. Reuse compatible device discovery where possible and merge pinned and synthetic targets from the requested checkout only. Keep Git, file loading and device discovery outside the TUI’s synchronous shared-request handler. Keep last-good data visible after a read failure and require successful validation before starting from a sibling checkout. Key recent device choices by checkout while keeping favorites shared.
- **Verify the catalog at launch.** Bind each revision to the host, checkout and accepted launch catalog. When a request arrives before SDK or device discovery is ready, return a retryable `loading` response without queuing a launch. For a ready context, have a bounded worker re-read the inactive checkout’s launch file as part of the start request, including changes that preserve the modification time. Compare the revision and build the plan from the same validated snapshot. Complete the original request on the TUI thread before its deadline, after checking membership, device claims and capacity. Discard expired work before dispatch. Keep no-revision index starts for legacy single-workspace requests on the exact endpoint.
- **Choose an endpoint for discovery and start.** Keep the per-workspace socket and add one repository-and-workspace-scoped socket. Both listeners in a host share one issuing instance ID and bounded request-processing budget. For requests without a session ID, use the client’s exact endpoint first and fall back to the group only on a missing listener or connection refusal before sending the request. A second window’s exact endpoint still takes precedence for its checkout. Show which checkout hosts the shared group. If the client cannot infer the intended Flutter workspace in a monorepo, ask for `--project` with the exact workspace path.
- **Keep ID operations with their owner.** Resolve the ID’s issuing instance among the exact and group endpoints with a read-only session inspect before sending a mutation. Verify ownership again on dispatch. A follower keeps its issuing instance and cursor across reads. If the owner closes, report that the session is unavailable. A replacement group owner gets a fresh instance ID. If a connection drops after dispatch, ask the client to inspect the session before retrying a mutation. Omit absent fields from legacy requests and return an upgrade error for explicit worktree features an older host cannot serve.
- **Snapshot each run.** Store canonical checkout and workspace paths, branch or detached commit at launch, and the launch directory alongside the existing run ID and capabilities. Use these for console titles, saved logs, the default log-export location and MCP summaries. An existing run keeps its launch-time config, SDK and metadata through checkout selection, branch renames, catalog reloads and live-to-ended transfer. Keep the window-wide eight-session limit and the existing retention rules for foreground starts.
- **Preflight device conflicts.** Use the same launch preflight for TUI, CLI and MCP. A device-backed run claims its device ID within the window. If another worktree in that window already owns the device, refuse the launch until the run exits, including while it is stopping. Independent Flimru windows and direct Flutter runs can still install onto that device. Preserve existing same-checkout behavior and allow device-less tests in both worktrees. Check all selected devices and available slots before spawning a multi-device batch.

Keep the first release focused on choosing and running an existing checkout. Creating, moving and deleting Git worktrees stays in Git.

## Implementation order

1. **Construct a checkout context and catalog.** Extract workspace, launch-file and SDK resolution from the single-context startup in [main.rs](../src/main.rs). Test Git parsing, detached worktrees and workspace mapping with temporary Git fixtures. Adapt availability and device discovery to accept a checkout context and reuse the current [launch planning](../src/tool.rs) and [configuration reload](../src/config_reload.rs) paths.
2. **Make run ownership explicit.** Add launch provenance to [Run](../src/runs.rs), log/export metadata and the shared launch preflight. Exercise same-name configurations in two worktrees, late worker results and cross-worktree device conflicts before exposing the picker.
3. **Integrate the picker and labels.** Extend the [Ratatui toolbar, Actions menu and tabs](../src/ui.rs) using their shared focus and click geometry. Add the modal, compact layout, session details and recovery states. Verify the Add session and cancel paths while another run continues output.
4. **Expose the same model to agents.** Extend the [shared commands](../src/shared.rs), [MCP tools](../src/shared/mcp.rs) and [local transport](../src/shared/transport.rs). Exercise first-window ownership, exact routing with two windows, fallback from a sibling checkout, and requests that arrive while the person is navigating the TUI. Update usage and agent documentation after the implementation passes those flows.

## Acceptance checks

- Capture TUI renders at **34 × 12**, **80 × 24** and **120 × 40** for normal, filtered, loading, missing launch file and mixed-worktree session states. Verify long and non-ASCII branch/path text, all eight tab/close targets, full details, focus restoration, and keyboard and mouse hit targets.
- Use the existing PTY test harness and a fake Flutter tool with two real Git worktrees. Give both worktrees the same launch configuration label and different entry points or SDK wrappers. Assert each receives its own working directory, arguments and environment. Test the switch, parallel launches, checkout disappearance and failed or canceled switches. Reorder the inactive checkout’s configurations between pages and before an index start, then verify that the stale revision is rejected. Test a checkout with actual non-UTF-8 path bytes and confirm a launch that would alter its arguments is rejected before Flutter starts.
- Start via the group from a sibling checkout, begin following its logs, then open an exact window in that sibling. Verify follow, inspect and stop still reach the issuer. Repeat after owner exit, group replacement, and an older exact listener. Verify the same-device rule in one window and its documented scope with two independent windows.
- Exercise a background start while reading a saved console and with all eight retained slots filled. Verify the displayed console, selection or scroll position, and focus survive. Confirm a capacity rejection spawns no child when only live sessions and the displayed ended console are present. Let the last run exit while the picker is open, then cancel and verify focus returns to the expected page.
- Run a normal Flutter smoke test through Flimru with two worktrees of one app on two supported simulator or emulator targets. Start one through the TUI and one from an agent in the sibling checkout. Confirm both show the expected build, switch between consoles, reload one run independently, stop it, and verify the other stays live. Also verify the refusal when both request the same occupied device.
- Review the integrated changes against the keyboard and mouse flows, context isolation, protocol compatibility and the existing non-Git workflow. Fix findings and rerun their checks before calling the feature ready.
