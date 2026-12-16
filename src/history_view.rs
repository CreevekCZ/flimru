use crossterm::event::{KeyCode, MouseButton, MouseEvent, MouseEventKind};
use flimru::run_history::{Entry, History, SavedLog};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::Line,
    widgets::{Clear, Paragraph},
};

pub struct View {
    history: History,
    runs: Vec<Entry>,
    selected: usize,
    log: Option<SavedLog>,
    offset: usize,
    error: Option<String>,
}

impl View {
    pub fn open(history: History) -> Self {
        let (runs, error) = match history.list() {
            Ok(runs) => (runs, None),
            Err(error) => (Vec::new(), Some(error.to_string())),
        };
        Self {
            history,
            runs,
            selected: 0,
            log: None,
            offset: 0,
            error,
        }
    }

    pub fn key(&mut self, key: KeyCode, area: Rect) -> bool {
        let (_, rows, _) = layout(area);
        match key {
            KeyCode::Esc => {
                if self.log.take().is_none() {
                    return true;
                }
                self.offset = 0;
            }
            KeyCode::Enter => self.open_selected(),
            KeyCode::Up => self.scroll(-1, rows.height),
            KeyCode::Down => self.scroll(1, rows.height),
            KeyCode::PageUp => self.scroll(-(rows.height as isize), rows.height),
            KeyCode::PageDown => self.scroll(rows.height as isize, rows.height),
            KeyCode::Home => self.scroll(isize::MIN, rows.height),
            KeyCode::End => self.scroll(isize::MAX, rows.height),
            _ => {}
        }
        false
    }

    pub fn mouse(&mut self, event: MouseEvent, area: Rect) {
        let (_, rows, _) = layout(area);
        match event.kind {
            MouseEventKind::ScrollUp => self.scroll(-3, rows.height),
            MouseEventKind::ScrollDown => self.scroll(3, rows.height),
            MouseEventKind::Down(MouseButton::Left)
                if self.log.is_none() && rows.contains((event.column, event.row).into()) =>
            {
                let index = self.first_entry(rows.height) + usize::from(event.row - rows.y);
                if index < self.runs.len() {
                    self.selected = index;
                    self.open_selected();
                }
            }
            _ => {}
        }
    }

    fn open_selected(&mut self) {
        if self.log.is_none()
            && let Some(entry) = self.runs.get(self.selected)
        {
            match self.history.read(&entry.id) {
                Ok(log) => {
                    self.log = Some(log);
                    self.offset = 0;
                    self.error = None;
                }
                Err(error) => self.error = Some(error.to_string()),
            }
        }
    }

    fn scroll(&mut self, delta: isize, height: u16) {
        if let Some(log) = &self.log {
            self.offset = self.offset.saturating_add_signed(delta).min(
                log.text
                    .lines()
                    .count()
                    .saturating_sub(usize::from(height.max(1))),
            );
        } else {
            self.selected = self
                .selected
                .saturating_add_signed(delta)
                .min(self.runs.len().saturating_sub(1));
        }
    }

    fn first_entry(&self, height: u16) -> usize {
        (self.selected + 1).saturating_sub(usize::from(height).max(1))
    }

    pub fn draw(&self, frame: &mut Frame) {
        let (panel, rows, footer) = layout(frame.area());
        frame.render_widget(Clear, panel);
        let title = if self.log.is_some() {
            " Saved run "
        } else {
            " Saved runs · newest first "
        };
        frame.render_widget(crate::ui::panel(title.into()), panel);
        let mut lines = Vec::new();
        let instructions = if let Some(log) = &self.log {
            if let Some(summary) = &log.entry.error_summary {
                lines.extend(summary.lines().map(|line| {
                    Line::from(line).style(Style::default().add_modifier(Modifier::BOLD))
                }));
            }
            let visible = usize::from(rows.height).saturating_sub(lines.len());
            lines.extend(
                log.text
                    .lines()
                    .skip(self.offset)
                    .take(visible)
                    .map(Line::from),
            );
            if log.entry.truncated {
                " ↑/↓ scroll · Esc back · Size limit reached "
            } else {
                " ↑/↓ scroll · Esc back "
            }
        } else {
            if let Some(error) = &self.error {
                lines.push(Line::from(error.as_str()));
            } else if self.runs.is_empty() {
                lines.push(Line::from("No saved runs in this checkout."));
            }
            let first = self.first_entry(rows.height);
            lines.extend(
                self.runs
                    .iter()
                    .enumerate()
                    .skip(first)
                    .take(usize::from(rows.height).saturating_sub(lines.len()))
                    .map(|(index, run)| {
                        let prefix = if self.selected == index { "›" } else { " " };
                        Line::from(format!(
                            "{prefix} {} · {} · {}",
                            run.configuration, run.device, run.outcome
                        ))
                        .style(if self.selected == index {
                            Style::default().add_modifier(Modifier::REVERSED)
                        } else {
                            Style::default()
                        })
                    }),
            );
            " ↑/↓ choose · Enter open · Esc close "
        };
        frame.render_widget(Paragraph::new(lines), rows);
        frame.render_widget(Paragraph::new(instructions), footer);
    }
}

fn layout(area: Rect) -> (Rect, Rect, Rect) {
    let area = crate::ui::review_area(area);
    let inner = crate::ui::panel(String::new()).inner(area);
    let height = inner.height.saturating_sub(1);
    (
        area,
        Rect::new(inner.x, inner.y, inner.width, height),
        Rect::new(
            inner.x,
            inner.y.saturating_add(height),
            inner.width,
            inner.height.min(1),
        ),
    )
}
