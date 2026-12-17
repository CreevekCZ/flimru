Flimru now reattaches to a live Flutter console when the new terminal has
different dimensions. The background session owner uses the terminal viewer’s
reported size, so opening or resizing the console keeps the existing Flutter
process running.

## Upgrading

On Apple Silicon, run `brew update` and `brew upgrade CreevekCZ/tap/flimru`.
New session owners use the fix after upgrading. Existing runs keep their
original owner until it exits.

For manual downloads, verify the archive with `SHA256SUMS`. MIT licensed.
