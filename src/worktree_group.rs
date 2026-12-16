//! Socket identity and agent selectors for one Flutter project across Git worktrees.
//! Each discovery is a snapshot. Refresh it for each new target or launch request.

use crate::{
    project::LAUNCH_PATH,
    worktrees::{Checkout, CheckoutIdentity, Project},
};
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

#[derive(Debug)]
pub struct Group {
    project: Project,
    rows: Vec<Checkout>,
    tokens: Vec<Option<String>>,
}

impl Group {
    pub fn discover(workspace: &Path) -> Result<Option<Self>> {
        Self::discover_with_launch(workspace, Path::new(LAUNCH_PATH), false)
    }

    /// Broken Git metadata must not silently create an independent owner.
    pub fn discover_with_launch(
        workspace: &Path,
        launch: &Path,
        explicit: bool,
    ) -> Result<Option<Self>> {
        let workspace = workspace
            .canonicalize()
            .context("Flutter workspace is missing")?;
        ensure!(workspace.is_dir(), "Flutter workspace must be a directory");
        let Some(root) = checkout_root(&workspace)? else {
            return Ok(None);
        };
        let project = Project::detect_with_launch(&workspace, &workspace.join(launch), explicit)?;
        ensure!(
            root == project.origin,
            "The nearest Git checkout could not be verified"
        );
        let mut rows = project.checkouts(&workspace)?;
        ensure!(
            rows.iter()
                .any(|row| row.root == root && row.workspace == workspace),
            "The current workspace is no longer registered with this repository"
        );
        let mut tokens = Vec::with_capacity(rows.len());
        for row in &mut rows {
            let token = if row.unavailable.is_some() {
                None
            } else {
                match token_for(&project, row) {
                    Ok(token) => Some(token),
                    Err(error) if row.root == root => return Err(error),
                    Err(_) => {
                        row.unavailable = Some("The workspace no longer belongs to this checkout");
                        None
                    }
                }
            };
            tokens.push(token);
        }
        Ok(Some(Self {
            project,
            rows,
            tokens,
        }))
    }

    /// Synthetic transport key. A relative namespace cannot collide with an
    /// absolute non-Git workspace. Never rely on the main checkout containing
    /// this app, or on any particular branch being checked out.
    pub fn key(&self) -> PathBuf {
        let hash = group_hash(&self.project);
        PathBuf::from(format!("git:{:x}", hash.finalize()))
    }

    pub fn rows(&self) -> &[Checkout] {
        &self.rows
    }

    pub fn project(&self) -> &Project {
        &self.project
    }

    /// A token from a listing remains usable after ordinary file edits. A
    /// removed and re-added worktree at the same path gets a different token.
    pub fn selector(&self, row: &Checkout) -> Result<String> {
        let index = self
            .rows
            .iter()
            .position(|candidate| {
                candidate.root == row.root
                    && candidate.workspace == row.workspace
                    && candidate.name == row.name
                    && candidate.launch == row.launch
            })
            .context("Unknown worktree. Refresh worktrees and select it again.")?;
        if let Some(reason) = self.rows[index].unavailable {
            bail!("{reason}");
        }
        let token = self.tokens[index]
            .as_ref()
            .context("No worktree selector available")?;
        ensure!(
            *token == token_for(&self.project, row)?,
            "The worktree changed. Refresh worktrees and select it again."
        );
        Ok(token.clone())
    }

    /// Return the identity for a final check at spawn, after device discovery.
    pub fn validate(&self, row: &Checkout) -> Result<CheckoutIdentity> {
        let identity = self.project.validate(row)?;
        self.selector(row)?;
        Ok(identity)
    }

    /// Absolute checkout and workspace paths, exact branch labels and opaque
    /// selectors are supported. Never pick the first ambiguous detached label.
    pub fn select(&self, selector: &str) -> Result<&Checkout> {
        self.select_validated(selector).map(|(row, _)| row)
    }

    /// Keep the validated identity for another inexpensive check after a
    /// device scan, without making a second pass over Git's worktree list.
    pub fn select_validated(&self, selector: &str) -> Result<(&Checkout, CheckoutIdentity)> {
        ensure!(!selector.is_empty(), "Specify a worktree selector");
        let path = Path::new(selector);
        let canonical = if path.is_absolute() {
            path.canonicalize().ok()
        } else {
            None
        };
        let mut matches = self.rows.iter().zip(&self.tokens).filter(|(row, token)| {
            token.as_deref() == Some(selector)
                || row.name == selector
                || row.root == path
                || row.workspace == path
                || canonical
                    .as_ref()
                    .is_some_and(|p| p == &row.root || p == &row.workspace)
        });
        let (row, _) = matches.next().context(
            "Unknown or stale worktree. Refresh worktrees and select a current path or ID.",
        )?;
        ensure!(
            matches.next().is_none(),
            "Ambiguous worktree. Choose its exact path or ID."
        );
        Ok((row, self.validate(row)?))
    }
}

fn checkout_root(workspace: &Path) -> Result<Option<&Path>> {
    for ancestor in workspace.ancestors() {
        match fs::symlink_metadata(ancestor.join(".git")) {
            Ok(_) => return Ok(Some(ancestor)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error).context("Could not check Git metadata"),
        }
    }
    Ok(None)
}

fn group_hash(project: &Project) -> Sha256 {
    let mut hash = Sha256::new();
    for path in [&project.common_dir, &project.workspace_relative] {
        hash.update(path.as_os_str().as_encoded_bytes());
        hash.update([0]);
    }
    hash
}

/// Identify the listed checkout and workspace without invalidating ordinary file edits.
pub fn token_for(project: &Project, row: &Checkout) -> Result<String> {
    ensure!(
        row.workspace.canonicalize()? == row.workspace
            && checkout_root(&row.workspace)? == Some(&row.root),
        "The Flutter workspace is redirected or inside a different Git checkout"
    );
    let mut hash = group_hash(project);
    hash.update(row.root.as_os_str().as_encoded_bytes());
    hash.update([0]);
    hash.update(row.name.as_bytes());
    hash.update([0]);
    // Directory mtimes change when the user edits project files. Use file
    // identity and birth times, plus mtime solely for a linked .git marker.
    for path in [
        &project.common_dir,
        &row.root,
        &row.workspace,
        &row.root.join(".git"),
    ] {
        let meta = fs::symlink_metadata(path)?;
        ensure!(meta.is_dir() || meta.is_file(), "Unexpected Git metadata");
        hash.update(meta.dev().to_le_bytes());
        hash.update(meta.ino().to_le_bytes());
        let birth = meta
            .created()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |time| time.as_nanos());
        hash.update(birth.to_le_bytes());
        if meta.is_file() {
            hash.update(meta.mtime().to_le_bytes());
            hash.update(meta.mtime_nsec().to_le_bytes());
        }
    }
    Ok(format!("wt:{:x}", hash.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{os::unix::fs::symlink, process::Command};

    fn git(cwd: &Path, args: &[&str]) -> Result<()> {
        let output = Command::new("git")
            .current_dir(cwd)
            .env_remove("GIT_DIR")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .args([
                "-c",
                "user.name=Flimru fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()?;
        ensure!(
            output.status.success(),
            "Git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(())
    }

    fn fixture() -> Result<(tempfile::TempDir, PathBuf)> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?.join("main");
        fs::create_dir(&root)?;
        git(&root, &["init", "-q", "-b", "main"])?;
        for app in ["apps/one", "apps/two"] {
            let path = root.join(app);
            fs::create_dir_all(path.join("lib"))?;
            fs::write(
                path.join("pubspec.yaml"),
                "dependencies: {flutter: {sdk: flutter}}\n",
            )?;
            fs::write(path.join("lib/main.dart"), "void main() {}\n")?;
        }
        git(&root, &["add", "apps"])?;
        git(&root, &["commit", "-qm", "fixture"])?;
        Ok((temp, root))
    }

    fn group(path: &Path) -> Result<Group> {
        Group::discover(path)?.context("Expected a Git project")
    }

    #[test]
    fn fresh_groups_share_a_key_only_for_the_same_repository_and_app() -> Result<()> {
        let (_temp, root) = fixture()?;
        let (_other_temp, other) = fixture()?;
        let origin = root.join("apps/one");
        let initial = group(&origin)?;
        ensure!(initial.rows().len() == 1);
        git(
            &root,
            &["worktree", "add", "-qb", "feature/one", "../linked tree"],
        )?;
        let sibling = root.parent().context("missing parent")?.join("linked tree");
        let app = sibling.join("apps/one");
        let fresh = group(&origin)?;
        let linked = group(&app)?;
        ensure!(fresh.rows().len() == 2);
        ensure!(initial.key() == fresh.key() && fresh.key() == linked.key());
        ensure!(fresh.key() != group(&sibling.join("apps/two"))?.key());
        ensure!(fresh.key() != group(&other.join("apps/one"))?.key());
        let selected = fresh.select("feature/one")?;
        ensure!(selected.workspace == app);
        let token = fresh.selector(selected)?;
        for path in [&app, &sibling] {
            ensure!(fresh.select(path.to_str().context("path")?)?.workspace == app);
        }
        fs::write(app.join("lib/main.dart"), "// edited\n")?;
        fs::create_dir(app.join(".vscode"))?;
        fs::write(app.join(LAUNCH_PATH), r#"{"configurations":[]}"#)?;
        ensure!(group(&app)?.select(&token)?.workspace == app);
        ensure!(group(&sibling.join("apps/two"))?.select(&token).is_err());
        ensure!(linked.select("feature").is_err());
        ensure!(linked.select("one").is_err());
        fs::rename(&origin, root.join("apps/moved"))?;
        let still_linked = group(&app)?;
        ensure!(still_linked.key() == initial.key());
        ensure!(still_linked.select("main").is_err());
        ensure!(still_linked.select(&token)?.workspace == app);
        Ok(())
    }

    #[test]
    fn removed_and_recreated_checkout_invalidates_old_tokens_and_snapshots() -> Result<()> {
        let (_temp, root) = fixture()?;
        let origin = root.join("apps/one");
        git(&root, &["worktree", "add", "-qb", "topic", "../topic"])?;
        let before = group(&origin)?;
        let row = before.select("topic")?;
        let token = before.selector(row)?;
        git(&root, &["worktree", "remove", "../topic"])?;
        ensure!(before.select(&token).is_err());
        git(&root, &["worktree", "add", "-q", "../topic", "topic"])?;
        ensure!(before.select("topic").is_err());
        ensure!(before.selector(row).is_err());
        let after = group(&origin)?;
        ensure!(after.select(&token).is_err());
        let replacement = after.select("topic")?;
        let current = after.selector(replacement)?;
        ensure!(current != token);
        git(&replacement.root, &["switch", "-qc", "renamed"])?;
        ensure!(after.select(&current).is_err());
        ensure!(group(&origin)?.select(&current).is_err());
        Ok(())
    }

    #[test]
    fn ambiguous_detached_labels_need_an_exact_identity() -> Result<()> {
        let (_temp, root) = fixture()?;
        for path in ["../first", "../second"] {
            git(&root, &["worktree", "add", "-q", "--detach", path])?;
        }
        let group = group(&root.join("apps/one"))?;
        let rows: Vec<_> = group.rows().iter().filter(|row| row.root != root).collect();
        ensure!(rows.len() == 2 && rows[0].name == rows[1].name);
        ensure!(group.select(&rows[0].name).is_err());
        for row in rows {
            ensure!(group.select(&group.selector(row)?)?.root == row.root);
        }
        Ok(())
    }

    #[test]
    fn explicit_launch_paths_map_to_the_same_relative_file_only() -> Result<()> {
        let (_temp, root) = fixture()?;
        git(&root, &["worktree", "add", "-qb", "topic", "../topic"])?;
        let origin = root.join("apps/one");
        let sibling = root
            .parent()
            .context("missing parent")?
            .join("topic/apps/one");
        let relative = Path::new("other.json");
        fs::write(origin.join(relative), r#"{"configurations":[]}"#)?;
        let discover =
            || Group::discover_with_launch(&origin, relative, true)?.context("missing project");
        ensure!(discover()?.select("topic").is_err());
        fs::write(sibling.join(relative), r#"{"configurations":[]}"#)?;
        let explicit = discover()?;
        ensure!(explicit.key() == group(&origin)?.key());
        let (row, identity) = explicit.select_validated("topic")?;
        ensure!(row.launch == sibling.join(relative));
        identity.verify(&row.root)?;
        let external = root.join("external.json");
        fs::write(&external, r#"{"configurations":[]}"#)?;
        let outside =
            Group::discover_with_launch(&origin, &external, true)?.context("missing project")?;
        ensure!(outside.select("topic").is_err());
        Ok(())
    }

    #[test]
    fn no_silent_fallback_for_bad_git_markers_or_redirected_apps() -> Result<()> {
        let (_temp, root) = fixture()?;
        let parent = root.parent().context("missing parent")?;
        ensure!(Group::discover(parent)?.is_none());
        git(&root, &["worktree", "add", "-qb", "nested", "../nested"])?;
        let origin = root.join("apps/one");
        let sibling = parent.join("nested/apps/one");
        fs::write(sibling.join(".git"), "gitdir: absent\n")?;
        ensure!(Group::discover(&sibling).is_err());
        ensure!(group(&origin)?.select("nested").is_err());
        fs::rename(&sibling, parent.join("saved"))?;
        symlink("two", &sibling)?;
        ensure!(group(&origin)?.select("nested").is_err());
        Ok(())
    }
}
