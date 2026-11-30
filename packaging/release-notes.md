Run Flutter from linked Git worktrees in one Flimru window.

- Open the searchable worktree picker with `w` or **Actions → Switch worktree**.
- Load each checkout's launch configurations and Flutter or FVM SDK while
  existing runs stay open. Console tabs show the branch where each run started.
- Run different worktrees on different devices in the same window. Flimru
  catches device conflicts and detects when the selected checkout was replaced.

Agents can list and control runs in the window by session ID. Select the
window's original checkout when discovering targets or starting a run via CLI
or MCP.

The binary is for Apple Silicon Macs. Use the [Homebrew or agent setup instructions](https://github.com/CreevekCZ/flimru/blob/main/README.md#install).
For manual downloads, verify the archive with `SHA256SUMS`. MIT licensed.
