//! One read-only project resolver for the launcher, CLI and MCP.
use std::{
    fs, io,
    path::{Component, Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use yaml_rust2::{
    YamlLoader,
    parser::{Event, Parser},
};

use crate::{
    config::{LaunchConfig, LaunchFile, LaunchSource, SourceEntry},
    config_reload::{self, ReloadError},
};

pub const LAUNCH_PATH: &str = ".vscode/launch.json";
const MAIN: &str = "lib/main.dart";
const MODES: [(&str, &str); 3] = [
    ("Debug", "debug"),
    ("Profile", "profile"),
    ("Release", "release"),
];

/// Respect the closest workspace, even if its launch file is broken. A nested
/// repository (including a linked worktree's .git file) ends the search.
pub fn discover(start: &Path) -> Result<PathBuf> {
    let directory = fs::canonicalize(start).context("Project directory not found")?;
    ensure!(directory.is_dir(), "PROJECT must be a directory");
    for workspace in directory.ancestors() {
        if !launch_missing(workspace) || has_flutter_pubspec(workspace) {
            return Ok(workspace.to_owned());
        }
        if !absent(&workspace.join(".git")) {
            break;
        }
    }
    bail!(
        "No .vscode/launch.json or Flutter project found in {} or its parents within this checkout. Pass PROJECT or --launch <path>.",
        directory.display()
    )
}

fn absent(path: &Path) -> bool {
    matches!(fs::symlink_metadata(path), Err(error) if error.kind() == io::ErrorKind::NotFound)
}

/// A dangling symlink or an inaccessible path is a configuration problem, not
/// permission to ignore the user's launch file.
pub fn launch_missing(workspace: &Path) -> bool {
    let directory = workspace.join(".vscode");
    absent(&workspace.join(LAUNCH_PATH)) && (absent(&directory) || directory.is_dir())
}

/// Load an explicit file strictly. Only the absent conventional path can be
/// replaced in memory. An invalid existing file always reports its own error.
pub fn load(path: &Path, workspace: &Path, explicit: bool) -> Result<LaunchFile, ReloadError> {
    config_reload::load_project(path, workspace, explicit)
}

pub fn is_builtin(launch: &LaunchFile) -> bool {
    launch.source == LaunchSource::Builtin
}

pub fn has_flutter_pubspec(workspace: &Path) -> bool {
    config_reload::read_pubspec(workspace).is_some_and(|bytes| flutter_dependency(&bytes))
}

fn flutter_dependency(bytes: &[u8]) -> bool {
    manifest(bytes)
        .is_some_and(|spec| spec["dependencies"]["flutter"]["sdk"].as_str() == Some("flutter"))
}

pub(crate) fn is_module(workspace: &Path) -> bool {
    config_reload::read_pubspec(workspace)
        .and_then(|bytes| manifest(&bytes))
        .is_some_and(|spec| !spec["flutter"]["module"].is_badvalue())
}

fn manifest(bytes: &[u8]) -> Option<yaml_rust2::Yaml> {
    let Ok(raw) = std::str::from_utf8(bytes) else {
        return None;
    };
    // Bound nesting before building a YAML tree. The loader recursively clones
    // aliases, which can otherwise expand even a small manifest dramatically.
    let mut parser = Parser::new_from_str(raw);
    let mut depth = 0;
    loop {
        match parser.next_token() {
            Ok((Event::StreamEnd, _)) => break,
            Ok((Event::MappingStart(..) | Event::SequenceStart(..), _)) => {
                depth += 1;
                if depth > 64 {
                    return None;
                }
            }
            Ok((Event::MappingEnd | Event::SequenceEnd, _)) => depth -= 1,
            Ok((Event::Alias(_), _)) | Err(_) => return None,
            _ => {}
        }
    }
    let mut documents = YamlLoader::load_from_str(raw).ok()?;
    if documents.len() == 1 {
        documents.pop()
    } else {
        None
    }
}

fn workspace_file(workspace: &Path, entry: &Path) -> bool {
    let Ok(path) = fs::canonicalize(workspace.join(entry)) else {
        return false;
    };
    path.is_file() && fs::canonicalize(workspace).is_ok_and(|root| path.starts_with(root))
}

pub(crate) fn has_main(workspace: &Path) -> bool {
    workspace_file(workspace, Path::new(MAIN))
}

pub(crate) fn builtins(
    workspace: &Path,
    pubspec: &[u8],
    main: bool,
) -> Result<LaunchFile, ReloadError> {
    if !flutter_dependency(pubspec) {
        return Err(ReloadError::MissingProject);
    }
    let configs = MODES
        .into_iter()
        .filter(|_| main)
        .map(|(name, mode)| configuration(workspace, name.to_owned(), MAIN, mode, None))
        .collect();
    Ok(catalog(workspace, LaunchSource::Builtin, configs))
}

/// A one-run app launch. Construct argv fields directly: no shell, VS Code
/// substitutions, arbitrary tool arguments, or implicit test command.
pub fn custom(
    workspace: &Path,
    entry: &str,
    mode: &str,
    flavor: Option<&str>,
) -> Result<LaunchFile> {
    ensure!(
        MODES.iter().any(|(_, value)| *value == mode),
        "Choose debug, profile or release mode."
    );
    let path = Path::new(entry);
    ensure!(
        !entry.chars().any(char::is_control)
            && !entry.contains('\\')
            && path
                .extension()
                .is_some_and(|extension| extension == "dart")
            && path
                .components()
                .all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
            && workspace_file(workspace, path),
        "Choose an existing workspace-relative .dart entry point inside this project."
    );
    let normalized: PathBuf = path
        .components()
        .filter(|c| matches!(c, Component::Normal(_)))
        .collect();
    let entry = normalized.to_str().context("Entry point must be UTF-8")?;
    ensure!(
        !entry.starts_with('-'),
        "An entry point cannot start with a dash."
    );
    let mut name = format!("Custom · {entry} · {mode}");
    if let Some(value) = flavor {
        ensure!(
            value.starts_with(|c: char| c.is_ascii_alphanumeric())
                && value
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')),
            "Flavor must start with a letter or digit and use only letters, digits, dots, underscores or dashes."
        );
        name.push_str(" · ");
        name.push_str(value);
    }
    let config = configuration(workspace, name, entry, mode, flavor);
    ensure!(
        !config.is_test(),
        "Choose an app entry point. Use a launch configuration for tests."
    );
    Ok(catalog(workspace, LaunchSource::Custom, vec![config]))
}

fn configuration(
    workspace: &Path,
    name: String,
    entry: &str,
    mode: &str,
    flavor: Option<&str>,
) -> LaunchConfig {
    LaunchConfig {
        name,
        cwd: workspace.to_owned(),
        program: Some(entry.into()),
        args: flavor.map_or_else(Vec::new, |value| vec!["--flavor".into(), value.into()]),
        tool_args: Vec::new(),
        env: Default::default(),
        flutter_mode: Some(mode.into()),
        device_id: None,
        pre_launch_task: None,
        run_tests_on_device: false,
    }
}

fn catalog(
    workspace: &Path,
    source: LaunchSource,
    configurations: Vec<LaunchConfig>,
) -> LaunchFile {
    let entries = configurations
        .iter()
        .enumerate()
        .map(|(index, config)| SourceEntry {
            source_index: index,
            name: config.name.clone(),
            configuration: Some(index),
            diagnostics: Vec::new(),
            warnings: Vec::new(),
        })
        .collect();
    LaunchFile {
        source,
        path: workspace.join(LAUNCH_PATH),
        workspace: workspace.to_owned(),
        configurations,
        entries,
        warnings: Vec::new(),
        file_warnings: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{availability, device::parse_devices, tool::FlutterTool};

    fn fixture() -> Result<tempfile::TempDir> {
        let project = tempfile::tempdir()?;
        let root = project.path();
        fs::create_dir(root.join("lib"))?;
        fs::write(
            root.join("pubspec.yaml"),
            "name: example\ndependencies:\n  flutter:\n    sdk: flutter\n",
        )?;
        fs::write(root.join(MAIN), "void main() {}")?;
        Ok(project)
    }

    #[test]
    fn nearest_workspace_wins_and_nested_git_roots_stop_ascent() -> Result<()> {
        let outer = fixture()?;
        let root = fs::canonicalize(outer.path())?;
        fs::create_dir(root.join(".vscode"))?;
        fs::write(root.join(LAUNCH_PATH), r#"{"configurations":[]}"#)?;
        let inner = root.join("apps/mobile");
        let nested = inner.join("lib/src");
        fs::create_dir_all(&nested)?;
        assert_eq!(discover(&nested)?, root);
        fs::write(
            inner.join("pubspec.yaml"),
            "dependencies: {flutter: {sdk: flutter}}",
        )?;
        fs::write(inner.join(MAIN), "")?;
        assert_eq!(discover(&nested)?, inner);
        fs::write(inner.join(".git"), "gitdir: ../linked")?;
        fs::remove_file(inner.join("pubspec.yaml"))?;
        assert!(discover(&nested).is_err());
        fs::create_dir(inner.join(".vscode"))?;
        fs::write(inner.join(LAUNCH_PATH), "{bad-json")?;
        assert_eq!(discover(&nested)?, inner);
        assert_eq!(
            load(&inner.join(LAUNCH_PATH), &inner, false),
            Err(ReloadError::InvalidConfiguration)
        );
        Ok(())
    }

    #[test]
    fn plain_dart_and_false_positive_yaml_are_not_flutter_projects() -> Result<()> {
        let fixture = fixture()?;
        let root = fixture.path();
        fs::create_dir(root.join(".git"))?;
        for manifest in [
            "name: dart_app\n",
            "name: dart_app\n# dependencies: {flutter: {sdk: flutter}}",
            "dependencies: {other: {sdk: flutter}}",
            "dev_dependencies: {flutter: {sdk: flutter}}",
            "dependencies: {flutter: {sdk: flutter}",
            "dependencies: {flutter: {sdk: flutter}}\n---\nname: duplicate",
            "dependencies: {flutter: {sdk: flutter}}\nother: &one [a, b]\nexpanded: [*one, *one]",
        ] {
            fs::write(root.join("pubspec.yaml"), manifest)?;
            assert!(!has_flutter_pubspec(root));
            assert!(discover(root).is_err());
            assert_eq!(
                load(&root.join(LAUNCH_PATH), root, false),
                Err(ReloadError::MissingProject)
            );
        }
        Ok(())
    }

    #[test]
    fn defaults_use_normal_planner_and_are_read_only() -> Result<()> {
        let project = fixture()?;
        let root = project.path();
        let launch = load(&root.join(LAUNCH_PATH), root, false)?;
        assert!(is_builtin(&launch));
        assert_eq!(launch.entries.len(), 3);
        let tool = FlutterTool {
            executable: "fvm".into(),
            prefix: vec!["flutter".into()],
            workspace: root.into(),
        };
        let devices = parse_devices(
            br#"[
          {"id":"sim","name":"iOS Simulator","targetPlatform":"ios","emulator":true},
          {"id":"phone","name":"iPhone","targetPlatform":"ios","emulator":false},
          {"id":"droid","name":"Android","targetPlatform":"android-arm64","emulator":true}
        ]"#,
        )
        .map_err(anyhow::Error::msg)?;
        for (index, (name, mode)) in MODES.into_iter().enumerate() {
            let entry = &launch.entries[index];
            assert_eq!(entry.source_index, index);
            assert_eq!(entry.name, name);
            let sim = availability::assess(&launch, entry, &tool, &[&devices[0]], false);
            assert_eq!(sim.runnable(), mode == "debug");
            if mode != "debug" {
                assert_eq!(sim.reasons[0].code, "mode");
            }
            let physical =
                availability::assess(&launch, entry, &tool, &[&devices[1], &devices[2]], false);
            assert!(physical.runnable());
            assert_eq!(physical.plans.len(), 2);
            assert_eq!(
                physical.plans[0].args,
                [
                    "flutter",
                    "run",
                    "--device-id",
                    "phone",
                    &format!("--{mode}"),
                    "--target",
                    MAIN
                ]
            );
            assert_eq!(physical.plans[0].cwd, root);
        }
        assert!(!root.join(".vscode").exists());
        Ok(())
    }

    #[test]
    fn existing_or_explicit_paths_always_use_file_diagnostics() -> Result<()> {
        let project = fixture()?;
        let root = project.path();
        let launch = root.join(LAUNCH_PATH);
        assert_eq!(load(&launch, root, true), Err(ReloadError::Missing));
        assert_eq!(
            load(&root.join("alternative.json"), root, false),
            Err(ReloadError::Missing)
        );
        fs::create_dir(root.join(".vscode"))?;
        fs::create_dir(&launch)?;
        assert_eq!(load(&launch, root, false), Err(ReloadError::NotRegularFile));
        fs::remove_dir(&launch)?;
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("missing.json", &launch)?;
            assert!(!launch_missing(root));
            assert_eq!(load(&launch, root, false), Err(ReloadError::Missing));
            fs::remove_file(&launch)?;
        }
        fs::write(&launch, [0xff])?;
        assert_eq!(load(&launch, root, false), Err(ReloadError::InvalidUtf8));
        fs::write(&launch, r#"{"configurations":[{},{"type":"unknown"}]}"#)?;
        let from_file = load(&launch, root, false)?;
        assert!(!is_builtin(&from_file));
        assert_eq!(from_file.entries.len(), 2);
        assert!(!from_file.entries[1].diagnostics.is_empty());
        Ok(())
    }

    #[test]
    fn custom_only_app_supplies_no_guessed_targets() -> Result<()> {
        let project = fixture()?;
        let root = project.path();
        fs::rename(root.join(MAIN), root.join("lib/entry point.dart"))?;
        let launch = load(&root.join(LAUNCH_PATH), root, false)?;
        assert!(is_builtin(&launch) && launch.entries.is_empty());
        let custom = custom(root, "lib/entry point.dart", "profile", Some("staging-1"))?;
        assert_eq!(custom.source, LaunchSource::Custom);
        assert_eq!(
            custom.configurations[0].flutter_args("phone")?,
            [
                "run",
                "--device-id",
                "phone",
                "--profile",
                "--target",
                "lib/entry point.dart",
                "--flavor",
                "staging-1",
            ]
        );
        assert!(!root.join(".vscode").exists());
        Ok(())
    }

    #[test]
    fn custom_requires_an_app_entry_inside_the_workspace_and_literal_mode_and_flavor() -> Result<()>
    {
        let project = fixture()?;
        let root = project.path();
        fs::write(root.join("lib/app_test.dart"), "")?;
        fs::write(root.join("--release.dart"), "")?;
        for entry in [
            "",
            "lib/app_test.dart",
            "--release.dart",
            "./--release.dart",
            "././--release.dart",
            "lib/../lib/main.dart",
            "lib/missing.dart",
            "pubspec.yaml",
            &root.join(MAIN).to_string_lossy(),
        ] {
            assert!(custom(root, entry, "debug", None).is_err(), "{entry}");
        }
        for mode in ["--release", "profile --verbose", ""] {
            assert!(custom(root, MAIN, mode, None).is_err());
        }
        for flavor in [
            "--release",
            "a --verbose",
            "",
            "dev\n",
            "../other",
            "abc;exit",
        ] {
            assert!(custom(root, MAIN, "debug", Some(flavor)).is_err());
        }
        #[cfg(unix)]
        {
            let outside = fixture()?;
            std::os::unix::fs::symlink(outside.path().join(MAIN), root.join("lib/link.dart"))?;
            assert!(custom(root, "lib/link.dart", "debug", None).is_err());
        }
        Ok(())
    }
}
