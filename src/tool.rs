use crate::{batch_commands::HotCapabilities, config::LaunchConfig};
use anyhow::{Context, Result, bail};
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Clone, Debug)]
pub struct FlutterTool {
    pub executable: PathBuf,
    pub prefix: Vec<String>,
    pub workspace: PathBuf,
}

#[derive(Clone, Debug)]
pub struct RunCommand {
    pub executable: PathBuf,
    pub tasks: crate::tasks::Tasks,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: std::collections::BTreeMap<String, String>,
    pub capture_vm_service: bool,
    pub hot_capabilities: HotCapabilities,
}

const IPAD_RUNNER_SCRIPT: &str = "scripts/run_mac_designed_for_ipad.sh";

fn on_path(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|dir| dir.join(name))
            .find(|path| is_executable(path))
            .and_then(|path| std::fs::canonicalize(path).ok())
    })
}

fn is_executable(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        true
    }
}

impl FlutterTool {
    pub fn resolve(workspace: &Path, explicit: Option<&Path>, fvm: bool) -> Result<Self> {
        let (executable, prefix) = if let Some(path) = explicit {
            let resolved = if path.components().count() == 1 && !path.is_absolute() {
                on_path(path.to_string_lossy().as_ref())
                    .context("Flutter executable not found in PATH")?
            } else {
                std::fs::canonicalize(path)
                    .with_context(|| format!("Flutter executable not found: {}", path.display()))?
            };
            (resolved, vec![])
        } else if fvm
            || workspace.join(".fvmrc").is_file()
            || workspace.join(".fvm/fvm_config.json").is_file()
        {
            // FVM is resolved from the workspace, so a nested launch cwd uses the same SDK.
            let sdk = workspace.join(".fvm/flutter_sdk/bin/flutter");
            if sdk.is_file() {
                (std::fs::canonicalize(sdk)?, vec![])
            } else {
                (on_path("fvm").context("This project uses FVM, but fvm is not in PATH. Install FVM or pass --flutter /path/to/flutter.")?, vec!["flutter".into()])
            }
        } else {
            (
                on_path("flutter").context(
                    "flutter is not in PATH. Install Flutter or pass --flutter /path/to/flutter.",
                )?,
                vec![],
            )
        };
        if !is_executable(&executable) {
            bail!("Flutter tool is not executable: {}", executable.display());
        }
        Ok(Self {
            executable,
            prefix,
            workspace: workspace.to_path_buf(),
        })
    }

    pub fn command(&self) -> Command {
        let mut command = Command::new(&self.executable);
        command.args(&self.prefix).current_dir(&self.workspace);
        command
    }

    pub fn plan(
        &self,
        config: &LaunchConfig,
        device: &str,
        ipad_runner: bool,
    ) -> Result<RunCommand> {
        let tasks = self.pre_launch_tasks(config)?;
        self.plan_with_tasks(config, device, ipad_runner, tasks)
    }

    pub fn pre_launch_tasks(&self, config: &LaunchConfig) -> Result<crate::tasks::Tasks> {
        config
            .pre_launch_task
            .as_deref()
            .map(|label| crate::tasks::Tasks::load(&self.workspace, label))
            .transpose()
            .map(Option::unwrap_or_default)
            .context("Cannot resolve preLaunchTask")
    }

    pub(crate) fn plan_with_tasks(
        &self,
        config: &LaunchConfig,
        device: &str,
        ipad_runner: bool,
        tasks: crate::tasks::Tasks,
    ) -> Result<RunCommand> {
        if !config.cwd.is_dir() {
            bail!("Working directory does not exist: {}", config.cwd.display());
        }
        let flutter_args = config.flutter_args(device)?;
        let custom_runner = ipad_runner && device == "mac-designed-for-ipad";
        let capture_vm_service = !config.is_test() && config.mode() != "release" && !custom_runner;
        let mut executable = self.executable.clone();
        let mut args = self.prefix.clone();
        args.extend(flutter_args);

        if custom_runner {
            let helper = self.workspace.join(IPAD_RUNNER_SCRIPT);
            if !helper.is_file() {
                bail!("Designed for iPad runner is missing: {}", helper.display());
            }
            if config.is_test() {
                bail!("Designed for iPad runner does not support tests");
            }
            // The helper accepts flutter build flags and owns device selection.
            args = config.flutter_args(device)?;
            args.remove(0);
            if let Some(index) = before_separator(&args)
                .iter()
                .position(|arg| arg == "--device-id")
            {
                args.drain(index..=index + 1);
            }
            executable = PathBuf::from("/bin/bash");
            args.insert(0, helper.to_string_lossy().into_owned());
        }

        Ok(RunCommand {
            tasks,
            executable,
            args,
            cwd: config.cwd.clone(),
            env: config.env.clone(),
            capture_vm_service,
            hot_capabilities: HotCapabilities::from_launch(config, custom_runner),
        })
    }
}

pub fn has_designed_for_ipad_runner(workspace: &Path) -> bool {
    workspace.join(IPAD_RUNNER_SCRIPT).is_file()
}

pub(crate) fn before_separator(args: &[String]) -> &[String] {
    args.split(|arg| arg == "--").next().unwrap_or_default()
}

impl RunCommand {
    pub fn flavor(&self) -> Option<&str> {
        let mut args = before_separator(&self.args)
            .iter()
            .map(String::as_str)
            .peekable();
        let mut flavor = None;
        while let Some(arg) = args.next() {
            if let Some(value) = arg.strip_prefix("--flavor=") {
                flavor = Some(value);
            } else if arg == "--flavor" && args.peek().is_some_and(|value| !value.starts_with('-'))
            {
                flavor = args.next();
            }
        }
        flavor.filter(|value| !value.is_empty())
    }

    /// Display only. The actual command always uses separate argument tokens.
    pub fn display(&self) -> String {
        let mut redact_next = false;
        std::iter::once(self.executable.as_os_str())
            .chain(self.args.iter().map(OsStr::new))
            .map(|arg| {
                let value = arg.to_string_lossy();
                if redact_next {
                    redact_next = false;
                    return "'<redacted>'".into();
                }
                if value == "--dart-define" {
                    redact_next = true;
                }
                if value.contains("--dart-define=") {
                    return "'--dart-define=<redacted>'".into();
                }
                format!("'{}'", value.replace('\'', "'\\''"))
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::LaunchFile;

    #[test]
    fn app_arguments_do_not_change_hot_capabilities() {
        let tmp = tempfile::tempdir().unwrap();
        let launch = LaunchFile::parse(
            r#"{"configurations":[{"name":"App","toolArgs":["--"],"args":["--release","--machine","--flavor","demo","--dart-define-from-file=x"]}]}"#,
            &tmp.path().join("launch.json"), tmp.path(),
        ).unwrap();
        let tool = FlutterTool {
            executable: "/bin/echo".into(),
            prefix: vec![],
            workspace: tmp.path().to_owned(),
        };
        let plan = tool.plan(&launch.configurations[0], "phone", true).unwrap();
        assert!(plan.capture_vm_service);
        assert_eq!(plan.flavor(), None);
        assert_eq!(plan.hot_capabilities, HotCapabilities::Supported);
    }

    #[test]
    fn vm_service_capture_is_only_enabled_for_supported_app_runs() {
        let directory = tempfile::tempdir().unwrap();
        let workspace = directory.path();
        let launch = LaunchFile::parse(
            r#"{"configurations":[
            {"name":"Debug"},
            {"name":"Profile","flutterMode":"profile"},
            {"name":"Release","args":["--release"]},
            {"name":"Explicit release","args":["--release=true"]},
            {"name":"Tests","program":"test"}
        ]}"#,
            &workspace.join("launch.json"),
            workspace,
        )
        .unwrap();
        let tool = FlutterTool {
            executable: "/bin/echo".into(),
            prefix: vec![],
            workspace: workspace.into(),
        };
        for (config, expected) in launch
            .configurations
            .iter()
            .zip([true, true, false, false, false])
        {
            assert_eq!(
                tool.plan(config, "device", false)
                    .unwrap()
                    .capture_vm_service,
                expected,
                "{}",
                config.name
            );
        }
        std::fs::create_dir(workspace.join("scripts")).unwrap();
        std::fs::write(workspace.join("scripts/run_mac_designed_for_ipad.sh"), "").unwrap();
        assert!(
            !tool
                .plan(&launch.configurations[0], "mac-designed-for-ipad", true)
                .unwrap()
                .capture_vm_service
        );
    }

    #[test]
    fn display_redacts_split_and_joined_defines() {
        let command = RunCommand {
            tasks: Default::default(),
            capture_vm_service: false,
            hot_capabilities: crate::batch_commands::HotCapabilities::Supported,
            executable: "flutter".into(),
            args: vec![
                "run".into(),
                "--dart-define=SECRET=one".into(),
                "--dart-define".into(),
                "OTHER=two".into(),
            ],
            cwd: ".".into(),
            env: Default::default(),
        };
        let display = command.display();
        assert!(!display.contains("one"));
        assert!(!display.contains("two"));
        assert!(display.contains("redacted"));
    }

    #[test]
    fn hot_capabilities_follow_the_launch_options_and_runner() {
        use crate::batch_commands::{HotCapabilities::*, HotExclusion};
        let directory = tempfile::tempdir().unwrap();
        let workspace = directory.path();
        std::fs::create_dir(workspace.join("scripts")).unwrap();
        std::fs::write(workspace.join(IPAD_RUNNER_SCRIPT), "").unwrap();
        let launch = LaunchFile::parse(
            r#"{"configurations":[
            {"name":"Release test profile custom label"},
            {"name":"With defines","args":["--dart-define-from-file=secret.env"]},
            {"name":"Profile","flutterMode":"profile"},
            {"name":"Tests","program":"test"}
        ]}"#,
            &workspace.join("launch.json"),
            workspace,
        )
        .unwrap();
        for prefix in [vec![], vec!["flutter".into()]] {
            let tool = FlutterTool {
                executable: workspace.join("custom-compatible-cli"),
                prefix,
                workspace: workspace.into(),
            };
            for (index, expected) in [
                (0, Supported),
                (1, Supported),
                (2, Unsupported(HotExclusion::Profile)),
                (3, Unsupported(HotExclusion::Test)),
            ] {
                assert_eq!(
                    tool.plan(&launch.configurations[index], "normal-device", true)
                        .unwrap()
                        .hot_capabilities,
                    expected
                );
            }
            assert_eq!(
                tool.plan(&launch.configurations[0], "mac-designed-for-ipad", true)
                    .unwrap()
                    .hot_capabilities,
                Unsupported(HotExclusion::CustomRunner)
            );
            assert_eq!(
                tool.plan(&launch.configurations[0], "mac-designed-for-ipad", false)
                    .unwrap()
                    .hot_capabilities,
                Supported
            );
        }
    }

    #[test]
    fn legacy_setup_scripts_do_not_wrap_flutter_and_the_ipad_runner_is_independent() {
        let directory = tempfile::tempdir().unwrap();
        let workspace = directory.path();
        std::fs::create_dir(workspace.join("scripts")).unwrap();
        std::fs::write(workspace.join("scripts/check_secrets.sh"), "exit 9").unwrap();
        assert!(!has_designed_for_ipad_runner(workspace));
        std::fs::remove_file(workspace.join("scripts/check_secrets.sh")).unwrap();
        std::fs::write(workspace.join(IPAD_RUNNER_SCRIPT), "").unwrap();
        assert!(has_designed_for_ipad_runner(workspace));

        let launch = LaunchFile::parse(
            r#"{"configurations":[{"name":"With defines","args":[
                "--dart-define-from-file","secrets/a file.env","--dart-define=VALUE=$(command)"
            ]}]}"#,
            &workspace.join("launch.json"),
            workspace,
        )
        .unwrap();
        let config = &launch.configurations[0];
        let tool = FlutterTool {
            executable: "/bin/echo".into(),
            prefix: vec!["flutter".into()],
            workspace: workspace.into(),
        };
        let normal = tool.plan(config, "device with spaces", true).unwrap();
        assert_eq!(normal.executable, tool.executable);
        assert_eq!(
            normal.args,
            [
                "flutter",
                "run",
                "--device-id",
                "device with spaces",
                "--dart-define-from-file",
                "secrets/a file.env",
                "--dart-define=VALUE=$(command)"
            ]
        );
        let ipad = tool.plan(config, "mac-designed-for-ipad", true).unwrap();
        assert_eq!(ipad.executable, Path::new("/bin/bash"));
        assert_eq!(Path::new(&ipad.args[0]), workspace.join(IPAD_RUNNER_SCRIPT));
        assert_eq!(ipad.args[1..], normal.args[4..]);
        let disabled = tool.plan(config, "mac-designed-for-ipad", false).unwrap();
        assert_eq!(disabled.executable, normal.executable);
        assert_eq!(disabled.args[3], "mac-designed-for-ipad");
    }
}
