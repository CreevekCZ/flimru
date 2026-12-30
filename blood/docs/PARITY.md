# Flimru 0.3.1 qualification

Checked 2026-12-30 against Rust revision `c5cb826c51c96afafe5b75f249768a7aafb1eb14`. [The contract](CONTEXT.md) records the source references and acceptance checks. See the [build guide](../README.md), [test commands](../tests/README.md) and [disk measurements](BUILD_SIZE.md).

The Blood executable implements the picker, terminal client, persistent owner, launch planning, PTYs, history, shell commands and MCP server. It starts itself for the owner and task runner. It uses the official `tui`, `terminal`, `vt` and `pty` packages. The PTY package includes a C helper. The Mac executable links only to system `libSystem`. Flutter, Git, configured project tools and local platform utilities must be available as applicable. Rust is only used for comparison tests.

## Evidence

| Area | Verified behavior | Repeatable evidence |
| --- | --- | --- |
| Package | Installed Blood 0.0.26 verified 14 dependencies. Frozen check passed, zero lint findings and 78 tests passed. A separate copy fetched into an empty package cache, kept the lockfile unchanged and built offline. | [Manifest](../package.blood), [lock](../package.lock), [measurement driver](../tests/footprint.py) |
| Source layout | `blood --frozen map --all` found the same 42 source and test files after the move. The isolated copy preserved all 42 files, the manifest and lock. `blood --frozen test --list` reported the same 78 tests in both layouts and the copy. | [Source map](../README.md#source-map), [copy test](../tests/test_package_sources.py) |
| Project and SDK | Nested project resolution, FVM, JSONC, built-in Debug, named and custom launches, malformed catalogs, latest valid file, manual and automatic reload, late Enter, device/platform filtering, helper and prelaunch tasks | [Catalog tests](../launch/catalog_tests.blood), [tasks](../tasks/resolver_tests.blood), original terminal tests |
| Worktrees | Main and sibling SDKs, concurrent starts, project identity, recreated checkouts and branches, custom entry validation, name/flavor checks, picker restoration, per-checkout recents and older-owner locks | [Worktree validation](../worktrees/validation.blood), [picker tests](../ui/input/picker_tests.blood), [legacy lock test](../ui/input/keys_tests.blood), original worktree fixtures |
| Owner | Single viewer, detach, hangup, reattach to same PID and colors, resize, stale viewer, timeout, signal cleanup and retention. Eight concurrent children, busy and partial socket clients, more than 2 MiB of traffic, log truncation, duplicate refusal and forced stop | [Owner driver](../tests/owner.py), [viewer](../tests/viewer.py), original shared-session fixtures |
| State and history | Legacy favorites and recents format, corrupt settings, symlinks, private history, ten-entry pruning, redaction, cursor paging and post-quit access | [Storage tests](../storage/state_tests.blood), [Rust-format sample](../tests/protocol.py), saved-run terminal fixture |
| CLI and MCP | 34 reports matched the installed Rust reference, including help, missing sessions, paged targets, selectors, saved history, six tools, four protocol versions and fallback negotiation. Invalid inputs and 32 KiB framing also tested. | [Protocol comparison](../tests/protocol.py), [RPC boundaries](../commands/mcp_tests.blood), bidirectional start, logs and control fixtures |
| Terminal | 65 standard tests from the original checkout passed. The separately enabled real Dart VM Service test passed. The Dart app exposes a fixture time-dilation extension. | [Harness](../tests/rust_fixtures.py), [original tests](../../tests/terminal_flow.rs) and their support modules |
| Rendering | 34×12, 80×24 and 120×40 layouts, minimum-size dialogs, compact actions, truecolor wine theme, original child ANSI, resize, quiet frames and hidden floods | [Screen tests](../ui/viewer_tests.blood), [viewer](../tests/viewer.py), [sample terminal](preview.png) |

The harness copies the Rust test sources into temporary storage. It uses a test-only package and the original source constant. The only endpoint edit changes the socket directory literal in the test copy to inspect the separate Blood owner. The harness compiles no Rust launcher. The SDK fixtures launch real processes in real PTYs with known arguments and output. They do not build, install or run a Flutter app.

## Keyboard audit

Compared [shortcut mapping](../../src/shortcuts.rs), [event ordering](../../src/main.rs#L3033), [PTY bytes](../../src/main.rs#L4541), [selection](../../src/selection.rs), [search](../../src/console_search.rs) and dialog handlers with [Blood dispatch](../ui/input/keys.blood), [pickers](../ui/input/picker.blood) and [modal input](../ui/input/dialogs.blood). The [PTY keyboard audit](../tests/keyboard.py) passed **106 key sequences**, 74 in the console workflow and 32 in the picker workflow. Unit tests cover additional modifier and modal states. Sequence counts include multi-key inputs and checks that nothing reached the child.

| Context | Controls and precedence |
| --- | --- |
| Global | Exact Ctrl+T detaches even over a dialog. Ctrl+Q asks to quit. Plain Enter or Y confirms. Modified Enter, Esc and N cancel. Ctrl+C asks to quit outside the live console when no earlier handler owns it. |
| Picker | Arrows, j/k, Home, End, Enter, Esc and q. Filter with /, paste, Backspace, Enter and Esc. Ctrl+X precedes picker editing. Device actions include f, m, Space, r, c, u and d. Configurations use r, c, u, i and plain o. Both support ?, H, l and plain w where applicable. |
| Navigation | Ctrl+P toggles Actions. Ctrl+G changes keyboard focus. Tab, Shift+Tab, arrows, Home, End, Space, Enter and Esc act on the focused control. Ctrl+B/F switch consoles. Ctrl+D returns to devices. Ctrl+N adds. Ctrl+W closes ended sessions. Ctrl+X stops all outside protected views. |
| Dialogs | Separate coverage for history list and log, worktree paths and filtering, diagnostics, help, custom entry, mode and flavor, export path, pending writes, source details, operation and batch reports. See [dialog tests](../ui/input/dialogs_tests.blood) and [picker tests](../ui/input/picker_tests.blood). |
| Live console | r/R/h/v, Ctrl+C, UTF-8, Tab, Enter, arrows, Backspace, Delete, Alt prefixes, bracketed paste and free Ctrl letters reach the selected process. Ctrl+A controls animation speed. Esc and q request stop. Page keys, Home and End scroll. Function keys, Insert and BackTab stay out of child input. |
| Review | Ctrl+S captures or reopens editing. Ctrl+U clears a draft. Enter switches to reading. / edits, n/N navigate, f filters, i shows the source and r refreshes. Arrows, Home, End and page keys scroll. Esc unwinds one level. Ctrl+X, Ctrl+A, Ctrl+E and ordinary typing cannot control Flutter while reading. |
| Last console | Up/Down, k/j, page keys, Home and End scroll. An unhandled key returns to the picker. Ctrl+W closes the ended console. |

The control byte tests cover all 26 Ctrl letters. Traditional terminals encode Ctrl+I as Tab and Ctrl+M as Return. The Blood decoder also aliases Ctrl+H and Ctrl+J by default. Flimru checks the decoder's original byte span to preserve these as 08 and 0A in raw input without changing DEL, CR or paste data. Terminal emulators can intercept shortcuts before sending anything. Tests cover the bytes delivered by a PTY, not every keyboard layout, terminal emulator or multiplexer.

## Live select and copy

- [Selection PTY](../tests/selection.py) holds the mouse down before the first drag event. The fake SDK emits 45 new rows and a marker per burst. The script confirms new rows through `session logs` while the visible selection stays frozen. It repeats during drag and after release. OSC 52 contains the original text with wide and combining Unicode characters, without ANSI or panel borders.
- The script verifies wheel scrolling across the anchor, no copy on a plain click, keyboard selection during output and Esc returning to the live tail. It checks that the session remains running with no input leaked. The original fixtures also cover stationary edge scrolling, saved-console drags and clipboard escape sequences.
- [Key tests](../ui/input/keys_tests.blood) cover Ctrl+E, Shift extension, Home/End, Enter, a returning drag, wide-cell tails, wrapped text, the 65,536-cell selection budget and 128 KiB copy limit.
- [Local clipboard](../ui/console/clipboard.blood) uses a nonblocking stdin pipe to `/usr/bin/pbcopy` on local macOS. A new copy replaces the previous job. Exit or a two-second deadline aborts and reaps it. Tests send Unicode to an isolated file sink and exercise a stalled child. SSH and Linux use OSC 52. Tests read the OSC payload from the PTY and leave the actual clipboard untouched. Clipboard permissions and a real paste into another application remain untested.

## Platforms

| Target | Result |
| --- | --- |
| Apple silicon Mac | Optimized native executable ran on macOS 27.3.1. The selected Xcode SDK was 27.3. Verified minimum 14.4. No execution test on 14.4 itself. |
| Intel Mac | Cross-linked an x86-64 Mach-O with minimum 14.4. Execution untested. |
| Linux x86-64 and ARM64 | Blood produced complete static musl ELF binaries, including all five PTY functions. The cross-check verifies the machine type, executable entry and absence of dynamic segments. No running Linux environment was available for execution. Linux needs a working devpts filesystem and /proc/self/exe. |
| Windows | The original [usage guide](../../docs/usage.md) leaves Windows unqualified. This port uses Unix sockets and POSIX process APIs. It has no qualified Windows build. |

The installed Rust binary targets macOS 11.0. **Blood loses macOS 11.0 through 14.3 support.** The [Blood compiler](https://github.com/anomalyco/blood/blob/v0.0.26/compiler/emit/cc.blood#L150-L163) defaults to 15.0 and rejects deployment targets below 14.4. Requesting 11.0 produced a 15.0 binary. With `MACOSX_DEPLOYMENT_TARGET=14.4`, both Mac links produced 14.4. The executable imports `os_sync_wait_on_address`, its timeout variant and both wake functions. The selected SDK's `os/os_sync_wait_on_address.h` marks these APIs available from 14.4. The build uses the compiler's target selection. No load command was patched.

To repeat the platform checks from `blood/` after fetching dependencies, use a temporary output directory and the selected Xcode. On a Mac with LLVM LLD, the last command downloads SHA256-checked Debian musl and GCC runtime packages into temporary storage and removes them after linking. Pass an absolute path via `--lld` if `ld.lld` is outside PATH.

```sh
(
  set -eu
  scratch=$(mktemp -d)
  trap 'rm -rf -- "$scratch"' EXIT
  export TMPDIR="$scratch" MACOSX_DEPLOYMENT_TARGET=14.4
  xcode-select -p
  blood --frozen build --offline --target x86_64-apple-darwin -o "$scratch/intel"
  xcrun vtool -show-build .build/flimru
  xcrun vtool -show-build "$scratch/intel"
  xcrun dyld_info -imports .build/flimru | grep os_sync
  otool -L .build/flimru
  python3 -B tests/linux_cross.py --download
)
```

## Remaining differences and boundaries

- A Blood owner and a Rust owner have independent private socket protocols and directories. Use the same implementation for the viewer, CLI and MCP clients of a run. Before launching, Blood checks the older grouped and sibling locks. This guard cannot prevent the opposite race if a Rust client starts later. Avoid simultaneous starts across implementations.
- Internally Blood exchanges structured requests and terminal snapshots. Its private request cap is 1 MiB. The public MCP line limit stays at 32 KiB. Snapshot updates and search use Blood's VT model and event loop. Reflow after unusual resize sequences, very large catalogs, capture timing and extreme styled output can differ. The layout and wine palette are intentionally distinct. Diagnostic and argument-error wording can vary.
- Tests establish the cases above. Real Flutter toolchains, simulators, physical devices, OS pasteboards, remote terminal permissions and native Linux execution remain outside this run. No installer, package release, migration of active runs or change to the original application is part of this checkout.
