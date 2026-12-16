//! Git metadata and launch configuration resolution for linked worktrees.

use std::{
    collections::HashSet,
    ffi::OsString,
    fs,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use crate::project;
use anyhow::{Context, Result, bail, ensure};

const MAX_GIT_OUTPUT: u64 = 1024 * 1024;
const GIT_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Clone, Debug)]
pub struct Project {
    pub origin: PathBuf,
    pub common_dir: PathBuf,
    pub workspace_relative: PathBuf,
    launch: PathBuf,
    launch_relative: Option<PathBuf>,
    explicit: bool,
}

#[derive(Clone, Debug)]
pub struct Checkout {
    pub root: PathBuf,
    pub workspace: PathBuf,
    pub launch: PathBuf,
    pub name: String,
    pub unavailable: Option<&'static str>,
}

impl Checkout {
    /// Validate the files that actually supplied a sibling's catalog. Also
    /// run this immediately before spawning: symlinks may have been replaced
    /// since the picker prepared the checkout.
    pub fn validate_paths(&self, builtin: bool) -> Result<()> {
        let inside = |path: &Path| -> Result<()> {
            let resolved = path
                .canonicalize()
                .context("A Flutter project path is missing. Refresh worktrees.")?;
            ensure!(
                resolved.starts_with(&self.root),
                "A Flutter project path resolves outside this worktree. Refresh worktrees."
            );
            ensure!(
                resolved.to_str().is_some(),
                "Use UTF-8 paths for this Flutter workspace."
            );
            Ok(())
        };
        inside(&self.workspace)?;
        if !builtin {
            ensure!(
                self.launch.is_file(),
                "The launch file is missing. Refresh worktrees."
            );
            return inside(&self.launch);
        }
        ensure!(
            self.launch == self.workspace.join(project::LAUNCH_PATH)
                && project::launch_missing(&self.workspace),
            "The launch file changed. Reload this worktree's configurations before running."
        );
        let directory = self.workspace.join(".vscode");
        if directory.is_dir() {
            inside(&directory)?;
        }
        inside(&self.workspace.join("pubspec.yaml"))?;
        let main = self.workspace.join("lib/main.dart");
        if fs::symlink_metadata(&main).is_ok() {
            inside(&main)?;
        }
        ensure!(
            project::has_flutter_pubspec(&self.workspace),
            "No Flutter project in this worktree."
        );
        Ok(())
    }
}

/// Captured after Git verifies membership. File identities let the launcher
/// detect replacement without waiting for a subprocess on the input thread.
#[derive(Debug, PartialEq, Eq)]
pub struct CheckoutIdentity {
    root: PathBuf,
    registration: PathBuf,
    root_stamp: FileStamp,
    marker_stamp: FileStamp,
    registration_stamp: FileStamp,
    head_stamp: FileStamp,
}

#[derive(Debug, PartialEq, Eq)]
struct FileStamp {
    kind: fs::FileType,
    created: Option<std::time::SystemTime>,
    contents: Option<(u64, std::time::SystemTime)>,
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
}

impl FileStamp {
    fn read(path: &Path) -> Result<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;

        let metadata = fs::symlink_metadata(path)?;
        ensure!(
            metadata.is_dir() || metadata.is_file(),
            "Git checkout metadata must be a file or directory"
        );
        Ok(Self {
            kind: metadata.file_type(),
            created: metadata.created().ok(),
            contents: if metadata.is_file() {
                Some((metadata.len(), metadata.modified()?))
            } else {
                None
            },
            #[cfg(unix)]
            device: metadata.dev(),
            #[cfg(unix)]
            inode: metadata.ino(),
        })
    }
}

impl CheckoutIdentity {
    fn capture(root: &Path, registration: &Path) -> Result<Self> {
        Ok(Self {
            root: root.to_owned(),
            registration: registration.to_owned(),
            root_stamp: FileStamp::read(root)?,
            marker_stamp: FileStamp::read(&root.join(".git"))?,
            registration_stamp: FileStamp::read(registration)?,
            head_stamp: FileStamp::read(&registration.join("HEAD"))?,
        })
    }

    pub fn verify(&self, root: &Path) -> Result<()> {
        let changed =
            "The Git checkout moved or was replaced. Refresh worktrees and select it again.";
        ensure!(root == self.root, "{changed}");
        let observed = Self::capture(root, &self.registration).context(changed)?;
        ensure!(*self == observed, "{changed}");
        Ok(())
    }
}

#[derive(Debug)]
struct GitCheckout {
    path: PathBuf,
    head: Option<String>,
    branch: Option<String>,
    bare: bool,
    prunable: bool,
}

impl Project {
    pub fn detect(workspace: &Path, launch: &Path) -> Result<Self> {
        Self::detect_with_launch(workspace, launch, false)
    }

    pub fn detect_with_launch(workspace: &Path, launch: &Path, explicit: bool) -> Result<Self> {
        let supplied_workspace = workspace;
        let workspace = workspace
            .canonicalize()
            .context("Flutter workspace is missing")?;
        let origin = git_path(&workspace, &["rev-parse", "--show-toplevel"])?;
        let common_dir = common_dir(&workspace)?;
        let workspace_relative = workspace
            .strip_prefix(&origin)
            .context("Flutter workspace is outside the Git checkout")?
            .to_owned();
        let launch_relative = launch
            .strip_prefix(&workspace)
            .or_else(|_| launch.strip_prefix(supplied_workspace))
            .ok()
            .filter(|relative| {
                relative
                    .components()
                    .all(|part| matches!(part, std::path::Component::Normal(_)))
            })
            .map(Path::to_owned)
            .or_else(|| {
                launch
                    .canonicalize()
                    .ok()?
                    .strip_prefix(&workspace)
                    .ok()
                    .map(Path::to_owned)
            });
        Ok(Self {
            origin,
            common_dir,
            workspace_relative,
            launch: launch.to_owned(),
            launch_relative,
            explicit,
        })
    }

    pub fn checkouts(&self, from: &Path) -> Result<Vec<Checkout>> {
        ensure!(
            common_dir(from)? == self.common_dir,
            "This checkout is no longer part of the project's Git repository"
        );
        let output = git(from, &["worktree", "list", "--porcelain", "-z"])?;
        let mut seen = HashSet::new();
        let mut checkouts = Vec::new();
        for info in parse_worktrees(&output)? {
            if info.bare {
                continue;
            }
            let canonical = info.path.canonicalize();
            let root = canonical.as_ref().unwrap_or(&info.path).clone();
            if !seen.insert(root.clone()) {
                continue;
            }
            let workspace = if self.workspace_relative.as_os_str().is_empty() {
                root.clone()
            } else {
                root.join(&self.workspace_relative)
            };
            let launch = if root == self.origin {
                self.launch.clone()
            } else {
                self.launch_relative
                    .as_ref()
                    .map_or_else(|| self.launch.clone(), |relative| workspace.join(relative))
            };
            let mut checkout = Checkout {
                root,
                workspace,
                launch,
                name: info.branch.unwrap_or_else(|| {
                    info.head.map_or_else(
                        || "No commits".into(),
                        |head| format!("Detached · {}", head.chars().take(7).collect::<String>()),
                    )
                }),
                unavailable: None,
            };
            checkout.unavailable = if info.prunable || canonical.is_err() {
                Some("Checkout is missing or no longer linked")
            } else if checkout.root == self.origin {
                None
            } else if self.launch_relative.is_none() {
                Some("The launch file is outside the original Flutter workspace")
            } else if checkout.workspace.to_str().is_none() || checkout.launch.to_str().is_none() {
                Some("Use a UTF-8 path for this Flutter workspace")
            } else if !checkout.workspace.is_dir() {
                Some("Flutter workspace directory is missing")
            } else if checkout.launch.is_file() {
                None
            } else if fs::symlink_metadata(&checkout.launch).is_ok() {
                Some("The launch path must resolve to a readable file")
            } else if self.explicit || !checkout.workspace.join("pubspec.yaml").is_file() {
                Some("No launch file in this checkout")
            } else if checkout.validate_paths(true).is_err() {
                Some("Use a Flutter project and entry point inside this worktree")
            } else {
                None
            };
            checkouts.push(checkout);
        }
        Ok(checkouts)
    }

    /// Re-read the destination's Git identity before using any of its files.
    pub fn validate(&self, checkout: &Checkout) -> Result<CheckoutIdentity> {
        if let Some(reason) = checkout.unavailable {
            bail!("{reason}");
        }
        let registration = git_path(&checkout.root, &["rev-parse", "--absolute-git-dir"])?;
        let identity = CheckoutIdentity::capture(&checkout.root, &registration)?;
        ensure!(
            git_path(&checkout.root, &["rev-parse", "--show-toplevel"])? == checkout.root
                && common_dir(&checkout.root)? == self.common_dir,
            "Checkout moved or no longer belongs to this repository. Refresh worktrees."
        );
        ensure!(
            self.checkouts(&checkout.root)?.iter().any(|row| {
                row.root == checkout.root
                    && row.name == checkout.name
                    && row.workspace == checkout.workspace
                    && row.launch == checkout.launch
                    && row.unavailable.is_none()
            }),
            "Worktree changed since it was listed. Refresh worktrees."
        );
        if checkout.root != self.origin {
            checkout.validate_paths(!self.explicit && !checkout.launch.is_file())?;
        }
        identity.verify(&checkout.root)?;
        Ok(identity)
    }
}

fn common_dir(from: &Path) -> Result<PathBuf> {
    git_path(
        from,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
}

fn git_path(from: &Path, args: &[&str]) -> Result<PathBuf> {
    let output = git(from, args)?;
    let path = path_from_bytes(
        output
            .strip_suffix(b"\n")
            .context("Git did not return a path")?,
    )?;
    let path = if path.is_absolute() {
        path
    } else {
        from.join(path)
    };
    path.canonicalize()
        .context("Git returned an inaccessible path")
}

fn parse_worktrees(output: &[u8]) -> Result<Vec<GitCheckout>> {
    let mut current = None;
    let mut checkouts = Vec::new();
    for field in output.split(|&byte| byte == 0) {
        if field.is_empty() {
            if let Some(entry) = current.take() {
                checkouts.push(entry);
            }
        } else if let Some(path) = field.strip_prefix(b"worktree ") {
            ensure!(
                current.is_none(),
                "Git returned an incomplete worktree entry"
            );
            let path = path_from_bytes(path)?;
            ensure!(
                path.is_absolute(),
                "Git returned a non-absolute worktree path"
            );
            current = Some(GitCheckout {
                path,
                head: None,
                branch: None,
                bare: false,
                prunable: false,
            });
        } else if let Some(entry) = current.as_mut() {
            if let Some(branch) = field.strip_prefix(b"branch refs/heads/") {
                entry.branch = Some(String::from_utf8_lossy(branch).into_owned());
            } else if let Some(head) = field.strip_prefix(b"HEAD ") {
                entry.head = Some(String::from_utf8_lossy(head).into_owned());
            } else if field == b"bare" {
                entry.bare = true;
            } else if field == b"prunable" || field.starts_with(b"prunable ") {
                entry.prunable = true;
            }
        }
    }
    Ok(checkouts)
}

fn path_from_bytes(bytes: &[u8]) -> Result<PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        Ok(PathBuf::from(OsString::from_vec(bytes.to_vec())))
    }
    #[cfg(not(unix))]
    {
        Ok(PathBuf::from(OsString::from(String::from_utf8(
            bytes.to_vec(),
        )?)))
    }
}

fn git(from: &Path, args: &[&str]) -> Result<Vec<u8>> {
    // A file avoids holding the child on a full pipe. Keep both its size and
    // the lifetime of each Git process bounded so the picker can close promptly.
    let mut output = tempfile::tempfile().context("Could not capture Git output")?;
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(from)
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_COMMON_DIR")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(output.try_clone()?);
    let mut child = command.spawn().context("Could not start Git")?;
    let deadline = Instant::now() + GIT_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) if Instant::now() < deadline => match output.metadata() {
                Ok(metadata) if metadata.len() <= MAX_GIT_OUTPUT => {
                    thread::sleep(Duration::from_millis(10));
                }
                Ok(_) => break Err(anyhow::anyhow!("Git output exceeded the size limit")),
                Err(error) => break Err(error.into()),
            },
            Ok(None) => break Err(anyhow::anyhow!("Git did not respond in time")),
            Err(error) => break Err(error.into()),
        }
    };
    if status.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    ensure!(status?.success(), "Git {} failed", args.join(" "));
    output.seek(SeekFrom::Start(0))?;
    let mut bytes = Vec::new();
    output.take(MAX_GIT_OUTPUT + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_GIT_OUTPUT,
        "Git output exceeded the size limit"
    );
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use std::fs;

    fn git_fixture(root: &Path, args: &[&str]) {
        let output = Command::new("git")
            .arg("-C")
            .arg(root)
            .args([
                "-c",
                "user.name=Flimru test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn discovers_linked_and_detached_checkouts_with_a_nested_flutter_workspace() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("repo");
        let sibling = folder.path().join("linked checkout");
        let workspace = root.join("apps/mobile");
        fs::create_dir_all(workspace.join(".vscode")).unwrap();
        let launch = workspace.join(".vscode/launch.json");
        fs::write(&launch, r#"{"configurations":[]}"#).unwrap();
        git_fixture(&root, &["init", "-q", "-b", "main"]);
        git_fixture(&root, &["add", "."]);
        git_fixture(&root, &["commit", "-qm", "fixture"]);
        git_fixture(
            &root,
            &[
                "worktree",
                "add",
                "-q",
                "--detach",
                sibling.to_str().unwrap(),
            ],
        );

        let project = Project::detect(&workspace, &launch.canonicalize().unwrap()).unwrap();
        assert_eq!(project.workspace_relative, Path::new("apps/mobile"));
        let rows = project.checkouts(&workspace).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].name, "main");
        assert!(rows[1].name.starts_with("Detached · "));
        assert_eq!(
            rows[1].workspace,
            sibling.canonicalize().unwrap().join("apps/mobile")
        );
        assert_eq!(rows[1].unavailable, None);
        project.validate(&rows[1]).unwrap();

        #[cfg(unix)]
        {
            let alias = folder.path().join("repo-alias");
            std::os::unix::fs::symlink(&root, &alias).unwrap();
            let aliased_launch = alias.join("apps/mobile/.vscode/launch.json");
            let aliased = Project::detect(&workspace, &aliased_launch)
                .unwrap()
                .checkouts(&workspace)
                .unwrap();
            assert_eq!(aliased[0].launch, aliased_launch);
            assert_eq!(aliased[1].launch, rows[1].launch);
            assert_eq!(aliased[1].unavailable, None);
        }

        fs::remove_file(&rows[1].launch).unwrap();
        let missing = project.checkouts(&workspace).unwrap();
        assert_eq!(
            missing[1].unavailable,
            Some("No launch file in this checkout")
        );
    }

    #[cfg(unix)]
    #[test]
    fn linked_apps_can_use_builtins_but_not_explicit_missing_paths_or_other_checkouts() -> Result<()>
    {
        use std::os::unix::fs::symlink;
        let folder = tempfile::tempdir()?;
        let root = folder.path().canonicalize()?.join("repo");
        let sibling = root.with_file_name("linked");
        let workspace = root.join("apps/mobile");
        fs::create_dir_all(workspace.join("lib"))?;
        fs::write(
            workspace.join("pubspec.yaml"),
            "dependencies: {flutter: {sdk: flutter}}",
        )?;
        fs::write(workspace.join("lib/main.dart"), "")?;
        git_fixture(&root, &["init", "-q", "-b", "main"]);
        git_fixture(&root, &["add", "."]);
        git_fixture(&root, &["commit", "-qm", "fixture"]);
        git_fixture(
            &root,
            &[
                "worktree",
                "add",
                "-q",
                "--detach",
                sibling.to_str().unwrap(),
            ],
        );

        let launch = workspace.join(project::LAUNCH_PATH);
        let project = Project::detect(&workspace, &launch)?;
        let rows = project.checkouts(&workspace)?;
        let linked = &rows[1];
        assert_eq!(linked.unavailable, None);
        let identity = project.validate(linked)?;
        let builtins = project::load(&linked.launch, &linked.workspace, false)?;
        assert!(project::is_builtin(&builtins));
        assert_eq!(builtins.configurations[0].cwd, linked.workspace);
        assert!(!linked.workspace.join(".vscode").exists());
        fs::create_dir(workspace.join(".vscode"))?;
        fs::write(&launch, r#"{"configurations":[]}"#)?;
        let explicit = Project::detect_with_launch(&workspace, &launch, true)?;
        assert!(explicit.checkouts(&workspace)?[1].unavailable.is_some());
        assert_eq!(project.checkouts(&workspace)?[1].unavailable, None);

        // A checkout identity can remain valid while project symlinks change.
        for path in ["lib/main.dart", "pubspec.yaml"] {
            let local = linked.workspace.join(path);
            fs::remove_file(&local)?;
            symlink(workspace.join(path), &local)?;
            identity.verify(&linked.root)?;
            assert!(linked.validate_paths(true).is_err());
            assert!(project.checkouts(&workspace)?[1].unavailable.is_some());
            fs::remove_file(&local)?;
            fs::copy(workspace.join(path), &local)?;
        }
        let directory = linked.workspace.join(".vscode");
        symlink(workspace.join(".vscode"), &directory)?;
        assert!(project.validate(linked).is_err());
        fs::remove_file(&directory)?;
        fs::create_dir(&directory)?;
        fs::write(&linked.launch, r#"{"configurations":[{"name":"Staging"}]}"#)?;
        assert!(linked.validate_paths(true).is_err());
        project.validate(linked)?;
        let updated = project::load(&linked.launch, &linked.workspace, false)?;
        assert_eq!(updated.entries[0].name, "Staging");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn porcelain_keeps_non_utf8_and_delimiters_in_paths() {
        use std::os::unix::ffi::OsStrExt;
        let rows = parse_worktrees(
            b"worktree /tmp/tree\nwith space\xff\0HEAD 1234567\0branch refs/heads/topic/test\0locked user label\0\0",
        )
        .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].path.as_os_str().as_bytes(),
            b"/tmp/tree\nwith space\xff"
        );
        assert_eq!(rows[0].branch.as_deref(), Some("topic/test"));
    }
}
