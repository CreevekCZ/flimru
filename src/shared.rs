//! CLI and MCP adapters for Flutter sessions shared by tools and terminals.

mod checkout;
mod mcp;
mod owner;
mod transport;

use crate::{App, Settings, runs::Run};
use anyhow::{Context, Result, bail, ensure};
use clap::{Subcommand, ValueEnum};
use flimru::{animation::AnimationState, availability, project, session_log};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{self, Write},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

pub use owner::{attach, owner};

const GUIDANCE: &str = "Prefer .vscode/launch.json even for simple apps. If it is missing, inspect Gradle product flavors, Xcode shared schemes, Dart entry points, scripts and project docs. When authorized to edit this repository, create .vscode/launch.json with all verified launch configurations and flavors. Never guess a flavor or write secrets. Refresh flimru_targets immediately, then use flimru_start with the matching option. Flimru discovery writes no launch file. Without one, use the built-in modes when lib/main.dart exists or specify a one-off entry point.";
// Unconstrained legacy calls remain v1. Older owners must reject a
// checkout selection or explicit SDK constraint they would otherwise ignore.
const WIRE_VERSION: u32 = 2;
const CONFIG_PAGE_SIZE: usize = 50;
const MCP_LOG_BYTES: usize = 8192;

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Control shared Flutter runs from a shell.
    Session {
        /// Project or subdirectory (defaults to the nearest launch workspace or Flutter app).
        #[arg(long, global = true, value_name = "DIR")]
        project: Option<PathBuf>,
        #[command(flatten)]
        settings: Settings,
        #[command(subcommand)]
        action: CliAction,
    },
    /// Serve the shared-session MCP tools over stdio.
    Mcp {
        /// Project or subdirectory (defaults to the nearest launch workspace or Flutter app).
        #[arg(long, value_name = "DIR")]
        project: Option<PathBuf>,
        #[command(flatten)]
        settings: Settings,
    },
}

#[derive(Debug, Subcommand)]
pub enum CliAction {
    /// List device IDs and the current page of launch configurations.
    Targets {
        /// Worktree selector from targets, exact branch or absolute checkout path.
        #[arg(long)]
        worktree: Option<String>,
        /// Include devices on platforms unavailable in this project for inspection.
        #[arg(long)]
        show_incompatible: bool,
        #[arg(long, default_value_t = 0)]
        config_offset: usize,
    },
    /// List live and retained ended sessions.
    List,
    /// Read the state, outcome and available controls for a session.
    Inspect { id: String },
    /// Launch or reuse the workspace owner and return the new session ID.
    Start(Start),
    /// Print retained console output, optionally continuing until the run ends.
    Logs {
        id: String,
        #[arg(long)]
        follow: bool,
    },
    /// List saved runs after the workspace owner has closed, or read one by ID.
    History {
        id: Option<String>,
        #[arg(long)]
        worktree: Option<String>,
    },
    /// Request hot reload for one session.
    Reload { id: String },
    /// Request hot restart for one session.
    Restart { id: String },
    /// Stop one session and preserve all other runs.
    Stop { id: String },
    /// Send a named control to one session.
    Control {
        id: String,
        #[arg(value_enum)]
        control: Control,
    },
}

#[derive(clap::Args, Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Start {
    /// Worktree selector from targets, exact branch or absolute checkout path.
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    worktree: Option<String>,
    /// Exact device ID from targets.
    #[arg(long)]
    device: String,
    /// Exact configuration name. Debug is the built-in default.
    #[arg(long, conflicts_with_all = ["config_index", "entry", "mode", "flavor"])]
    config: Option<String>,
    /// One-based position shown by session targets.
    #[arg(long, conflicts_with_all = ["entry", "mode", "flavor"])]
    config_index: Option<usize>,
    /// One-off workspace-relative Dart entry point (default lib/main.dart).
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    entry: Option<String>,
    /// One-off Flutter mode (default debug).
    #[arg(long, value_parser = ["debug", "profile", "release"])]
    #[serde(skip_serializing_if = "Option::is_none")]
    mode: Option<String>,
    /// One-off verified Flutter flavor.
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    flavor: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, ValueEnum, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "kebab-case")]
pub enum Control {
    Reload,
    Restart,
    Stop,
    Help,
    Devtools,
    ToggleAnimations,
    ReconnectAnimations,
}

/// Explicit client settings constrain the existing owner. They can never
/// replace its catalog or inject a different executable into a running host.
#[derive(Serialize, Deserialize)]
struct Requirements {
    launch: Option<PathBuf>,
    tool: Option<(PathBuf, Vec<String>)>,
    no_helpers: bool,
}

impl Settings {
    fn requirements(&self, workspace: &Path) -> Result<Option<Requirements>> {
        let tool = if self.flutter.is_some() || self.fvm {
            let tool =
                flimru::tool::FlutterTool::resolve(workspace, self.flutter.as_deref(), self.fvm)?;
            Some((tool.executable, tool.prefix))
        } else {
            None
        };
        let launch = self.launch.as_ref().map(|_| self.path(workspace));
        Ok(
            (tool.is_some() || launch.is_some() || self.no_project_helpers).then_some(
                Requirements {
                    launch,
                    tool,
                    no_helpers: self.no_project_helpers,
                },
            ),
        )
    }
}

#[derive(Deserialize, Serialize)]
pub struct WireRequest {
    version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    route: Option<checkout::Destination>,
    // Constructed only by our socket worker, never deserialized from a client.
    #[serde(skip)]
    prepared: Option<checkout::Prepared>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    requirements: Option<Requirements>,
    request: Request,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Targets {
        #[serde(skip_serializing_if = "Option::is_none")]
        worktree: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        show_incompatible: bool,
        #[serde(default)]
        config_offset: usize,
    },
    Sessions {
        id: Option<String>,
    },
    Start(Start),
    Logs {
        id: String,
        cursor: Option<u64>,
        #[serde(default = "mcp_log_bytes")]
        limit: usize,
        until: Option<u64>,
    },
    History {
        id: Option<String>,
        worktree: Option<String>,
        cursor: Option<u64>,
        #[serde(default = "mcp_log_bytes")]
        limit: usize,
    },
    Control {
        id: String,
        control: Control,
    },
}

fn mcp_log_bytes() -> usize {
    MCP_LOG_BYTES
}

#[derive(Deserialize, Serialize)]
struct Logs {
    #[serde(flatten)]
    page: session_log::LogPage,
    state: RunState,
    outcome: Option<String>,
    #[serde(default)]
    error_summary: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum RunState {
    Running,
    Stopping,
    Ended,
}

pub fn run(command: Command) -> Result<()> {
    match command {
        Command::Mcp { project, settings } => mcp::serve(Client::new(project, settings)?),
        Command::Session {
            project,
            settings,
            action,
        } => cli(&Client::new(project, settings)?, action),
    }
}

use checkout::Client;

fn probe(settings: &Settings, workspace: &Path, cancelled: impl Fn() -> bool) -> Result<App> {
    let mut app = crate::load_app(settings, workspace.to_owned(), false)?;
    let deadline = Instant::now() + Duration::from_secs(30);
    while app.initial_scan {
        ensure!(!cancelled(), "Workspace owner is shutting down");
        ensure!(Instant::now() < deadline, "Device discovery timed out");
        app.tick()?;
        if app.initial_scan {
            thread::sleep(Duration::from_millis(20));
        }
    }
    app.refresh_catalog()?;
    Ok(app)
}

fn catalog_status(mut value: Value, workspace: &Path, path: &Path, explicit: bool) -> Value {
    value["workspace"] = json!(workspace.to_str());
    let missing = !explicit && project::launch_missing(workspace);
    let status = if missing {
        "missing"
    } else if path.is_file() {
        "present"
    } else {
        "unavailable"
    };
    value["launch_file"] = json!({"path": path.to_str(), "status": status});
    if missing && project::has_flutter_pubspec(workspace) {
        value["guidance"] = json!(format!(".vscode/launch.json is missing. {GUIDANCE}"));
    }
    value
}

/// A running owner remains addressable if its project files are deleted.
/// Never cross a nearer project boundary or a nested checkout.
pub fn existing_workspace(start: &Path, nearest: Option<&Path>) -> Result<Option<PathBuf>> {
    for directory in start.ancestors() {
        if Some(directory) == nearest {
            break;
        }
        if transport::owned(directory)? || transport::owned(&checkout::key(directory)?)? {
            return Ok(Some(directory.to_owned()));
        }
        if directory.join(".git").symlink_metadata().is_ok() {
            break;
        }
    }
    Ok(None)
}

fn cli(client: &Client, action: CliAction) -> Result<()> {
    let request = match action {
        CliAction::List => Request::Sessions { id: None },
        CliAction::Inspect { id } => Request::Sessions { id: Some(id) },
        CliAction::Targets {
            config_offset,
            worktree,
            show_incompatible,
        } => Request::Targets {
            config_offset,
            worktree,
            show_incompatible,
        },
        CliAction::Start(start) => Request::Start(start),
        CliAction::Logs { id, follow } => return cli_logs(client, id, follow),
        CliAction::History {
            id: Some(id),
            worktree,
        } => {
            let history = client.history(worktree.as_deref())?;
            let saved = history.read(&id)?;
            let mut stdout = io::stdout().lock();
            if let Err(error) = stdout.write_all(saved.text.as_bytes())
                && error.kind() != io::ErrorKind::BrokenPipe
            {
                return Err(error.into());
            }
            return Ok(());
        }
        CliAction::History { id: None, worktree } => Request::History {
            id: None,
            worktree,
            cursor: None,
            limit: MCP_LOG_BYTES,
        },
        CliAction::Reload { id } => Request::Control {
            id,
            control: Control::Reload,
        },
        CliAction::Restart { id } => Request::Control {
            id,
            control: Control::Restart,
        },
        CliAction::Stop { id } => Request::Control {
            id,
            control: Control::Stop,
        },
        CliAction::Control { id, control } => Request::Control { id, control },
    };
    let value = client.request(request)?;
    let mut stdout = io::stdout().lock();
    serde_json::to_writer_pretty(&mut stdout, &value)?;
    writeln!(stdout)?;
    Ok(())
}

fn cli_logs(client: &Client, id: String, follow: bool) -> Result<()> {
    let mut cursor = 0;
    let mut until = None;
    let mut showed_error = false;
    let mut stdout = io::stdout().lock();
    loop {
        let logs: Logs = serde_json::from_value(client.request(Request::Logs {
            id: id.clone(),
            cursor: Some(cursor),
            limit: session_log::MAX_READ,
            until,
        })?)?;
        if !showed_error && let Some(summary) = &logs.error_summary {
            eprintln!("Run failed: {summary}");
            showed_error = true;
        }
        if logs.page.truncated {
            eprintln!("Some earlier console output is outside the retained history.");
        }
        if let Err(error) = stdout
            .write_all(logs.page.text.as_bytes())
            .and_then(|()| stdout.flush())
        {
            if error.kind() == io::ErrorKind::BrokenPipe {
                return Ok(());
            }
            return Err(error.into());
        }
        cursor = logs.page.cursor;
        if !follow {
            until.get_or_insert(logs.page.end_cursor);
        }
        if cursor >= logs.page.end_cursor {
            if follow && logs.state == RunState::Ended {
                eprintln!(
                    "Session ended: {}",
                    logs.outcome.as_deref().unwrap_or("finished")
                );
            }
            if !follow || logs.state == RunState::Ended {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(150));
        }
    }
}

impl App {
    pub fn handle_shared(
        &mut self,
        request: Request,
        instance: &str,
        area: ratatui::layout::Size,
        redraw: &mut bool,
    ) -> Result<Value> {
        if matches!(request, Request::Targets { .. } | Request::Start(_))
            && let Some(worktrees) = &self.worktrees
        {
            worktrees.verify_origin()?;
            ensure!(
                self.launch.workspace == worktrees.origin(),
                "The attached terminal is browsing another worktree. Switch to the original catalog or detach the terminal, then retry."
            );
        }
        if matches!(request, Request::Targets { .. } | Request::Start(_)) {
            let refresh = self.refresh_catalog();
            *redraw |= refresh.as_ref().copied().unwrap_or(true);
            refresh?;
        }
        match request {
            Request::Targets {
                config_offset,
                show_incompatible,
                ..
            } => {
                // A connected client can ask immediately after adding a
                // platform, without waiting for the next SDK scan.
                *redraw |= self.refresh_platforms();
                Ok(self.shared_targets(config_offset, show_incompatible))
            }
            Request::Sessions { id: Some(id) } => Ok(summary(
                self.shared_run(parse_id(&id, instance)?)?,
                instance,
            )),
            Request::Sessions { id: None } => {
                let sessions: Vec<_> = self
                    .runs
                    .iter()
                    .chain(&self.last_session)
                    .map(|run| summary(run, instance))
                    .collect();
                let workspace = self
                    .worktrees
                    .as_ref()
                    .map_or(self.launch.workspace.as_path(), |trees| trees.origin());
                let path = self
                    .worktrees
                    .as_ref()
                    .map_or(self.launch.path.as_path(), |trees| trees.origin_launch());
                Ok(catalog_status(
                    json!({"sessions": sessions}),
                    workspace,
                    path,
                    path != workspace.join(project::LAUNCH_PATH),
                ))
            }
            Request::Start(start) => {
                let id = self.shared_start(start, area)?;
                *redraw = true;
                Ok(summary(self.shared_run(id)?, instance))
            }
            Request::History { .. } => bail!("Saved run history is read by the client"),
            Request::Logs {
                id,
                cursor,
                limit,
                until,
            } => {
                let run = self.shared_run(parse_id(&id, instance)?)?;
                let log = run.log().context("No output retained for this session")?;
                Ok(serde_json::to_value(Logs {
                    page: log.read(cursor, limit, until),
                    state: run_state(run),
                    outcome: run.outcome.clone(),
                    error_summary: run.error_summary.clone(),
                })?)
            }
            Request::Control { id, control } => {
                *redraw = true;
                self.shared_control(parse_id(&id, instance)?, control, instance)
            }
        }
    }

    fn shared_targets(&self, config_offset: usize, show_incompatible: bool) -> Value {
        let visible: Vec<_> = self
            .devices
            .iter()
            .filter(|d| show_incompatible || self.platforms.incompatible(d).is_none())
            .collect();
        let devices: Vec<_> = visible
            .iter()
            .map(|d| {
                let mut value = device_json(d);
                let blocked = self.platforms.incompatible(d);
                value["platform_compatible"] = json!(blocked.is_none());
                if let Some(platform) = blocked {
                    value["platform_reason"] =
                        json!(format!("This project does not support {platform}."));
                }
                value
            })
            .collect();
        let entries = &self.launch.entries;
        let configurations: Vec<_> = entries
            .iter()
            .skip(config_offset)
            .take(CONFIG_PAGE_SIZE)
            .map(|entry| {
                let config = entry
                    .configuration
                    .and_then(|index| self.launch.configurations.get(index));
                let diagnostics: Vec<_> = entry
                    .diagnostics
                    .iter()
                    .map(|reason| reason.display())
                    .collect();
                json!({
                    "index": entry.source_index + 1,
                    "name": entry.name,
                    "device_id": config.and_then(|config| config.device_id.as_ref()),
                    "needs_device": config.map(|config| config.needs_device()),
                    "diagnostics": diagnostics,
                    "mode": config.map(|c| c.mode()),
                    "unavailable_devices": visible.iter().filter(|d| config.is_some_and(|c| {
                        (c.needs_device() && (d.id == "flutter-tester" || self.platforms.for_config(c).incompatible(d).is_some()))
                            || (!c.is_test() && !d.modes.supports(c.mode()))
                            || c.device_id.as_ref().is_some_and(|id| id != &d.id)
                    })).map(|d| &d.id).collect::<Vec<_>>(),
                })
            })
            .collect();
        let next = config_offset.saturating_add(configurations.len());
        let builtin = project::is_builtin(&self.launch);
        catalog_status(
            json!({
                "configuration_source": if builtin && entries.is_empty() {"custom_only"} else if builtin {"builtin"} else {"launch_file"},
                "discovery_error": self.discovery_error,
                "flutter": self.tool.executable.to_str(),
                "flutter_prefix": self.tool.prefix,
                "devices": devices,
                "incompatible_device_count": self.incompatible_count(),
                "discovering": self.busy,
                "configurations": configurations,
                "next_config_offset": (next < entries.len()).then_some(next),
            }),
            &self.launch.workspace,
            &self.launch.path,
            !builtin,
        )
    }

    fn shared_start(&mut self, start: Start, area: ratatui::layout::Size) -> Result<u64> {
        if let Some(message) = self.reload_run_guard() {
            bail!("{message}");
        }
        self.can_start_shared()?;
        let plan = self.shared_plan(start)?;
        let launch = if plan.custom {
            Self::launch_custom
        } else {
            Self::launch_runs
        };
        let id = launch(
            self,
            plan.config,
            vec![plan.device],
            plan.commands,
            (area.width, area.height),
            true,
        )?;
        self.diagnostics_open = false;
        Ok(id)
    }

    fn can_start_shared(&self) -> Result<()> {
        ensure!(
            !self.quit_confirmation
                && !self.console_ui_owned()
                && !self.worktrees_open()
                && self.custom_run.is_none(),
            "Finish or dismiss the open Flimru dialog or console review, then retry."
        );
        Ok(())
    }

    fn shared_plan(&self, start: Start) -> Result<checkout::Plan> {
        let custom = start.entry.is_some() || start.mode.is_some() || start.flavor.is_some();
        let one_off;
        let launch = if custom {
            ensure!(
                start.config.is_none() && start.config_index.is_none(),
                "Use entry, mode or flavor separately from config and config_index."
            );
            one_off = project::custom(
                &self.launch.workspace,
                start.entry.as_deref().unwrap_or("lib/main.dart"),
                start.mode.as_deref().unwrap_or("debug"),
                start.flavor.as_deref(),
            )?;
            &one_off
        } else {
            self.launch.as_ref()
        };
        let entry = match (start.config.as_deref(), start.config_index) {
            (None, None) if custom || project::is_builtin(launch) => launch
                .entries.first()
                .context("No lib/main.dart. Supply an entry point or create .vscode/launch.json.")?,
            (Some(name), None) => {
                let mut matches = launch.entries.iter().filter(|entry| entry.name == name);
                let entry = matches.next().context("Unknown configuration name. List launch targets for its exact name or index.")?;
                ensure!(
                    matches.next().is_none(),
                    "Configuration name is ambiguous. List launch targets and select its one-based configuration index."
                );
                entry
            }
            (None, Some(index)) => index.checked_sub(1).and_then(|index| launch.entries.get(index))
                .context("Unknown configuration index. List launch targets for current one-based indexes.")?,
            _ => bail!("Choose a config, a config_index or validated one-off launch options."),
        };
        let device = self.devices.iter().find(|device| device.id == start.device)
            .context("Unknown device ID. List launch targets for exact IDs and wait for device discovery if needed.")?;
        let assessment =
            availability::assess(launch, entry, &self.tool, &[device], self.ipad_runner);
        if !assessment.runnable() {
            let reasons = assessment
                .reasons
                .iter()
                .take(4)
                .map(|reason| reason.display())
                .collect::<Vec<_>>();
            bail!(
                "Cannot launch this configuration on the selected target. {}",
                reasons.join(" ")
            );
        }
        let config = entry
            .configuration
            .and_then(|index| launch.configurations.get(index))
            .context("The chosen configuration could not be loaded.")?
            .clone();
        Ok(checkout::Plan {
            custom,
            config,
            device: device.clone(),
            commands: assessment.plans,
        })
    }

    fn shared_run(&self, id: u64) -> Result<&Run> {
        self.runs
            .iter()
            .chain(&self.last_session)
            .find(|run| run.id == id)
            .context("Unknown or no longer retained session. List sessions for current IDs.")
    }

    fn shared_control(&mut self, id: u64, control: Control, instance: &str) -> Result<Value> {
        let run = self.shared_run(id)?;
        if let Some(reason) = control_unavailable(run, control) {
            bail!("{reason}");
        }
        let device = flimru::batch_commands::bounded_device_label(&run.device.name);
        let session = self
            .runs
            .iter_mut()
            .find(|run| run.id == id)
            .and_then(|run| run.session.as_mut())
            .context("The selected session has ended.")?;
        let message = match control {
            Control::Reload => {
                session.send(crate::HotCommand::Reload.bytes())?;
                "Hot reload requested"
            }
            Control::Restart => {
                session.send(crate::HotCommand::Restart.bytes())?;
                "Hot restart requested"
            }
            Control::Stop if session.stop_requested.is_some() => "Stop already requested",
            Control::Stop => {
                session.request_stop()?;
                "Stop requested"
            }
            Control::Help => {
                session.send(b"h")?;
                "Flutter help requested"
            }
            Control::Devtools => {
                session.send(b"v")?;
                "DevTools requested"
            }
            Control::ToggleAnimations => {
                session.animations.toggle()?;
                "Animation change requested"
            }
            Control::ReconnectAnimations => {
                session.reconnect_animations()?;
                "VM Service reconnect requested"
            }
        };
        self.report_operation(format!("{message} · {device}"));
        Ok(json!({"message": message, "session": summary(self.shared_run(id)?, instance)}))
    }
}

fn parse_id(id: &str, instance: &str) -> Result<u64> {
    let Some((owner, id)) = id.split_once('-') else {
        bail!("Invalid session ID. Use the full ID shown in the session list.");
    };
    ensure!(
        owner == instance,
        "That session ID belongs to an earlier or different Flimru instance. List sessions for current IDs."
    );
    id.parse().context("Invalid session ID")
}

fn run_state(run: &Run) -> RunState {
    match &run.session {
        None => RunState::Ended,
        Some(session) if session.stop_requested.is_some() => RunState::Stopping,
        Some(_) => RunState::Running,
    }
}

fn device_json(device: &flimru::device::Device) -> Value {
    json!({"id": device.id, "name": device.name, "platform": device.platform, "discovered": device.available, "supported_modes": (["debug","profile","release"]).into_iter().filter(|mode| device.modes.supports(mode)).collect::<Vec<_>>()})
}

fn summary(run: &Run, instance: &str) -> Value {
    let controls: BTreeMap<_, _> = Control::value_variants()
        .iter()
        .map(|&control| (control, control_unavailable(run, control)))
        .collect();
    json!({
        "id": format!("{instance}-{}", run.id),
        "configuration": run.config,
        "device": device_json(&run.device),
        "state": run_state(run),
        "outcome": run.outcome,
        "error_summary": run.error_summary,
        "controls": controls,
        "animation_state": run.session.as_ref().map(|session| session.animations.label()),
        "workspace": run.launch_source.as_ref().and_then(|source| source.workspace.to_str()),
        "checkout": run.launch_source.as_ref().and_then(|source| source.checkout.as_deref()?.to_str()),
        "launch_directory": run.launch_source.as_ref().and_then(|source| source.cwd.to_str()),
        "worktree_label": run.launch_source.as_ref().and_then(|source| source.label.as_ref()),
    })
}

/// A reason here is also enforced on dispatch. A null reason indicates that
/// the request can be sent, independently of Flutter's eventual response.
fn control_unavailable(run: &Run, control: Control) -> Option<&'static str> {
    let Some(session) = &run.session else {
        return Some("The selected session has ended.");
    };
    if session.stop_requested.is_some() && control != Control::Stop {
        return Some("The selected session is stopping.");
    }
    match control {
        Control::Reload | Control::Restart => {
            run.batch_target().exclusion().map(|reason| reason.reason())
        }
        Control::Help if !session.interactive_flutter => {
            Some("This run does not expose Flutter's interactive commands.")
        }
        Control::Devtools if !session.interactive_flutter || !session.animations.is_enabled() => {
            Some("DevTools requires an interactive Flutter debug or profile run.")
        }
        Control::ToggleAnimations
            if !matches!(session.animations.state(), AnimationState::Confirmed(_)) =>
        {
            Some("Animation control needs an active VM Service with the timeDilation extension.")
        }
        Control::ReconnectAnimations if !session.animations.is_enabled() => {
            Some("Animation control requires a Flutter debug or profile app.")
        }
        _ => None,
    }
}
