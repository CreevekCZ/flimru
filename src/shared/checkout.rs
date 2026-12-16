//! Resolve a destination per request. Git and device scans run off the owner
//! loop. Only the owner can commit a prepared launch to the shared run list.
use super::{Request, WireRequest, catalog_status, owner, probe, summary, transport};
use crate::{App, LaunchIntent, Settings, ensure_sibling_launch, launch_source};
use anyhow::{Context, Result, bail, ensure};
use flimru::{
    config::{LaunchConfig, LaunchFile},
    device::Device,
    project,
    tool::RunCommand,
    worktree_group::Group,
    worktrees::Checkout,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Mutex,
    time::Instant,
};

pub(super) fn key(workspace: &Path) -> Result<PathBuf> {
    Ok(Group::discover(workspace)?.map_or_else(|| workspace.to_owned(), |g| g.key()))
}

// Do not compete with a still-running per-checkout host from before
// grouped ownership. Preserve list, log and control calls by its original ID.
fn legacy(group: &Group) -> Result<Option<PathBuf>> {
    let mut existing = None;
    for row in group.rows() {
        if transport::owned(&row.workspace)? {
            ensure!(
                existing.is_none(),
                "Multiple earlier Flimru owners are active. Use their original clients to manage those runs."
            );
            existing = Some(row.workspace.clone());
        }
    }
    Ok(existing)
}

pub(super) fn guard_upgrade(workspace: &Path) -> Result<()> {
    if let Some(group) = Group::discover(workspace)?
        && let Some(path) = legacy(&group)?
    {
        bail!(
            "An earlier Flimru owner is active in {}. Use that version to manage its runs before starting a grouped owner.",
            path.display()
        );
    }
    Ok(())
}

pub(super) fn local_destination(
    workspace: &Path,
    settings: &Settings,
) -> Result<Option<Destination>> {
    group(settings, workspace)?
        .map(|g| {
            let row = g
                .rows()
                .iter()
                .find(|r| r.workspace == workspace)
                .context("Checkout is no longer registered")?;
            Ok(Destination {
                workspace: workspace.to_owned(),
                token: g.selector(row)?,
            })
        })
        .transpose()
}

fn group(settings: &Settings, workspace: &Path) -> Result<Option<Group>> {
    Group::discover_with_launch(
        workspace,
        &settings.path(workspace),
        settings.launch.is_some(),
    )
}

#[derive(Deserialize, Serialize)]
pub(super) struct Destination {
    workspace: PathBuf,
    token: String,
}

pub(super) struct Client {
    workspace: PathBuf,
    settings: Settings,
    key: PathBuf,
}

impl Client {
    pub(super) fn new(project: Option<PathBuf>, settings: Settings) -> Result<Self> {
        let workspace = settings.workspace(project)?;
        Ok(Self {
            key: key(&workspace)?,
            workspace,
            settings,
        })
    }

    fn management_connection(&self) -> Result<Option<std::os::unix::net::UnixStream>> {
        let stream = transport::connection(&self.key)?;
        if stream.is_none()
            && self.key != self.workspace
            && let Some(group) = Group::discover(&self.workspace)?
            && group.key() == self.key
            && let Some(path) = legacy(&group)?
        {
            return transport::connection(&path);
        }
        Ok(stream)
    }

    pub(super) fn history(&self, selector: Option<&str>) -> Result<flimru::run_history::History> {
        use flimru::run_history::{self, History};
        let group = selector
            .map(|_| group(&self.settings, &self.workspace))
            .transpose()?
            .flatten();
        let checkout = match selector {
            Some(selector) => {
                &group
                    .as_ref()
                    .context("No Git worktrees in this project")?
                    .select(selector)?
                    .root
            }
            None => run_history::checkout(&self.workspace),
        };
        Ok(History::new(&self.settings.state_path()?, checkout))
    }

    fn saved_runs(
        &self,
        id: Option<&str>,
        selector: Option<&str>,
        cursor: Option<u64>,
        limit: usize,
    ) -> Result<Value> {
        let history = self.history(selector)?;
        if let Some(id) = id {
            let log = history.read(id)?;
            let page = flimru::session_log::page_text(&log.text, cursor, limit);
            Ok(
                json!({"entry": log.entry, "text": page.text, "cursor": page.cursor,
                "end_cursor": page.end_cursor, "truncated": page.truncated || log.entry.truncated}),
            )
        } else {
            ensure!(cursor.is_none(), "Specify a saved run ID to use a cursor");
            Ok(json!({"runs": history.list()?}))
        }
    }

    pub(super) fn request(&self, mut request: Request) -> Result<Value> {
        let selector = match &mut request {
            Request::Targets { worktree, .. } => worktree.take(),
            Request::Start(start) => start.worktree.take(),
            Request::Sessions { id: None } => return self.sessions(),
            Request::History {
                id,
                worktree,
                cursor,
                limit,
            } => {
                return self.saved_runs(id.as_deref(), worktree.as_deref(), *cursor, *limit);
            }
            _ => {
                let stream = self.management_connection()?.context(
                    "No retained session for this workspace. List sessions for current IDs.",
                )?;
                return transport::request(stream, request, None, None);
            }
        };
        // Refresh the list even on long-lived MCP connections. Never reuse
        // an old row to resolve a new request or fall back from a bad selector.
        let group = group(&self.settings, &self.workspace)?;
        let mut settings = self.settings.clone();
        let route = if let Some(group) = &group {
            ensure!(
                group.key() == self.key,
                "The original repository changed. Reconnect in the intended checkout."
            );
            let row = if let Some(selector) = selector {
                group.select(&selector)?
            } else {
                group
                    .rows()
                    .iter()
                    .find(|r| r.workspace == self.workspace)
                    .context("Original checkout is no longer available")?
            };
            if settings.launch.is_some() {
                settings.launch = Some(row.launch.clone());
            }
            Some(Destination {
                workspace: row.workspace.clone(),
                token: group.selector(row)?,
            })
        } else {
            ensure!(
                selector.is_none(),
                "This project is outside Git. Omit worktree to launch here."
            );
            ensure!(
                self.key == self.workspace,
                "The original Git checkout is no longer available."
            );
            None
        };
        let workspace = route
            .as_ref()
            .map_or(&self.workspace, |d| &d.workspace)
            .to_owned();
        let workspace = &workspace;
        let target = matches!(request, Request::Targets { .. });
        let token = route.as_ref().map(|d| d.token.clone());
        let reply = (|| {
            let requirements = settings.requirements(workspace)?;
            let stream = match transport::connection(&self.key)? {
                Some(stream) => stream,
                None => match request {
                    Request::Targets {
                        config_offset,
                        show_incompatible,
                        ..
                    } => {
                        let app = probe(&settings, workspace, || false)?;
                        if let (Some(group), Some(route)) = (&group, &route) {
                            group.select(&route.token)?;
                        }
                        return Ok(app.shared_targets(config_offset, show_incompatible));
                    }
                    Request::Start(_) => {
                        // Prefer the invoking workspace as the initial UI
                        // catalog. A sibling may be the only runnable project.
                        if workspace != &self.workspace
                            && self.settings.catalog(&self.workspace).is_ok()
                        {
                            owner::start(&self.workspace, &self.settings, &self.key)?
                        } else {
                            owner::start(workspace, &settings, &self.key)?
                        }
                    }
                    _ => bail!("Expected a target or start request"),
                },
            };
            transport::request(stream, request, requirements, route)
        })();
        let mut value = match reply {
            Err(error)
                if target
                    && settings.launch.is_none()
                    && project::launch_missing(workspace)
                    && project::has_flutter_pubspec(workspace) =>
            {
                bail!(
                    "{error:#} .vscode/launch.json is missing. {}",
                    super::GUIDANCE
                )
            }
            other => other?,
        };
        if target {
            value["worktrees"] = listing(group.as_ref(), &self.workspace);
        }
        if let Some(token) = token {
            value["worktree"] = json!(token);
        }
        Ok(value)
    }

    fn sessions(&self) -> Result<Value> {
        let mut value = match self.management_connection()? {
            Some(stream) => transport::request(stream, Request::Sessions { id: None }, None, None)?,
            None => json!({"sessions":[]}),
        };
        // A linked client describes its own default workspace, regardless of
        // where the first terminal was opened. Existing sessions retain theirs.
        if value["workspace"].as_str() != self.workspace.to_str() || value["workspace"].is_null() {
            if let Some(obj) = value.as_object_mut() {
                obj.remove("guidance");
            }
            value = catalog_status(
                value,
                &self.workspace,
                &self.settings.path(&self.workspace),
                self.settings.launch.is_some(),
            );
        }
        if self.key != self.workspace {
            match group(&self.settings, &self.workspace) {
                Ok(Some(g)) if g.key() == self.key => {
                    value["worktrees"] = listing(Some(&g), &self.workspace)
                }
                _ => {
                    value["worktree_error"] =
                        json!("The original checkout changed. Existing session IDs still work.")
                }
            }
        } else {
            value["worktrees"] = json!([]);
        }
        Ok(value)
    }
}

fn listing(group: Option<&Group>, default: &Path) -> Value {
    let rows: Vec<_> = group
        .into_iter()
        .flat_map(|group| {
            group.rows().iter().map(move |row| {
                let token = group.selector(row);
                json!({"name":row.name,"root":row.root.to_str(),"workspace":row.workspace.to_str(),
            "default":row.workspace==default, "selector":token.as_ref().ok(),
            "unavailable":token.as_ref().err().map(|e|e.to_string())})
            })
        })
        .collect();
    Value::Array(rows)
}

pub(super) struct Router {
    pub key: PathBuf,
    pub origin: PathBuf,
    pub settings: Settings,
    pub stopping: std::sync::atomic::AtomicBool,
    pub file_backed: Mutex<HashSet<PathBuf>>,
}

pub(super) struct Plan {
    pub config: LaunchConfig,
    pub device: Device,
    pub commands: Vec<RunCommand>,
    pub custom: bool,
}

pub(super) enum Prepared {
    Targets(Value),
    Launch(Box<PreparedLaunch>),
}

pub(super) struct PreparedLaunch {
    catalog: std::sync::Arc<LaunchFile>,
    plan: Plan,
    checkout: Checkout,
    rows: Vec<Checkout>,
    identity: crate::worktree_picker::VerifiedCheckout,
}

impl Router {
    pub fn remember(&self, catalog: &LaunchFile) {
        if !project::is_builtin(catalog) {
            self.file_backed
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(catalog.workspace.clone());
        }
    }

    fn settings_for(&self, workspace: &Path) -> Result<Settings> {
        let mut settings = self.settings.clone();
        if settings.launch.is_some() && self.origin != workspace {
            let path = settings.path(&self.origin);
            let relative = path
                .strip_prefix(&self.origin)
                .context("The explicit launch file is outside the original checkout")?;
            ensure!(
                relative
                    .components()
                    .all(|c| matches!(c, std::path::Component::Normal(_))),
                "The launch path cannot be mapped to another checkout."
            );
            settings.launch = Some(relative.to_owned());
        }
        if settings.launch.is_none()
            && self
                .file_backed
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains(workspace)
        {
            settings.launch = Some(project::LAUNCH_PATH.into());
        }
        Ok(settings)
    }

    /// A terminal joining an owner started in another checkout should
    /// return to its local catalog when the user leaves the live console.
    pub fn viewer(
        &self,
        workspace: &Path,
    ) -> Result<Option<Box<crate::worktree_picker::Prepared>>> {
        if self.origin == workspace {
            return Ok(None);
        }
        let settings = self.settings_for(workspace)?;
        let group = group(&settings, workspace)?
            .context("The requested worktree is no longer available")?;
        ensure!(
            group.key() == self.key,
            "The requested worktree is outside this project."
        );
        let row = group
            .rows()
            .iter()
            .find(|r| r.workspace == workspace)
            .context("Worktree is no longer registered")?;
        let identity = crate::worktree_picker::VerifiedCheckout::from_listing(
            group.validate(row)?,
            group.project(),
            row,
            group.selector(row)?,
        );
        let (launch, tool) = settings.catalog(workspace)?;
        row.validate_paths(project::is_builtin(&launch))?;
        identity.verify(&row.root)?;
        let ipad_runner =
            !settings.no_project_helpers && flimru::tool::has_designed_for_ipad_runner(workspace);
        Ok(Some(Box::new(crate::worktree_picker::Prepared {
            checkout: row.clone(),
            identity,
            launch,
            tool,
            ipad_runner,
        })))
    }

    // All paths, argv and SDK choices are reconstructed by this owner's
    // worker using Git metadata and the owner's launch policy. The client
    // can provide a selector and constraints, never a prepared command.
    pub fn prepare(&self, wire: &mut WireRequest, deadline: Instant) -> Result<()> {
        let Some(dest) = &wire.route else {
            return Ok(());
        };
        let settings = self.settings_for(&dest.workspace)?;
        let group = group(&settings, &dest.workspace)?
            .context("The selected checkout is no longer linked")?;
        ensure!(
            group.key() == self.key,
            "The selected checkout is outside this project."
        );
        let (row, identity) = group.select_validated(&dest.token)?;
        ensure!(
            row.workspace == dest.workspace,
            "Worktree selection changed. Refresh targets."
        );

        if self.origin != dest.workspace {
            row.validate_paths(
                settings.launch.is_none() && project::launch_missing(&row.workspace),
            )?;
        }
        if matches!(wire.request, Request::Sessions { id: None }) {
            // Validate explicit viewer constraints against its own checkout.
            if dest.workspace != self.origin
                && let Some(expected) = wire.requirements.take()
            {
                let (launch, tool) = settings.catalog(&dest.workspace)?;
                let ipad_runner = !settings.no_project_helpers
                    && flimru::tool::has_designed_for_ipad_runner(&dest.workspace);
                owner::Origin::new(launch, tool, ipad_runner).check(expected)?;
            }
            return Ok(());
        }
        ensure!(Instant::now() < deadline, "Worktree verification timed out");
        let app = probe(&settings, &dest.workspace, || {
            self.stopping.load(std::sync::atomic::Ordering::Acquire) || Instant::now() >= deadline
        })?;
        if let Some(expected) = wire.requirements.take() {
            owner::Origin::from_app(&app).check(expected)?;
        }
        let identity = crate::worktree_picker::VerifiedCheckout::from_listing(
            identity,
            group.project(),
            row,
            dest.token.clone(),
        );
        identity.verify(&row.root)?;
        self.remember(&app.launch);
        let prepared = match &mut wire.request {
            Request::Targets {
                config_offset,
                show_incompatible,
                ..
            } => Prepared::Targets(app.shared_targets(*config_offset, *show_incompatible)),
            Request::Start(start) => {
                let plan = app.shared_plan(start.clone())?;
                Prepared::Launch(Box::new(PreparedLaunch {
                    catalog: app.launch.clone(),
                    plan,
                    checkout: row.clone(),
                    rows: group.rows().to_vec(),
                    identity,
                }))
            }
            _ => bail!("Only targets and start accept a worktree"),
        };
        wire.prepared = Some(prepared);
        Ok(())
    }
}

impl Prepared {
    pub fn apply(
        self,
        app: &mut App,
        instance: &str,
        area: ratatui::layout::Size,
        redraw: &mut bool,
    ) -> Result<Value> {
        let PreparedLaunch {
            catalog,
            plan,
            checkout,
            rows,
            identity,
        } = match self {
            Self::Targets(value) => return Ok(value),
            Self::Launch(prepared) => *prepared,
        };
        app.can_start_shared()?;
        let trees = app
            .worktrees
            .as_ref()
            .context("Worktrees are unavailable")?;
        if trees.origin() == checkout.workspace {
            trees.verify_origin()?;
            crate::validate_launch_paths(&checkout, &rows, &plan.config)?;
        } else {
            ensure_sibling_launch(
                &checkout,
                &rows,
                &plan.config,
                None,
                project::is_builtin(&catalog),
            )?;
        }
        let current = project::load(
            &catalog.path,
            &catalog.workspace,
            !project::is_builtin(&catalog),
        )?;
        ensure!(
            &current == catalog.as_ref(),
            "Launch configurations changed. Refresh targets before starting."
        );
        let source = launch_source(&checkout.workspace, Some(&checkout), &plan.config);
        identity.verify(&checkout.root)?;
        let id = app.spawn_runs(
            plan.config,
            vec![plan.device],
            plan.commands,
            source,
            (area.width, area.height),
            LaunchIntent {
                shared: true,
                remember: !plan.custom,
            },
        )?;
        *redraw = true;
        Ok(summary(app.shared_run(id)?, instance))
    }
}
