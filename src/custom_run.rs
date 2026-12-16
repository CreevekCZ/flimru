//! A one-off Flutter launch. The editor never mutates
//! the catalog or accepts shell commands or arbitrary Flutter arguments.
use crate::{App, Page, export_dialog::input_window, ui};
use anyhow::{Context, Result, bail, ensure};
use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEventKind};
use flimru::{availability, project};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Style},
    widgets::{Clear, Paragraph, Wrap},
};

const MODES: [&str; 3] = ["debug", "profile", "release"];
const MAX_BYTES: usize = 4096;

#[derive(Default)]
struct Input {
    text: String,
    cursor: usize,
    rejected: bool,
}

impl Input {
    fn insert(&mut self, text: &str) {
        // Never reinterpret a pasted value by stripping or truncating it.
        self.rejected = self.text.len().saturating_add(text.len()) > MAX_BYTES
            || text.chars().any(char::is_control);
        if !self.rejected {
            self.text.insert_str(self.cursor, text);
            self.cursor += text.len();
        }
    }

    fn key(&mut self, key: KeyEvent) {
        let before = self.text.floor_char_boundary(self.cursor.saturating_sub(1));
        let after = self.text.ceil_char_boundary(self.cursor + 1);
        match key.code {
            KeyCode::Left => self.cursor = before,
            KeyCode::Right => self.cursor = after,
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.text.len(),
            KeyCode::Backspace => {
                self.text.drain(before..self.cursor);
                self.cursor = before;
                self.rejected = false;
            }
            KeyCode::Delete => {
                self.text.drain(self.cursor..after);
                self.rejected = false;
            }
            KeyCode::Char('u') if key.modifiers == KeyModifiers::CONTROL => *self = Self::default(),
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.insert(c.encode_utf8(&mut [0; 4]));
            }
            _ => {}
        }
    }
}

#[derive(Default)]
pub(super) struct Dialog {
    entry: Input,
    flavor: Input,
    field: usize,
    mode: usize,
    error: Option<String>,
}

enum Action {
    Stay,
    Launch,
    Cancel,
}

impl Dialog {
    fn input(&mut self) -> Option<&mut Input> {
        match self.field {
            0 => Some(&mut self.entry),
            2 => Some(&mut self.flavor),
            _ => None,
        }
    }

    pub(super) fn paste(&mut self, text: &str) {
        self.error = None;
        if let Some(input) = self.input() {
            input.insert(text);
        }
    }

    fn bounds(area: Rect) -> Rect {
        let width = area.width.min(78);
        let height = area.height.min(14);
        Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 2,
            width,
            height,
        )
    }

    fn event(&mut self, event: Event, area: Rect) -> Action {
        if matches!(event, Event::Key(key) if key.code == KeyCode::Esc) {
            return Action::Cancel;
        }
        // Do not submit a hidden form when the terminal shrinks.
        if area.width < 34 || area.height < 12 {
            return Action::Stay;
        }
        match event {
            Event::Key(key) => {
                self.error = None;
                match key.code {
                    KeyCode::Enter if key.modifiers.is_empty() => return Action::Launch,
                    KeyCode::Tab | KeyCode::Down => self.field = (self.field + 1) % 3,
                    KeyCode::BackTab | KeyCode::Up => self.field = (self.field + 2) % 3,
                    KeyCode::Right | KeyCode::Char(' ') if self.field == 1 => {
                        self.mode = (self.mode + 1) % MODES.len()
                    }
                    KeyCode::Left if self.field == 1 => {
                        self.mode = (self.mode + MODES.len() - 1) % MODES.len()
                    }
                    _ => {
                        if let Some(input) = self.input() {
                            input.key(key);
                        }
                    }
                }
            }
            Event::Mouse(mouse) if mouse.kind == MouseEventKind::Down(MouseButton::Left) => {
                let bounds = Self::bounds(area);
                if bounds.contains((mouse.column, mouse.row).into()) {
                    let x = mouse.column.saturating_sub(bounds.x + 2);
                    let row = mouse.row - bounds.y;
                    if (3..=5).contains(&row) {
                        self.field = usize::from(row - 3);
                        self.error = None;
                        if self.field == 1 {
                            self.mode = (self.mode + 1) % MODES.len();
                        }
                    } else if row == bounds.height - 2 && mouse.column >= bounds.x + 2 {
                        return match x {
                            0..=12 => Action::Launch,
                            15..=28 => Action::Cancel,
                            _ => Action::Stay,
                        };
                    }
                }
            }
            _ => {}
        }
        Action::Stay
    }

    pub(super) fn draw(&self, frame: &mut Frame, app: &App) {
        let area = Self::bounds(frame.area());
        let row = |index, height| Rect::new(area.x + 2, area.y + index, area.width - 4, height);
        let muted = Style::default().fg(ui::MUTED);
        let accent = Style::default().fg(ui::ACCENT);
        frame.render_widget(Clear, area);
        frame.render_widget(
            ui::panel(" Custom run · one time ".into()).border_style(accent),
            area,
        );
        let workspace = app.launch.workspace.to_string_lossy();
        let checkout = app
            .active_checkout()
            .map_or(workspace.as_ref(), |checkout| &checkout.name);
        let workspace = crate::worktree_picker::display_text(checkout);
        let (workspace, _) =
            input_window(&workspace, workspace.len(), usize::from(row(1, 1).width));
        frame.render_widget(Paragraph::new(workspace).style(muted), row(1, 1));
        let targets = app.targets();
        let target = match targets.as_slice() {
            [device] => device.name.clone(),
            _ => format!("{} selected devices", targets.len()),
        };
        frame.render_widget(Paragraph::new(target).style(muted), row(2, 1));
        for (index, label, input) in [
            (0, "Entry", Some(&self.entry)),
            (1, "Mode", None),
            (2, "Flavor", Some(&self.flavor)),
        ] {
            let line = row(3 + index as u16, 1);
            let active = index == self.field;
            frame.render_widget(
                Paragraph::new(label).style(if active { accent.bold() } else { muted }),
                line,
            );
            let field = Rect::new(line.x + 8, line.y, line.width - 8, 1);
            let text = if let Some(input) = input {
                let (visible, cursor) =
                    input_window(&input.text, input.cursor, usize::from(field.width));
                if active && !app.quit_confirmation {
                    frame.set_cursor_position((field.x + cursor as u16, field.y));
                }
                if index == 2 && !active && visible.is_empty() {
                    "optional".to_owned()
                } else {
                    visible
                }
            } else {
                format!("‹ {} ›", MODES[self.mode])
            };
            let style = if active {
                accent.bg(Color::Rgb(34, 64, 78))
            } else {
                Style::default()
            };
            frame.render_widget(Paragraph::new(text).style(style), field);
        }
        let warning = if self.entry.rejected {
            Some("Entry rejected. Use one line of up to 4096 bytes.")
        } else if self.flavor.rejected {
            Some("Flavor rejected. Use one line of up to 4096 bytes.")
        } else if targets
            .iter()
            .any(|target| !target.modes.supports(MODES[self.mode]))
        {
            Some("This target only supports debug mode. Change the mode or device.")
        } else {
            self.error.as_deref()
        };
        let hint = if self.field == 1 {
            "← → change mode"
        } else {
            "Ctrl+u clear · ← → edit"
        };
        frame.render_widget(
            Paragraph::new(warning.unwrap_or(
                "Use a relative Dart path. Leave flavor blank for the project default.",
            ))
            .style(if warning.is_some() {
                Style::default().fg(Color::Yellow)
            } else {
                muted
            })
            .wrap(Wrap { trim: true }),
            row(6, area.height - 9),
        );
        let hint = if area.width < 44 {
            if self.field == 1 {
                "Tab next · ← → change mode"
            } else {
                "Tab next · Ctrl+u clear"
            }
            .to_owned()
        } else {
            format!("Tab next field · {hint}")
        };
        frame.render_widget(Paragraph::new(hint).style(muted), row(area.height - 3, 1));
        frame.render_widget(
            Paragraph::new("[ Enter run ]  [ Esc cancel ]").style(accent.bold()),
            row(area.height - 2, 1),
        );
    }
}

impl App {
    pub(super) fn open_custom_run(&mut self) {
        if self.page != Page::Configs || self.targets().is_empty() {
            self.status = "Choose a device before opening a custom run.".into();
            return;
        }
        self.top_focus = None;
        self.searching = false;
        let mut dialog = Dialog::default();
        dialog.entry.insert("lib/main.dart");
        self.custom_run = Some(dialog);
    }

    pub(super) fn custom_event(&mut self, event: Event, area: Rect) {
        let Some(mut dialog) = self.custom_run.take() else {
            return;
        };
        match dialog.event(event, area) {
            Action::Cancel => return,
            Action::Launch if !dialog.entry.rejected && !dialog.flavor.rejected => {
                match self.start_custom(&dialog, area) {
                    Ok(()) => return,
                    Err(error) => dialog.error = Some(format!("{error:#}")),
                }
            }
            _ => {}
        }
        self.custom_run = Some(dialog);
    }

    fn start_custom(&mut self, dialog: &Dialog, area: Rect) -> Result<()> {
        if let Some(message) = self.reload_run_guard() {
            bail!("{message}");
        }
        if let Some(error) = self.reload_error {
            bail!("{error} Repair the launch file and reload.");
        }
        let launch = project::custom(
            &self.launch.workspace,
            &dialog.entry.text,
            MODES[dialog.mode],
            (!dialog.flavor.text.is_empty()).then_some(dialog.flavor.text.as_str()),
        )?;
        let entry = launch.entries.first().context("Missing custom entry")?;
        let targets = self.targets();
        let assessment =
            availability::assess(&launch, entry, &self.tool, &targets, self.ipad_runner);
        if let Some(reason) = assessment.reasons.first() {
            bail!("{}", reason.display());
        }
        ensure!(assessment.runnable(), "Select a target first.");
        let devices = targets.into_iter().cloned().collect();
        if let Some(worktrees) = &mut self.worktrees {
            worktrees.open_for_launch(&self.launch.workspace, &entry.name);
            self.pending_worktree_launch = Some(crate::PendingWorktreeLaunch {
                catalog: std::sync::Arc::new(launch),
                source_index: 0,
                devices,
                flavor: (!dialog.flavor.text.is_empty()).then(|| dialog.flavor.text.clone()),
            });
            return Ok(());
        }
        let config = launch
            .configurations
            .into_iter()
            .next()
            .context("Missing custom configuration")?;
        self.launch_custom(
            config,
            devices,
            assessment.plans,
            (area.width, area.height),
            false,
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flimru::device::{Device, DeviceModes};
    use ratatui::{Terminal, backend::TestBackend};
    use std::{fs, sync::Arc};

    fn fixture() -> (tempfile::TempDir, App) {
        let directory = tempfile::tempdir().unwrap();
        let workspace = directory.path().canonicalize().unwrap();
        fs::write(
            workspace.join("pubspec.yaml"),
            "name: example\ndependencies:\n  flutter:\n    sdk: flutter\n",
        )
        .unwrap();
        fs::create_dir(workspace.join("lib")).unwrap();
        fs::write(workspace.join("lib/staging.dart"), "void main() {}\n").unwrap();
        let mut app = crate::tests::app();
        app.ipad_runner = false;
        app.tool.workspace = workspace.clone();
        app.launch = Arc::new(
            project::load(&workspace.join(".vscode/launch.json"), &workspace, false).unwrap(),
        );
        app.page = Page::Configs;
        app.selected_device = Some(Device {
            id: "phone".into(),
            name: "Test phone".into(),
            platform: "android".into(),
            modes: DeviceModes::Unrestricted,
            available: true,
            favorite: false,
        });
        (directory, app)
    }

    fn key(app: &mut App, code: KeyCode) {
        assert!(
            !app.key(KeyEvent::new(code, KeyModifiers::NONE), 80, 24)
                .unwrap()
        );
    }

    fn clear_field(app: &mut App) {
        app.key(
            KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL),
            80,
            24,
        )
        .unwrap();
    }

    fn render(app: &mut App, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect()
    }

    #[test]
    fn new_default_entry_selects_debug_and_keeps_unavailable_modes_visible() {
        use flimru::config_reload::{ReloadResult, ReloadSource};
        let (_dir, mut app) = fixture();
        app.saved.last_config = Some("Release".into());
        let mut phone = app.selected_device.clone().unwrap();
        phone.modes = DeviceModes::DebugOnly;
        app.discovered = vec![phone.clone()];
        app.selected_device = Some(phone);
        app.merge();
        assert!(render(&mut app, 80, 24).contains("No launch.json"));
        let workspace = app.launch.workspace.clone();
        fs::write(workspace.join("lib/main.dart"), "void main() {}\n").unwrap();
        app.apply_config_reload(ReloadResult {
            generation: 1,
            source: ReloadSource::Automatic,
            result: project::load(&app.launch.path, &workspace, false),
        });
        app.settle_availability();
        assert_eq!(app.selected_config_source(), Some(0));
        key(&mut app, KeyCode::Esc);
        app.show_unavailable = false;
        key(&mut app, KeyCode::Enter);
        app.settle_availability();
        assert_eq!(app.page, Page::Configs);
        assert_eq!(app.selected_config_source(), Some(0));
        assert_eq!(app.visible_entries().len(), 3);
        assert_eq!(app.availability_counts(), (1, 2, 0));
        let screen = render(&mut app, 80, 24);
        for label in ["Debug", "Profile", "Release", "blocked · mode"] {
            assert!(screen.contains(label), "{label}: {screen}");
        }
        key(&mut app, KeyCode::Down);
        key(&mut app, KeyCode::Enter);
        assert!(app.diagnostics_open && app.runs.is_empty());
        assert!(app.diagnostics_lines().join(" ").contains("debug mode"));
    }

    #[test]
    fn modal_supports_custom_only_projects_and_consumes_editing_and_hidden_input() {
        let (_dir, mut app) = fixture();
        assert!(app.launch.entries.is_empty());
        assert!(render(&mut app, 80, 24).contains("custom run"));
        assert!(
            ui::available_actions(&app)
                .iter()
                .any(|item| item.action == ui::MouseAction::CustomRun)
        );
        app.activate(ui::MouseAction::CustomRun, Rect::new(0, 0, 80, 24))
            .unwrap();
        for (width, height) in [(34, 12), (80, 24)] {
            let frame = render(&mut app, width, height);
            for text in [
                "Custom run",
                "Test phone",
                "lib/main.dart",
                "debug",
                "Flavor",
                "Enter run",
                "Esc cancel",
            ] {
                assert!(frame.contains(text), "{text}: {frame}");
            }
        }
        clear_field(&mut app);
        app.paste("lib/界staging.dart");
        key(&mut app, KeyCode::Home);
        for _ in 0..4 {
            key(&mut app, KeyCode::Right);
        }
        key(&mut app, KeyCode::Delete);
        let dialog = app.custom_run.as_ref().unwrap();
        assert_eq!(dialog.entry.text, "lib/staging.dart");
        app.paste("bad\npath");
        key(&mut app, KeyCode::Enter);
        assert!(render(&mut app, 34, 12).contains("Entry rejected"));
        clear_field(&mut app);
        app.paste("lib/staging.dart");
        app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), 20, 6)
            .unwrap();
        assert!(app.custom_run.as_ref().unwrap().error.is_none());
        app.key(
            KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL),
            80,
            24,
        )
        .unwrap();
        app.paste("ignored");
        key(&mut app, KeyCode::Esc);
        assert_eq!(
            app.custom_run.as_ref().unwrap().entry.text,
            "lib/staging.dart"
        );
        key(&mut app, KeyCode::Esc);
        assert!(app.custom_run.is_none());
        assert!(app.runs.is_empty());
        assert_eq!(app.page, Page::Configs);
    }

    #[cfg(unix)]
    #[test]
    fn custom_run_uses_the_same_preflight_and_planner_without_changing_the_catalog() {
        use std::{
            os::unix::fs::PermissionsExt,
            time::{Duration, Instant},
        };
        let (directory, mut app) = fixture();
        let executable = directory.path().join("fake-flutter");
        fs::write(
            &executable,
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > args\nmv args done\n",
        )
        .unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
        app.tool.executable = executable;
        app.saved.last_config = Some("Previous".into());
        let catalog = Arc::clone(&app.launch);
        key(&mut app, KeyCode::Char('o'));
        key(&mut app, KeyCode::Enter);
        assert!(app.custom_run.as_ref().unwrap().error.is_some()); // No lib/main.dart.
        clear_field(&mut app);
        app.paste("lib/staging.dart");
        key(&mut app, KeyCode::Tab);
        key(&mut app, KeyCode::Left);
        app.selected_device.as_mut().unwrap().modes = DeviceModes::DebugOnly;
        assert!(render(&mut app, 80, 24).contains("only supports debug"));
        key(&mut app, KeyCode::Enter);
        assert!(app.custom_run.as_ref().unwrap().error.is_some());
        app.selected_device.as_mut().unwrap().modes = DeviceModes::Unrestricted;
        key(&mut app, KeyCode::Tab);
        app.paste("--bad");
        key(&mut app, KeyCode::Enter);
        assert!(app.custom_run.as_ref().unwrap().error.is_some());
        assert!(app.runs.is_empty());
        clear_field(&mut app);
        app.paste("staging");
        key(&mut app, KeyCode::Enter);
        assert_eq!(app.page, Page::Console);
        assert!(app.custom_run.is_none());
        assert_eq!(app.runs[0].flavor.as_deref(), Some("staging"));
        assert_eq!(app.saved.last_config.as_deref(), Some("Previous"));
        assert!(Arc::ptr_eq(&catalog, &app.launch));
        let done = directory.path().join("done");
        let deadline = Instant::now() + Duration::from_secs(3);
        while !done.exists() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        let args = fs::read_to_string(done).unwrap();
        assert!(args.contains("--device-id\nphone\n"));
        assert!(args.lines().any(|arg| arg.ends_with("lib/staging.dart")));
        assert!(args.lines().any(|arg| arg == "--release"));
        assert!(args.contains("--flavor\nstaging\n") || args.contains("--flavor=staging\n"));
        assert!(!directory.path().join(".vscode").exists());
    }
}
