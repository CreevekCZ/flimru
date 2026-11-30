use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    thread::{self, JoinHandle},
};

use anyhow::{Context, Result};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use flimru::{
    config::LaunchFile,
    config_reload::load_bounded,
    tool::{FlutterTool, has_ownit_helpers},
    worktrees::{Checkout, CheckoutIdentity, Project},
};
use ratatui::{
    Frame,
    layout::{Position, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Clear, Paragraph},
};

use crate::ui::{ACCENT, MUTED, panel};

const QUERY_LIMIT: usize = 512;

pub struct Prepared {
    pub launch: LaunchFile,
    pub tool: FlutterTool,
    pub ownit: bool,
    pub identity: CheckoutIdentity,
}

enum JobResult {
    List(Result<(Project, Vec<Checkout>)>),
    Select {
        ticket: u64,
        result: Result<Box<Prepared>>,
    },
}

#[derive(Default)]
struct Picker {
    ticket: u64,
    selected: usize,
    query: String,
    editing: bool,
    details: bool,
    details_offset: u16,
    loading: bool,
    error: Option<String>,
}

pub struct Worktrees {
    origin: PathBuf,
    origin_launch: PathBuf,
    sdk: Option<PathBuf>,
    fvm: bool,
    helpers: bool,
    pub project: Option<Project>,
    pub active_identity: Option<CheckoutIdentity>,
    recent: HashMap<PathBuf, (String, String)>,
    pub rows: Vec<Checkout>,
    picker: Option<Picker>,
    job: Option<JoinHandle<JobResult>>,
    ticket: u64,
}

impl Worktrees {
    pub fn new(
        origin: PathBuf,
        origin_launch: PathBuf,
        sdk: Option<PathBuf>,
        fvm: bool,
        helpers: bool,
    ) -> Self {
        let mut worktrees = Self {
            origin: origin.clone(),
            origin_launch,
            sdk,
            fvm,
            helpers,
            project: None,
            active_identity: None,
            recent: HashMap::new(),
            rows: vec![],
            picker: None,
            job: None,
            ticket: 0,
        };
        worktrees.refresh(&origin);
        worktrees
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

    pub fn open(&mut self, workspace: &Path) {
        if self.project.is_none() {
            return;
        }
        self.ticket += 1;
        self.picker = Some(Picker {
            ticket: self.ticket,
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
        let from = if workspace.is_dir() {
            workspace.to_owned()
        } else {
            origin.clone()
        };
        let project = self.project.clone();
        self.spawn(move || {
            JobResult::List((|| {
                let project = project.map_or_else(|| Project::detect(&origin, &launch), Ok)?;
                let rows = project.checkouts(&from)?;
                Ok((project, rows))
            })())
        });
    }

    fn spawn(&mut self, run: impl FnOnce() -> JobResult + Send + 'static) {
        match thread::Builder::new()
            .name("flimru-worktrees".into())
            .spawn(run)
        {
            Ok(job) => self.job = Some(job),
            Err(error) => self.set_error(format!("Could not start worktree discovery: {error}")),
        }
    }

    pub fn checkout(&self, workspace: &Path) -> Option<&Checkout> {
        self.rows.iter().find(|row| row.workspace == workspace)
    }

    pub fn set_error(&mut self, message: String) {
        if let Some(picker) = &mut self.picker {
            picker.loading = false;
            picker.error = Some(message);
        }
    }

    pub fn poll(&mut self, workspace: &Path) -> (bool, Option<Prepared>) {
        let Some(job) = self.job.take_if(|job| job.is_finished()) else {
            return (false, None);
        };
        match job.join() {
            Ok(JobResult::List(Ok((project, mut rows)))) => {
                let selected = self.selected_row().map(|entry| entry.root.clone());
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
                let index = selected
                    .and_then(|root| self.visible().iter().position(|row| row.root == root))
                    .unwrap_or(0);
                if let Some(picker) = &mut self.picker {
                    picker.selected = index;
                    picker.error = None;
                }
            }
            Ok(JobResult::List(Err(error))) => self.set_error(format!("{error:#}")),
            Ok(JobResult::Select { ticket, result }) => {
                if self
                    .picker
                    .as_ref()
                    .is_some_and(|picker| picker.ticket == ticket)
                {
                    match result {
                        Ok(prepared) => return (true, Some(*prepared)),
                        Err(error) => self.set_error(format!("{error:#}")),
                    }
                }
            }
            Err(_) => self.set_error("Worktree discovery did not finish. Try Refresh.".into()),
        }
        (true, None)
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
        if checkout.workspace == workspace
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
        let ticket = picker.ticket;
        let sdk = self.sdk.clone();
        let fvm = self.fvm;
        let helpers = self.helpers;
        self.spawn(move || JobResult::Select {
            ticket,
            result: (|| {
                let identity = project.validate(&checkout)?;
                let launch = load_bounded(&checkout.launch, &checkout.workspace)
                    .with_context(|| format!("Check {}", checkout.launch.display()))?;
                let tool = FlutterTool::resolve(&checkout.workspace, sdk.as_deref(), fvm)?;
                let ownit = helpers && has_ownit_helpers(&checkout.workspace);
                Ok(Box::new(Prepared {
                    launch,
                    tool,
                    ownit,
                    identity,
                }))
            })(),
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
                details_max_scroll(picker, row, PickerLayout::new(area).rows)
            });
        let Some(picker) = &mut self.picker else {
            return;
        };
        if picker.loading {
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
        let layout = PickerLayout::new(area);
        let position = Position::new(event.column, event.row);
        let count = self.visible().len();
        let Some(picker) = &mut self.picker else {
            return;
        };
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
        let Some(picker) = &self.picker else { return };
        let layout = PickerLayout::new(frame.area());
        frame.render_widget(Clear, layout.modal);
        frame.render_widget(panel(" Worktrees ".into()), layout.modal);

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
                    Paragraph::new(display_text(error)).style(Style::default().fg(MUTED)),
                    layout.notice,
                );
            } else if self.job.is_some() {
                frame.render_widget(
                    Paragraph::new("Refreshing…").style(Style::default().fg(MUTED)),
                    layout.notice,
                );
            }
            if selected.is_some_and(|row| row.unavailable.is_none()) {
                draw_button(frame, layout.use_worktree, "[Use worktree]", true);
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

impl Drop for Worktrees {
    fn drop(&mut self) {
        if let Some(job) = self.job.take() {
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
    fn new(area: Rect) -> Self {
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
        Self {
            modal,
            filter: line(0, 0, 10),
            refresh: line(0, 11, 11),
            query: line(1, 0, inner.width),
            rows: Rect::new(
                inner.x,
                inner.y.saturating_add(2),
                inner.width,
                inner.height.saturating_sub(4),
            ),
            notice: line(footer.saturating_sub(1), 0, inner.width),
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
    for value in [
        row.name.as_str(),
        row.root.to_string_lossy().as_ref(),
        picker
            .error
            .as_deref()
            .or(row.unavailable)
            .unwrap_or("Use this worktree to load its launch configurations."),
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
    fn compact_picker_can_open_blocked_details_restore_focus_and_cancel() {
        let area = Rect::new(0, 0, 34, 12);
        let layout = PickerLayout::new(area);
        let mut picker = Worktrees {
            origin: "/app".into(),
            origin_launch: "/app/.vscode/launch.json".into(),
            sdk: None,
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
