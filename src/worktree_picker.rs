use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    thread::{self, JoinHandle},
};

use anyhow::{Context, Result};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
#[cfg(unix)]
use flimru::worktree_group::token_for;
use flimru::{
    config::LaunchFile,
    project,
    tool::{FlutterTool, has_designed_for_ipad_runner},
    worktrees::{Checkout, CheckoutIdentity, Project},
};
use ratatui::{
    Frame,
    layout::{Position, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Clear, Paragraph, Wrap},
};

use crate::ui::{ACCENT, MUTED, panel};

const QUERY_LIMIT: usize = 512;

pub struct Prepared {
    pub checkout: Checkout,
    pub launch: LaunchFile,
    pub tool: FlutterTool,
    pub ipad_runner: bool,
    pub identity: VerifiedCheckout,
}

#[cfg(not(unix))]
pub type VerifiedCheckout = CheckoutIdentity;

#[cfg(unix)]
pub struct VerifiedCheckout {
    git: CheckoutIdentity,
    project: Project,
    row: Checkout,
    token: String,
}

#[cfg(unix)]
impl VerifiedCheckout {
    pub fn from_listing(
        git: CheckoutIdentity,
        project: &Project,
        row: &Checkout,
        token: String,
    ) -> Self {
        Self {
            git,
            project: project.clone(),
            row: row.clone(),
            token,
        }
    }

    pub fn verify(&self, root: &Path) -> Result<()> {
        self.git.verify(root)?;
        verify_listed_token(&self.token, token_for(&self.project, &self.row))
    }
}

#[cfg(unix)]
fn verify_listed_token(expected: &str, observed: Result<String>) -> Result<()> {
    let message = "Worktree changed since it was listed";
    anyhow::ensure!(
        observed.context(message)? == expected,
        "{message}. Refresh worktrees and select it again."
    );
    Ok(())
}

struct Listing {
    project: Project,
    rows: Vec<Checkout>,
    #[cfg(unix)]
    tokens: HashMap<PathBuf, String>,
}

enum JobResult {
    List(Result<Listing>),
    OutsideGit,
    Select(Result<Box<Prepared>>),
}

pub enum Poll {
    Idle,
    Updated,
    OutsideGit,
    Prepared(Box<Prepared>),
}

#[derive(Default)]
struct Picker {
    config_name: Option<String>,
    selected: usize,
    query: String,
    editing: bool,
    details: bool,
    details_offset: u16,
    loading: bool,
    resolving_launch: bool,
    error: Option<String>,
}

impl Picker {
    fn layout(&self, area: Rect) -> PickerLayout {
        PickerLayout::new(area, self.error.is_some() && !self.details)
    }
}

pub struct Worktrees {
    origin_identity: Option<WorkspaceIdentity>,
    origin: PathBuf,
    origin_launch: PathBuf,
    sdk: Option<PathBuf>,
    explicit: bool,
    fvm: bool,
    helpers: bool,
    pub project: Option<Project>,
    pub active_identity: Option<VerifiedCheckout>,
    recent: HashMap<PathBuf, (String, String)>,
    pub rows: Vec<Checkout>,
    #[cfg(unix)]
    tokens: HashMap<PathBuf, String>,
    picker: Option<Picker>,
    job: Option<(u64, JoinHandle<JobResult>)>,
    ticket: u64,
}

#[derive(PartialEq, Eq)]
struct WorkspaceIdentity {
    created: Option<std::time::SystemTime>,
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
}

impl WorkspaceIdentity {
    fn read(path: &Path) -> io::Result<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        let meta = fs::metadata(path)?;
        Ok(Self {
            created: meta.created().ok(),
            #[cfg(unix)]
            device: meta.dev(),
            #[cfg(unix)]
            inode: meta.ino(),
        })
    }
}

impl Worktrees {
    pub fn new(
        origin: PathBuf,
        origin_launch: PathBuf,
        sdk: Option<PathBuf>,
        explicit: bool,
        fvm: bool,
        helpers: bool,
    ) -> Self {
        let mut worktrees = Self {
            origin_identity: WorkspaceIdentity::read(&origin).ok(),
            origin: origin.clone(),
            origin_launch,
            sdk,
            explicit,
            fvm,
            helpers,
            project: None,
            active_identity: None,
            recent: HashMap::new(),
            rows: vec![],
            #[cfg(unix)]
            tokens: HashMap::new(),
            picker: None,
            job: None,
            ticket: 0,
        };
        worktrees.refresh(&origin);
        worktrees
    }

    pub fn verify_origin(&self) -> Result<()> {
        anyhow::ensure!(
            self.origin_identity.is_some()
                && self.origin_identity == WorkspaceIdentity::read(&self.origin).ok(),
            "The original workspace moved or was replaced. Stop the old runs before starting from this checkout."
        );
        Ok(())
    }

    #[cfg(unix)]
    pub fn origin_launch(&self) -> &Path {
        &self.origin_launch
    }

    pub fn origin(&self) -> &Path {
        &self.origin
    }

    pub fn recent(&self, workspace: &Path) -> Option<&(String, String)> {
        self.recent.get(workspace)
    }

    pub fn remember(&mut self, workspace: PathBuf, device: String, config: String) {
        self.recent.insert(workspace, (device, config));
    }

    pub fn is_open(&self) -> bool {
        self.picker.is_some()
    }

    pub fn is_resolving_launch(&self) -> bool {
        self.picker
            .as_ref()
            .is_some_and(|picker| picker.resolving_launch)
    }

    pub fn open(&mut self, workspace: &Path) {
        if self.project.is_none() {
            return;
        }
        self.open_picker(workspace, None);
    }

    pub fn open_for_launch(&mut self, workspace: &Path, config_name: &str) {
        self.open_picker(workspace, Some(config_name.to_owned()));
        self.refresh(workspace);
    }

    fn open_picker(&mut self, workspace: &Path, config_name: Option<String>) {
        self.ticket += 1;
        self.picker = Some(Picker {
            resolving_launch: config_name.is_some(),
            config_name,
            selected: self
                .rows
                .iter()
                .position(|row| row.workspace == workspace)
                .unwrap_or(0),
            ..Picker::default()
        });
    }

    fn refresh(&mut self, workspace: &Path) {
        if self.job.is_some() {
            return;
        }
        let origin = self.origin.clone();
        let launch = self.origin_launch.clone();
        let explicit = self.explicit;
        let from = if workspace.is_dir() {
            workspace.to_owned()
        } else {
            origin.clone()
        };
        let project = self.project.clone();
        self.spawn(move || {
            if project.is_none() {
                match has_git_metadata(&origin) {
                    Ok(true) => {}
                    Ok(false) => return JobResult::OutsideGit,
                    Err(error) => return JobResult::List(Err(error)),
                }
            }
            JobResult::List((|| {
                let project = project.map_or_else(
                    || Project::detect_with_launch(&origin, &launch, explicit),
                    Ok,
                )?;
                let rows = project.checkouts(&from)?;
                #[cfg(unix)]
                let (rows, tokens) = {
                    let mut rows = rows;
                    let mut tokens = HashMap::new();
                    for row in rows.iter_mut().filter(|row| row.unavailable.is_none()) {
                        match token_for(&project, row) {
                            Ok(token) => {
                                tokens.insert(row.root.clone(), token);
                            }
                            Err(_) => {
                                row.unavailable =
                                    Some("The workspace no longer belongs to this checkout");
                            }
                        }
                    }
                    (rows, tokens)
                };
                Ok(Listing {
                    project,
                    rows,
                    #[cfg(unix)]
                    tokens,
                })
            })())
        });
    }

    fn spawn(&mut self, run: impl FnOnce() -> JobResult + Send + 'static) {
        match thread::Builder::new()
            .name("flimru-worktrees".into())
            .spawn(run)
        {
            Ok(job) => self.job = Some((self.ticket, job)),
            Err(error) => self.set_error(format!("Could not start worktree discovery: {error}")),
        }
    }

    pub fn checkout(&self, workspace: &Path) -> Option<&Checkout> {
        self.rows.iter().find(|row| row.workspace == workspace)
    }

    pub fn set_error(&mut self, message: String) {
        if let Some(picker) = &mut self.picker {
            picker.loading = false;
            picker.resolving_launch = false;
            picker.error = Some(message);
        }
    }

    pub fn poll(&mut self, workspace: &Path) -> Poll {
        let Some((ticket, job)) = self.job.take_if(|(_, job)| job.is_finished()) else {
            return Poll::Idle;
        };
        let result = job.join();
        let resolving_launch = self.is_resolving_launch();
        if resolving_launch && ticket != self.ticket {
            // A launch must discover destinations after the request, even
            // when it shared the worker slot with an earlier action.
            self.refresh(workspace);
            return Poll::Updated;
        }
        match result {
            Ok(JobResult::List(Ok(Listing {
                project,
                mut rows,
                #[cfg(unix)]
                tokens,
            }))) => {
                let selected = if resolving_launch {
                    None
                } else {
                    self.selected_row().map(|entry| entry.root.clone())
                };
                rows.sort_by(|left, right| {
                    (left.workspace != workspace)
                        .cmp(&(right.workspace != workspace))
                        .then_with(|| left.name.cmp(&right.name))
                        .then_with(|| left.root.cmp(&right.root))
                });
                self.recent
                    .retain(|workspace, _| rows.iter().any(|row| &row.workspace == workspace));
                self.rows = rows;
                self.project = Some(project);
                #[cfg(unix)]
                {
                    self.tokens = tokens;
                }
                let index = selected
                    .and_then(|root| self.visible().iter().position(|row| row.root == root))
                    .unwrap_or(0);
                if let Some(picker) = &mut self.picker {
                    picker.selected = index;
                    picker.error = None;
                }
                if resolving_launch {
                    if let [checkout] = self.rows.as_slice()
                        && checkout.workspace == workspace
                        && checkout.unavailable.is_none()
                    {
                        self.choose(workspace);
                    } else if self.checkout(workspace).is_none() {
                        self.set_error(
                            "The current checkout was not listed. Refresh worktrees.".into(),
                        );
                    } else if let Some(picker) = &mut self.picker {
                        picker.resolving_launch = false;
                    }
                }
            }
            Ok(JobResult::List(Err(error))) => self.set_error(format!("{error:#}")),
            Ok(JobResult::OutsideGit) => return Poll::OutsideGit,
            Ok(JobResult::Select(result)) => {
                if self.is_open() && ticket == self.ticket {
                    match result {
                        Ok(prepared) => return Poll::Prepared(prepared),
                        Err(error) => self.set_error(format!("{error:#}")),
                    }
                }
            }
            Err(_) => self.set_error("Worktree discovery did not finish. Try Refresh.".into()),
        }
        Poll::Updated
    }

    pub fn close(&mut self) {
        self.picker = None;
    }

    fn visible(&self) -> Vec<&Checkout> {
        let query = self
            .picker
            .as_ref()
            .map(|picker| picker.query.to_lowercase())
            .unwrap_or_default();
        self.rows
            .iter()
            .filter(|row| {
                query.is_empty()
                    || row.name.to_lowercase().contains(&query)
                    || row.root.to_string_lossy().to_lowercase().contains(&query)
            })
            .collect()
    }

    fn selected_row(&self) -> Option<&Checkout> {
        self.visible().get(self.picker.as_ref()?.selected).copied()
    }

    fn choose(&mut self, workspace: &Path) {
        if self.job.is_some() {
            return;
        }
        let Some(checkout) = self.selected_row().cloned() else {
            return;
        };
        let Some(picker) = &mut self.picker else {
            return;
        };
        if checkout.unavailable.is_some() {
            picker.details = true;
            return;
        }
        if picker.config_name.is_none()
            && checkout.workspace == workspace
            && (workspace == self.origin
                || self
                    .active_identity
                    .as_ref()
                    .is_some_and(|identity| identity.verify(&checkout.root).is_ok()))
        {
            self.close();
            return;
        }
        let Some(project) = self.project.clone() else {
            return;
        };
        picker.loading = true;
        picker.error = None;
        let sdk = self.sdk.clone();
        let explicit = self.explicit;
        let fvm = self.fvm;
        let helpers = self.helpers;
        #[cfg(unix)]
        let token = self.tokens.get(&checkout.root).cloned();
        self.spawn(move || {
            JobResult::Select((|| {
                // Sample before Git validation while preserving the original
                // membership and branch errors when both checks fail.
                #[cfg(unix)]
                let observed = token_for(&project, &checkout);
                let identity = project.validate(&checkout)?;
                #[cfg(unix)]
                let identity = {
                    let token =
                        token.context("No identity for this checkout. Refresh worktrees.")?;
                    verify_listed_token(&token, observed)?;
                    VerifiedCheckout::from_listing(identity, &project, &checkout, token)
                };
                let launch = project::load(&checkout.launch, &checkout.workspace, explicit)
                    .with_context(|| format!("Check {}", checkout.launch.display()))?;
                if checkout.root != project.origin {
                    checkout.validate_paths(project::is_builtin(&launch))?;
                }
                let tool = FlutterTool::resolve(&checkout.workspace, sdk.as_deref(), fvm)?;
                let ipad_runner = helpers && has_designed_for_ipad_runner(&checkout.workspace);
                identity.verify(&checkout.root)?;
                Ok(Box::new(Prepared {
                    checkout,
                    launch,
                    tool,
                    ipad_runner,
                    identity,
                }))
            })())
        });
    }

    pub fn paste(&mut self, text: &str) {
        if let Some(picker) = &mut self.picker
            && picker.editing
        {
            let remaining = QUERY_LIMIT.saturating_sub(picker.query.chars().count());
            picker
                .query
                .extend(text.chars().filter(|c| !c.is_control()).take(remaining));
            picker.selected = 0;
        }
    }

    pub fn key(&mut self, key: KeyEvent, workspace: &Path, area: Rect) {
        let visible = self.visible();
        let count = visible.len();
        let max_scroll = self
            .picker
            .as_ref()
            .filter(|picker| picker.details)
            .and_then(|picker| visible.get(picker.selected).map(|row| (picker, *row)))
            .map_or(0, |(picker, row)| {
                details_max_scroll(picker, row, picker.layout(area).rows)
            });
        let Some(picker) = &mut self.picker else {
            return;
        };
        if picker.resolving_launch || picker.loading {
            if key.code == KeyCode::Esc {
                self.close();
            }
            return;
        }
        if picker.details {
            picker.details_offset = picker.details_offset.min(max_scroll);
            match key.code {
                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('i') => {
                    picker.details = false;
                    picker.details_offset = 0;
                }
                KeyCode::Up => picker.details_offset = picker.details_offset.saturating_sub(1),
                KeyCode::Down => {
                    picker.details_offset = picker.details_offset.saturating_add(1).min(max_scroll);
                }
                KeyCode::Home => picker.details_offset = 0,
                _ => {}
            }
            return;
        }
        if picker.editing {
            match key.code {
                KeyCode::Enter => picker.editing = false,
                KeyCode::Esc => {
                    picker.editing = false;
                    picker.query.clear();
                    picker.selected = 0;
                }
                KeyCode::Backspace => {
                    picker.query.pop();
                    picker.selected = 0;
                }
                KeyCode::Char(character)
                    if !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                        && !character.is_control()
                        && picker.query.chars().count() < QUERY_LIMIT =>
                {
                    picker.query.push(character);
                    picker.selected = 0;
                }
                _ => {}
            }
            return;
        }
        match key.code {
            KeyCode::Esc => self.close(),
            KeyCode::Enter => self.choose(workspace),
            KeyCode::Up | KeyCode::Char('k') => picker.selected = picker.selected.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => {
                picker.selected = (picker.selected + 1).min(count.saturating_sub(1))
            }
            KeyCode::Home => picker.selected = 0,
            KeyCode::End => picker.selected = count.saturating_sub(1),
            KeyCode::Char('/') => picker.editing = true,
            KeyCode::Char('i') if count > 0 => picker.details = true,
            KeyCode::Char('r') => self.refresh(workspace),
            _ => {}
        }
    }

    pub fn mouse(&mut self, event: MouseEvent, area: Rect, workspace: &Path) {
        if area.width < 34 || area.height < 12 {
            return;
        }
        let position = Position::new(event.column, event.row);
        let count = self.visible().len();
        let Some(picker) = &mut self.picker else {
            return;
        };
        if picker.resolving_launch {
            return;
        }
        let layout = picker.layout(area);
        if !layout.modal.contains(position) {
            return;
        }
        let key = match event.kind {
            MouseEventKind::ScrollUp => KeyCode::Up,
            MouseEventKind::ScrollDown => KeyCode::Down,
            MouseEventKind::Down(MouseButton::Left) if layout.cancel.contains(position) => {
                KeyCode::Esc
            }
            MouseEventKind::Down(MouseButton::Left) if picker.loading || picker.details => return,
            MouseEventKind::Down(MouseButton::Left) if layout.filter.contains(position) => {
                if picker.editing {
                    KeyCode::Enter
                } else {
                    KeyCode::Char('/')
                }
            }
            MouseEventKind::Down(MouseButton::Left) if layout.refresh.contains(position) => {
                picker.editing = false;
                KeyCode::Char('r')
            }
            MouseEventKind::Down(MouseButton::Left) if layout.use_worktree.contains(position) => {
                KeyCode::Enter
            }
            MouseEventKind::Down(MouseButton::Left) if layout.details.contains(position) => {
                picker.editing = false;
                KeyCode::Char('i')
            }
            MouseEventKind::Down(MouseButton::Left) if layout.rows.contains(position) => {
                let index = first_row(picker.selected, layout.rows.height)
                    + usize::from(event.row.saturating_sub(layout.rows.y));
                if index < count {
                    picker.selected = index;
                    picker.editing = false;
                }
                return;
            }
            _ => return,
        };
        self.key(KeyEvent::new(key, KeyModifiers::NONE), workspace, area);
    }

    pub fn draw(&self, frame: &mut Frame, workspace: &Path, runs: &[crate::runs::Run]) {
        let Some(picker) = self
            .picker
            .as_ref()
            .filter(|picker| !picker.resolving_launch)
        else {
            return;
        };
        let layout = picker.layout(frame.area());
        frame.render_widget(Clear, layout.modal);
        let title = match &picker.config_name {
            Some(config_name) => {
                let full = format!(" Run in worktree · {} ", display_text(config_name));
                if Span::raw(&full).width() <= usize::from(layout.modal.width.saturating_sub(2)) {
                    full
                } else {
                    " Run in worktree ".into()
                }
            }
            None => " Worktrees ".into(),
        };
        frame.render_widget(panel(title), layout.modal);

        let selected = self.selected_row();
        if picker.details {
            if let Some(row) = selected {
                let lines = details_lines(picker, row, layout.rows.width);
                let max_scroll = max_scroll(lines.len(), layout.rows.height);
                frame.render_widget(
                    Paragraph::new(lines).scroll((picker.details_offset.min(max_scroll), 0)),
                    layout.rows,
                );
            }
        } else if picker.loading {
            let name = selected.map_or_else(|| "worktree".into(), |row| display_text(&row.name));
            frame.render_widget(Paragraph::new(format!("Loading {name}…")), layout.rows);
        } else if self.job.is_some() && self.rows.is_empty() {
            frame.render_widget(Paragraph::new("Finding worktrees…"), layout.rows);
        } else {
            draw_button(
                frame,
                layout.filter,
                if picker.editing {
                    "[Apply ↵]"
                } else {
                    "[Filter /]"
                },
                picker.editing,
            );
            draw_button(frame, layout.refresh, "[Refresh r]", false);
            if !picker.query.is_empty() || picker.editing {
                frame.render_widget(
                    Paragraph::new(format!(
                        "/ {}{}",
                        picker.query,
                        if picker.editing { "▏" } else { "" }
                    )),
                    layout.query,
                );
            }
            let rows = self.visible();
            let first = first_row(picker.selected, layout.rows.height);
            if rows.is_empty() {
                frame.render_widget(Paragraph::new("No matching worktrees"), layout.rows);
            }
            for (index, row) in rows
                .into_iter()
                .enumerate()
                .skip(first)
                .take(layout.rows.height.into())
            {
                let chosen = index == picker.selected;
                let marker = if chosen { "›" } else { " " };
                let state = if row.workspace == workspace {
                    " · Current"
                } else {
                    ""
                };
                let warning = row
                    .unavailable
                    .map_or(String::new(), |reason| format!(" · {reason}"));
                let active = runs
                    .iter()
                    .filter(|run| {
                        run.session.is_some()
                            && run
                                .launch_source
                                .as_ref()
                                .is_some_and(|source| source.workspace == row.workspace)
                    })
                    .count();
                let running = if active > 0 {
                    format!(" · {active} running")
                } else {
                    String::new()
                };
                let path = if layout.rows.width >= 54 {
                    format!(" · {}", display_text(&row.root.to_string_lossy()))
                } else {
                    String::new()
                };
                let label = format!(
                    "{marker} {}{state}{running}{warning}{path}",
                    display_text(&row.name)
                );
                let area = Rect::new(
                    layout.rows.x,
                    layout.rows.y + (index - first) as u16,
                    layout.rows.width,
                    1,
                );
                let style = if chosen {
                    Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                };
                frame.render_widget(Paragraph::new(Span::styled(label, style)), area);
            }
            if let Some(error) = &picker.error {
                frame.render_widget(
                    Paragraph::new(display_text(error))
                        .wrap(Wrap { trim: true })
                        .style(Style::default().fg(MUTED)),
                    layout.notice,
                );
            } else if self.job.is_some() {
                frame.render_widget(
                    Paragraph::new("Refreshing…").style(Style::default().fg(MUTED)),
                    layout.notice,
                );
            }
            if self.job.is_none() && selected.is_some_and(|row| row.unavailable.is_none()) {
                let label = if picker.config_name.is_some() {
                    "[Run]"
                } else {
                    "[Use worktree]"
                };
                draw_button(frame, layout.use_worktree, label, true);
            }
            draw_button(frame, layout.details, "[Details i]", false);
        }

        draw_button(
            frame,
            layout.cancel,
            if picker.details && layout.cancel.width >= 10 {
                "[Back Esc]"
            } else if picker.details {
                "[Back]"
            } else {
                "[Esc]"
            },
            false,
        );
    }
}

fn has_git_metadata(workspace: &Path) -> Result<bool> {
    for ancestor in workspace.ancestors() {
        match fs::symlink_metadata(ancestor.join(".git")) {
            Ok(_) => return Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error).context("Could not check for Git metadata"),
        }
    }
    Ok(false)
}

impl Drop for Worktrees {
    fn drop(&mut self) {
        if let Some((_, job)) = self.job.take() {
            let _ = job.join();
        }
    }
}

struct PickerLayout {
    modal: Rect,
    filter: Rect,
    refresh: Rect,
    query: Rect,
    rows: Rect,
    notice: Rect,
    use_worktree: Rect,
    details: Rect,
    cancel: Rect,
}

impl PickerLayout {
    fn new(area: Rect, showing_error: bool) -> Self {
        let width = area.width.min(72);
        let height = area.height.min(18);
        let modal = Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 2,
            width,
            height,
        );
        let inner = panel(String::new()).inner(modal);
        let line = |row, x: u16, columns: u16| {
            Rect::new(
                inner.x + x.min(inner.width),
                inner.y + row,
                columns.min(inner.width.saturating_sub(x)),
                1,
            )
        };
        let footer = inner.height.saturating_sub(1);
        let notice = footer.saturating_sub(if showing_error { 3 } else { 1 });
        Self {
            modal,
            filter: line(0, 0, 10),
            refresh: line(0, 11, 11),
            query: line(1, 0, inner.width),
            rows: Rect::new(
                inner.x,
                inner.y.saturating_add(2),
                inner.width,
                notice.saturating_sub(2),
            ),
            notice: Rect::new(inner.x, inner.y + notice, inner.width, footer - notice),
            use_worktree: line(footer, 0, 14),
            details: line(footer, 15, 11),
            cancel: line(
                footer,
                if inner.width >= 36 {
                    inner.width - 10
                } else {
                    26
                },
                10,
            ),
        }
    }
}

fn first_row(selected: usize, height: u16) -> usize {
    selected.saturating_sub(usize::from(height.saturating_sub(1)))
}

pub fn display_text(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { '�' } else { c })
        .collect()
}

fn details_lines(picker: &Picker, row: &Checkout, width: u16) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    if width == 0 {
        return lines;
    }
    let hint = if picker.config_name.is_some() {
        "Run the chosen configuration in this worktree."
    } else {
        "Use this worktree to load its launch configurations."
    };
    for value in [
        row.name.as_str(),
        row.root.to_string_lossy().as_ref(),
        picker.error.as_deref().or(row.unavailable).unwrap_or(hint),
    ] {
        let display = display_text(value);
        let mut line = String::new();
        let mut columns = 0;
        for grapheme in Span::raw(&display).styled_graphemes(Style::default()) {
            let cell_width = Span::raw(grapheme.symbol).width();
            if !line.is_empty() && columns + cell_width > usize::from(width) {
                lines.push(Line::raw(std::mem::take(&mut line)));
                columns = 0;
            }
            line.push_str(grapheme.symbol);
            columns += cell_width;
        }
        lines.push(Line::raw(line));
    }
    lines
}

fn max_scroll(lines: usize, height: u16) -> u16 {
    lines
        .saturating_sub(usize::from(height))
        .min(usize::from(u16::MAX)) as u16
}

fn details_max_scroll(picker: &Picker, row: &Checkout, area: Rect) -> u16 {
    max_scroll(details_lines(picker, row, area.width).len(), area.height)
}

fn draw_button(frame: &mut Frame, area: Rect, label: &str, emphasized: bool) {
    let style = Style::default().fg(if emphasized { ACCENT } else { MUTED });
    frame.render_widget(Paragraph::new(label).style(style), area);
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn worktree_launch_rechecks_earlier_discovery_and_surfaces_errors() {
        use std::time::{Duration, Instant};

        let folder = tempfile::tempdir().unwrap();
        let workspace = folder.path().canonicalize().unwrap();
        let mut worktrees = Worktrees::new(
            workspace.clone(),
            workspace.join(".vscode/launch.json"),
            None,
            false,
            false,
            false,
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while !worktrees.job.as_ref().unwrap().1.is_finished() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        fs::write(workspace.join(".git"), "gitdir: missing\n").unwrap();
        worktrees.open_for_launch(&workspace, "Demo");
        while worktrees.is_resolving_launch() {
            assert!(!matches!(worktrees.poll(&workspace), Poll::OutsideGit));
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        assert!(worktrees.is_open());
        assert!(
            worktrees
                .picker
                .as_ref()
                .and_then(|picker| picker.error.as_ref())
                .is_some_and(|error| error.contains("Git rev-parse --show-toplevel failed"))
        );
    }

    #[test]
    fn compact_picker_can_open_blocked_details_restore_focus_and_cancel() {
        let area = Rect::new(0, 0, 34, 12);
        let layout = PickerLayout::new(area, false);
        let mut picker = Worktrees {
            origin_identity: None,
            origin: "/app".into(),
            origin_launch: "/app/.vscode/launch.json".into(),
            sdk: None,
            explicit: false,
            fvm: false,
            helpers: true,
            project: None,
            active_identity: None,
            recent: HashMap::new(),
            rows: vec![Checkout {
                root: "/missing".into(),
                workspace: "/missing".into(),
                launch: "/missing/.vscode/launch.json".into(),
                name: "feature/日本語".into(),
                unavailable: Some("No launch file"),
            }],
            #[cfg(unix)]
            tokens: HashMap::new(),
            picker: Some(Picker::default()),
            job: None,
            ticket: 0,
        };
        let current_workspace = Path::new("/app");
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        terminal
            .draw(|frame| picker.draw(frame, current_workspace, &[]))
            .unwrap();
        assert_eq!(
            terminal.backend().buffer()[(1, layout.rows.y)].symbol(),
            "›"
        );
        assert_eq!(
            terminal.backend().buffer()[(layout.details.x, layout.details.y)].symbol(),
            "["
        );
        picker.key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            current_workspace,
            area,
        );
        assert!(picker.picker.as_ref().unwrap().details);
        for _ in 0..10 {
            picker.key(
                KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
                current_workspace,
                area,
            );
        }
        assert_eq!(picker.picker.as_ref().unwrap().details_offset, 0);
        terminal
            .draw(|frame| picker.draw(frame, current_workspace, &[]))
            .unwrap();
        let footer: String = (layout.cancel.left()..layout.cancel.right())
            .map(|col| terminal.backend().buffer()[(col, layout.cancel.y)].symbol())
            .collect();
        assert_eq!(footer, "[Back]");
        let click_cancel = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: layout.cancel.x,
            row: layout.cancel.y,
            modifiers: KeyModifiers::NONE,
        };
        picker.mouse(click_cancel, area, current_workspace);
        assert_eq!(picker.selected_row().unwrap().name, "feature/日本語");
        assert!(!picker.picker.as_ref().unwrap().details);
        picker.mouse(click_cancel, area, current_workspace);
        assert!(!picker.is_open());
    }
}
