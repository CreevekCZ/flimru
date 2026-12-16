# Release Flimru

Flimru's source and releases are hosted at `CreevekCZ/flimru`. The Homebrew tap is
`CreevekCZ/homebrew-tap`, with its local checkout at `~/Developer/homebrew-tap`.
The tap keeps formulas at its root.

## Prepare a local draft

Update the package version in `Cargo.toml` and `Cargo.lock`, then review
`packaging/release-notes.md`. To test the current checkout before committing,
choose a fresh output directory. This example uses version 0.3.0.

```sh
python3 scripts/prepare_release.py --allow-dirty --output dist/v0.3.0-draft
(cd dist/v0.3.0-draft && shasum -a 256 -c SHA256SUMS)
```

This leaves the normal release directory free. With uncommitted changes,
`build-info.json` records `source_dirty` as `true` and the digest of the build
inputs. The commit alone cannot reproduce those changes. Rebuild from a
clean commit before distributing the archive.

## Build and validate a release

On an Apple Silicon Mac with Rust, Python 3.9+, and the Xcode selected by
`xcode-select -p`, run the project checks and build the release.

```sh
make setup-tools
make check
make release
```

Build from a clean commit on `main`. The output goes to `dist/v<version>/`.
If that directory exists, pass a fresh path to `scripts/prepare_release.py`
with `--output` instead of running `make release`.
The builder checks the binary's ARM64 architecture, system library linkage,
ad-hoc signature, and JSONC parsing. It records the source commit and tested
macOS version in `build-info.json`. The deployment target is macOS 11.0.
Developer ID signing, notarization, and runtime testing on older macOS versions
are separate from this build.

Check the archive with `shasum -a 256 -c SHA256SUMS` in the output directory.
It contains the CLI, MIT license, README with screenshots, guides, and an example launch file.

## GitHub draft

After the clean build commit is on `main`, read the tag, archive and commit
from the output directory's `build-info.json`. Check the draft target and
attached checksum before publishing.

```sh
test "$(plutil -extract source_dirty raw build-info.json)" = false &&
tag=$(plutil -extract tag raw build-info.json) &&
archive=$(plutil -extract archive raw build-info.json) &&
revision=$(plutil -extract source_revision raw build-info.json) &&
shasum -a 256 -c SHA256SUMS &&
gh release create "$tag" "$archive" SHA256SUMS \
  --repo CreevekCZ/flimru --draft --target "$revision" \
  --title "Flimru $tag" --notes-file release-notes.md
```

To refresh an existing draft, update its target and notes with
`gh release edit` and replace both assets with `gh release upload --clobber`.
Build a new version to change a published archive.

## Homebrew

Copy the generated `flimru.rb` to the root of the local tap checkout. To test
before public distribution, use a temporary copy of the formula in a local
test tap. Use a `file://` URL for the archive, set `version` to the version
in `build-info.json` and keep the generated checksum. The explicit version lets Homebrew resolve the
local filename correctly. Run `brew style --formula`, `brew install --skip-link`,
and `brew test --force` on the test formula. Verify `flimru --version` from its keg.

Download the published archive without authentication and verify its checksum.
Commit and push the generated formula, then test the two Homebrew commands
from the [README](../README.md#install).
