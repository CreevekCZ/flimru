use crate::{App, Page, shortcuts::Shortcut};
use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{
        Block, Borders, Clear, List, ListItem, ListState, Paragraph, Scrollbar,
        ScrollbarOrientation, ScrollbarState, Wrap,
    },
};

pub(super) const ACCENT: Color = Color::Rgb(96, 210, 225);
pub(super) const MUTED: Color = Color::Rgb(151, 163, 180);
const GREEN: Color = Color::Rgb(128, 214, 159);
const PANEL: Color = Color::Rgb(22, 28, 39);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TopFocus {
    Toolbar(MouseAction),
    Navigation(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseAction {
    SelectDevice(usize),
    SelectConfig(usize),
    ToggleFavorite(usize),
    NextOrRun,
    CustomRun,
    Back,
    Refresh,
    ReloadConfigs,
    ConfigurationDiagnostics,
    ToggleUnavailable,
    ExplainConfiguration,
    LastLog,
    #[cfg(unix)]
    Detach,
    Quit,
    Help,
    DismissHelp,
    ToggleAnimations,
    ReconnectAnimations,
    ConsoleScroll(u16),
    ConfirmQuit,
    CancelQuit,
    Actions,
    DismissActions,
    SelectAction(usize),
    Filter,
    ApplyFilter,
    ClearFilter,
    FlutterKey(char),
    BatchHotCommand(flimru::batch_commands::HotCommand),
    OldestOutput,
    SelectText,
    SearchConsole,
    ExportLog,
    EditSearchQuery,
    NextSearchMatch,
    PreviousSearchMatch,
    CycleSearchFilter,
    SearchFilter(flimru::console_review::SeverityFilter),
    RefreshSnapshot,
    ResumeLive,
    SnapshotSource,
    OperationDetails,
    FollowOutput,
    ScrollActions(usize),
    ToggleMulti,
    ToggleDevice(usize),
    PreviousConsole,
    NextConsole,
    SwitchConsole(usize),
    CloseConsole(usize),
    CloseLastLog,
    #[cfg(unix)]
    SavedRuns,
    Devices,
    StopAll,
    AddSession,
    Worktrees,
    FocusToolbar(usize),
}

pub struct ActionItem {
    pub label: String,
    pub shortcut: &'static str,
    pub action: MouseAction,
}

/// One command inventory drives the menu for both pointer and keyboard input.
pub fn available_actions(app: &App) -> Vec<ActionItem> {
    let reviewing = app.reviewing();
    let owns_console_ui = app.console_ui_owned();
    let operation_details = app.showing_operation_details();
    let reading = reviewing
        && app.review.as_ref().is_some_and(|view| {
            !view.editing() && !view.showing_source_details() && !view.showing_operation_details()
        });
    let mut items = Vec::new();
    let mut add = |label: &str, shortcut, action| {
        items.push(ActionItem {
            label: label.into(),
            shortcut: if operation_details && action != MouseAction::Quit {
                ""
            } else {
                shortcut
            },
            action,
        });
    };
    add(
        "Add session",
        Shortcut::AddSession.label(),
        MouseAction::AddSession,
    );
    if app.has_worktrees() && !owns_console_ui {
        add(
            "Switch catalog",
            if matches!(app.page, Page::Devices | Page::Configs) {
                "w"
            } else {
                ""
            },
            MouseAction::Worktrees,
        );
    }
    if app.last_operation.is_some() {
        add("Operation details", "", MouseAction::OperationDetails);
    }
    match app.page {
        Page::Devices | Page::Configs => {
            if app.page == Page::Configs {
                add("Back to devices", "Esc", MouseAction::Back);
            }
            if app.page != Page::Configs
                || (app.reload_run_guard().is_none()
                    && app
                        .visible_entries()
                        .get(app.config_index)
                        .is_some_and(|entry| app.assessment(entry).runnable()))
            {
                add(
                    if app.page == Page::Devices {
                        if app.multi {
                            "Choose configuration"
                        } else {
                            "Choose device"
                        }
                    } else if app.has_linked_worktrees() {
                        "Choose worktree"
                    } else {
                        "Run configuration"
                    },
                    "Enter",
                    MouseAction::NextOrRun,
                );
            }
            if app.page == Page::Devices {
                add(
                    "Configuration diagnostics",
                    "d",
                    MouseAction::ConfigurationDiagnostics,
                );
                if app.show_incompatible || app.incompatible_count() > 0 {
                    add(
                        if app.show_incompatible {
                            "Hide incompatible devices"
                        } else {
                            "Show incompatible devices"
                        },
                        "u",
                        MouseAction::ToggleUnavailable,
                    );
                }
            } else {
                if !app.targets().is_empty() {
                    add("Custom run", "o", MouseAction::CustomRun);
                }
                add(
                    if app.show_unavailable {
                        "Hide unavailable"
                    } else {
                        "Show unavailable"
                    },
                    "u",
                    MouseAction::ToggleUnavailable,
                );
                add(
                    "Explain configuration",
                    "i",
                    MouseAction::ExplainConfiguration,
                );
            }
            add("Filter list", "/", MouseAction::Filter);
            if app.search.is_some() {
                add("Apply filter", "Enter", MouseAction::ApplyFilter);
                add("Clear filter", "Esc", MouseAction::ClearFilter);
            }
            if app.page == Page::Devices && !app.visible_devices().is_empty() {
                add(
                    "Toggle favorite",
                    "f",
                    MouseAction::ToggleFavorite(app.device_index),
                );
            }
            if app.page == Page::Devices {
                add(
                    if app.multi {
                        "Multi-device: on"
                    } else {
                        "Multi-device: off"
                    },
                    "m",
                    MouseAction::ToggleMulti,
                );
                if app.multi && !app.visible_devices().is_empty() {
                    add(
                        "Check / uncheck device",
                        "Space",
                        MouseAction::ToggleDevice(app.device_index),
                    );
                }
            }
            if app.page == Page::Devices {
                add("Refresh devices", "r", MouseAction::Refresh);
            }
            add(
                "Reload configs",
                if app.page == Page::Configs {
                    "r / c"
                } else {
                    "c"
                },
                MouseAction::ReloadConfigs,
            );
            if app.last_log.is_some() {
                add("Last console", "l", MouseAction::LastLog);
            }
        }
        Page::Console => {
            add(
                "Device picker",
                Shortcut::Devices.label(),
                MouseAction::Devices,
            );
            if app.active_session().is_some() {
                for (label, shortcut, key) in [
                    ("Hot reload", "r", 'r'),
                    ("Hot restart", "R", 'R'),
                    ("Flutter help", "h", 'h'),
                    ("Open DevTools", "v", 'v'),
                ] {
                    add(
                        label,
                        if owns_console_ui { "" } else { shortcut },
                        MouseAction::FlutterKey(key),
                    );
                }
                add(
                    "Animation speed",
                    if owns_console_ui {
                        ""
                    } else {
                        Shortcut::Animations.label()
                    },
                    MouseAction::ToggleAnimations,
                );
                add(
                    "Reconnect animation control",
                    "",
                    MouseAction::ReconnectAnimations,
                );
            }
            if app.active_session().is_none() && !app.runs.is_empty() {
                add(
                    "Close ended session",
                    Shortcut::CloseSession.label(),
                    MouseAction::CloseConsole(app.active_run),
                );
            }
            if !owns_console_ui {
                add("Oldest output", "Home", MouseAction::OldestOutput);
                add("Follow output", "End", MouseAction::FollowOutput);
            }
            add(
                if app.active_session().is_some() {
                    "Stop session"
                } else {
                    "Back to devices"
                },
                if owns_console_ui { "" } else { "q / Esc" },
                MouseAction::Back,
            );
        }
        Page::LastLog => {
            add(
                "Close saved console",
                Shortcut::CloseSession.label(),
                MouseAction::CloseLastLog,
            );
            add(
                "Back to devices",
                if owns_console_ui { "" } else { "Esc" },
                MouseAction::Back,
            );
            if !owns_console_ui {
                add("Oldest output", "Home", MouseAction::OldestOutput);
                add("Latest output", "End", MouseAction::FollowOutput);
            }
        }
    }
    #[cfg(unix)]
    add("Saved runs", "", MouseAction::SavedRuns);
    if matches!(app.page, Page::Console | Page::LastLog) {
        add("Export retained console log", "", MouseAction::ExportLog);
        if reviewing {
            add(
                "Edit console query",
                Shortcut::SearchConsole.label(),
                MouseAction::EditSearchQuery,
            );
            add(
                "Next console match",
                if reading { "n" } else { "" },
                MouseAction::NextSearchMatch,
            );
            add(
                "Previous console match",
                if reading { "N" } else { "" },
                MouseAction::PreviousSearchMatch,
            );
            add(
                "Cycle console severity",
                if reading { "f" } else { "" },
                MouseAction::CycleSearchFilter,
            );
            for (label, filter) in [
                (
                    "Console severity: All",
                    flimru::console_review::SeverityFilter::All,
                ),
                (
                    "Console severity: Errors",
                    flimru::console_review::SeverityFilter::Errors,
                ),
                (
                    "Console severity: Warnings",
                    flimru::console_review::SeverityFilter::Warnings,
                ),
                (
                    "Console severity: Errors + warnings",
                    flimru::console_review::SeverityFilter::ErrorsAndWarnings,
                ),
            ] {
                add(label, "", MouseAction::SearchFilter(filter));
            }
            add(
                "Refresh snapshot",
                if reading { "r" } else { "" },
                MouseAction::RefreshSnapshot,
            );
            add(
                "Snapshot source details",
                if reading { "i" } else { "" },
                MouseAction::SnapshotSource,
            );
            add(
                "Resume live console",
                if reading { "Esc" } else { "" },
                MouseAction::ResumeLive,
            );
        } else {
            add(
                "Search console",
                Shortcut::SearchConsole.label(),
                MouseAction::SearchConsole,
            );
            if !owns_console_ui {
                add(
                    "Select text",
                    Shortcut::SelectText.label(),
                    MouseAction::SelectText,
                );
            }
        }
    }
    if !app.runs.is_empty() {
        let count = app.hot_eligible_count();
        for (label, command) in [
            ("Reload", flimru::batch_commands::HotCommand::Reload),
            ("Restart", flimru::batch_commands::HotCommand::Restart),
        ] {
            add(
                &format!("{label} all eligible ({count})"),
                "",
                MouseAction::BatchHotCommand(command),
            );
        }
        add(
            "Previous console",
            Shortcut::PreviousConsole.label(),
            MouseAction::PreviousConsole,
        );
        add(
            "Next console",
            Shortcut::NextConsole.label(),
            MouseAction::NextConsole,
        );
        for (index, run) in app.runs.iter().enumerate() {
            add(
                &format!(
                    "Console {}: {} · {} ({})",
                    index + 1,
                    run.device.name,
                    run.config,
                    if run.session.is_some() {
                        "running"
                    } else {
                        "ended"
                    }
                ),
                "",
                MouseAction::SwitchConsole(index),
            );
        }
        if app.running_count() > 0 {
            add(
                "Stop all sessions",
                if reviewing {
                    ""
                } else {
                    Shortcut::StopAll.label()
                },
                MouseAction::StopAll,
            );
        }
    }
    add(
        "Launcher help",
        if matches!(app.page, Page::Devices | Page::Configs) {
            "?"
        } else {
            ""
        },
        MouseAction::Help,
    );
    #[cfg(unix)]
    add("Detach · keep runs", "Ctrl+t", MouseAction::Detach);
    add("Quit launcher", "Ctrl+q", MouseAction::Quit);
    items
}

fn action_menu_layout(area: Rect, count: usize) -> (Rect, Rect, Rect) {
    let width = area.width.saturating_sub(2).min(66);
    let height =
        (count.saturating_add(3).min(u16::MAX as usize) as u16).min(area.height.saturating_sub(2));
    let modal = Rect::new(
        area.x + area.width.saturating_sub(width) / 2,
        area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    );
    let inner = modal.inner(ratatui::layout::Margin {
        horizontal: 1,
        vertical: 1,
    });
    (
        modal,
        Rect::new(
            inner.x,
            inner.y,
            inner.width,
            inner.height.saturating_sub(1),
        ),
        Rect::new(
            inner.x,
            inner.bottom().saturating_sub(1),
            inner.width,
            inner.height.min(1),
        ),
    )
}

fn search_buttons(area: Rect) -> (Rect, Rect) {
    let x = area.right().saturating_sub(15).max(area.x);
    (
        Rect::new(x, area.y, 7.min(area.width), area.height.min(1)),
        Rect::new(
            x.saturating_add(8),
            area.y,
            7.min(area.width),
            area.height.min(1),
        ),
    )
}

pub fn update_action_viewport(app: &mut App, area: Rect) {
    let count = available_actions(app).len();
    let (_, list, _) = action_menu_layout(area, count);
    let height = usize::from(list.height).max(1);
    app.action_index = app.action_index.min(count.saturating_sub(1));
    app.action_offset = app.action_offset.min(count.saturating_sub(height));
    if app.action_index < app.action_offset {
        app.action_offset = app.action_index;
    } else if app.action_index >= app.action_offset + height {
        app.action_offset = app.action_index.saturating_sub(height - 1);
    }
}

pub fn action_scroll_index(app: &App, area: Rect, row: u16) -> usize {
    let count = available_actions(app).len();
    let (_, list, _) = action_menu_layout(area, count);
    let relative = row
        .saturating_sub(list.y)
        .min(list.height.saturating_sub(1));
    usize::from(relative) * count.saturating_sub(1)
        / usize::from(list.height.saturating_sub(1)).max(1)
}

fn body_layout(area: Rect) -> std::rc::Rc<[Rect]> {
    Layout::vertical([
        Constraint::Length(2),
        Constraint::Length(1),
        Constraint::Min(4),
        Constraint::Length(2),
        Constraint::Length(2),
    ])
    .split(area)
}

fn picker_layout(area: Rect) -> std::rc::Rc<[Rect]> {
    if area.width >= 90 {
        Layout::horizontal([Constraint::Percentage(53), Constraint::Percentage(47)]).split(area)
    } else {
        Layout::horizontal([Constraint::Percentage(100), Constraint::Length(0)]).split(area)
    }
}

fn list_offset(selected: usize, count: usize, height: u16, previous: usize) -> usize {
    if count == 0 {
        return 0;
    }
    let capacity = usize::from(height / 2).max(1);
    let selected = selected.min(count - 1);
    let offset = previous.min(count.saturating_sub(capacity));
    if selected < offset {
        selected
    } else if selected >= offset + capacity {
        selected.saturating_sub(capacity - 1)
    } else {
        offset
    }
}

pub fn update_picker_viewport(app: &mut App, area: Rect) {
    clamp_diagnostics_scroll(app, area);
    let list = picker_layout(body_layout(area)[2])[0];
    let height = panel(String::new()).inner(list).height;
    app.device_list_offset = list_offset(
        app.device_index,
        app.visible_devices().len(),
        height,
        app.device_list_offset,
    );
    let count = app.visible_entries().len();
    app.config_list_offset = list_offset(app.config_index, count, height, app.config_list_offset);
}

fn list_hit(
    inner: Rect,
    selected: usize,
    count: usize,
    previous: usize,
    x: u16,
    y: u16,
) -> Option<usize> {
    if !inner.contains((x, y).into()) || inner.height < 2 {
        return None;
    }
    let row = usize::from((y - inner.y) / 2);
    // The list only renders complete two-line entries; ignore the spare bottom row.
    if row >= usize::from(inner.height / 2) {
        return None;
    }
    let index = list_offset(selected, count, inner.height, previous) + row;
    (index < count).then_some(index)
}

fn navigation_tabs(area: Rect) -> Vec<(&'static str, Rect)> {
    let labels = if area.width < 52 {
        [" Devices", "  › Config", "  › Console"]
    } else {
        [" Devices", "   › Configuration", "   › Console"]
    };
    let mut x = area.x;
    labels
        .into_iter()
        .map(|label| {
            let width = (label.chars().count() as u16).min(area.right().saturating_sub(x));
            let rect = Rect::new(x, area.y, width, area.height.min(1));
            x += width;
            (label, rect)
        })
        .collect()
}

struct Control {
    label: String,
    rect: Rect,
    action: MouseAction,
}

struct Button {
    label: String,
    action: MouseAction,
}

fn toolbar_buttons(app: &App, compact: bool) -> Vec<Button> {
    let mut buttons = vec![];
    let mut add = |label: String, action| buttons.push(Button { label, action });
    match app.page {
        Page::Devices => {
            add("Next".into(), MouseAction::NextOrRun);
            add(
                format!(
                    "Multi{}{}",
                    if compact { " " } else { ": " },
                    if app.multi { "on" } else { "off" }
                ),
                MouseAction::ToggleMulti,
            );
            add("Refresh".into(), MouseAction::Refresh);
            add("Configs".into(), MouseAction::ReloadConfigs);
            if app.show_incompatible || app.incompatible_count() > 0 {
                add(
                    if app.show_incompatible {
                        "Hide incompatible"
                    } else {
                        "Show incompatible"
                    }
                    .into(),
                    MouseAction::ToggleUnavailable,
                );
            }
            if app.last_log.is_some() {
                add(
                    if compact { "Logs" } else { "Last console" }.into(),
                    MouseAction::LastLog,
                );
            }
        }
        Page::Configs => {
            if app.reload_run_guard().is_some() {
                add(
                    if app.manual_reload_pending.is_some() {
                        "Reloading…"
                    } else {
                        "Finishing reload…"
                    }
                    .into(),
                    MouseAction::ExplainConfiguration,
                );
            } else if app.launch.entries.is_empty() && !app.targets().is_empty() {
                add("Custom".into(), MouseAction::CustomRun);
            } else if app
                .visible_entries()
                .get(app.config_index)
                .is_some_and(|entry| app.assessment(entry).runnable())
            {
                add(
                    if app.has_linked_worktrees() {
                        "Worktree"
                    } else {
                        "Run"
                    }
                    .into(),
                    MouseAction::NextOrRun,
                );
            } else {
                let entry = app.visible_entries().get(app.config_index);
                let pending = entry.map_or(app.availability_counts().2 > 0, |entry| {
                    app.assessment(entry).pending
                });
                add(
                    if pending {
                        "Checking…"
                    } else if entry.is_none() {
                        "Select a row"
                    } else {
                        "Why blocked?"
                    }
                    .into(),
                    MouseAction::ExplainConfiguration,
                );
            }
            if !app.launch.entries.is_empty() && !app.targets().is_empty() {
                add("Custom".into(), MouseAction::CustomRun);
            }
            add(
                if app.show_unavailable {
                    "Hide unavailable"
                } else {
                    "Show unavailable"
                }
                .into(),
                MouseAction::ToggleUnavailable,
            );
            add("Back".into(), MouseAction::Back);
            add("Reload".into(), MouseAction::ReloadConfigs);
        }
        Page::Console => {
            add(
                if app.active_session().is_some() {
                    "Stop"
                } else {
                    "Close"
                }
                .into(),
                if app.active_session().is_some() {
                    MouseAction::Back
                } else {
                    MouseAction::CloseConsole(app.active_run)
                },
            );
            add(
                if compact { "Add" } else { "Add session" }.into(),
                MouseAction::AddSession,
            );
            if let Some(session) = app.active_session() {
                add(
                    format!("Speed {}", session.animations.short_label()),
                    MouseAction::ToggleAnimations,
                );
                if matches!(
                    session.animations.state(),
                    flimru::animation::AnimationState::Waiting
                        | flimru::animation::AnimationState::Disconnected
                ) {
                    add("Reconnect".into(), MouseAction::ReconnectAnimations);
                }
            }
        }
        Page::LastLog => {
            add("Close".into(), MouseAction::CloseLastLog);
            add("Back".into(), MouseAction::Back);
        }
    }
    add(
        if compact { "Menu" } else { "Actions" }.into(),
        MouseAction::Actions,
    );
    add("Help".into(), MouseAction::Help);
    add("Quit".into(), MouseAction::Quit);
    buttons
}

fn navigation_action(app: &App, index: usize) -> Option<MouseAction> {
    if has_session_tabs(app) {
        return if app.runs.is_empty() {
            (index == 0).then_some(MouseAction::LastLog)
        } else {
            app.runs
                .get(index)
                .map(|_| MouseAction::SwitchConsole(index))
        };
    }
    match (index, app.page) {
        (0, Page::Configs | Page::LastLog) => Some(MouseAction::Back),
        (0, Page::Console) => Some(MouseAction::Devices),
        (1, Page::Devices) if !app.visible_devices().is_empty() => Some(MouseAction::NextOrRun),
        (2, Page::Devices | Page::Configs) if !app.runs.is_empty() => {
            Some(MouseAction::SwitchConsole(app.active_run))
        }
        (2, Page::Devices | Page::Configs) if app.last_log.is_some() => Some(MouseAction::LastLog),
        _ => None,
    }
}

fn top_targets(app: &App) -> Vec<TopFocus> {
    let mut targets: Vec<_> = toolbar_buttons(app, false)
        .into_iter()
        .map(|b| TopFocus::Toolbar(b.action))
        .collect();
    targets.extend(
        (0..if has_session_tabs(app) {
            app.runs.len().max(1)
        } else {
            3
        })
            .filter(|&i| navigation_action(app, i).is_some())
            .map(TopFocus::Navigation),
    );
    targets
}

pub fn focus_top(app: &mut App, reverse: bool) {
    let targets = top_targets(app);
    app.top_focus = if reverse {
        targets.last()
    } else {
        targets.first()
    }
    .copied();
    app.searching = false;
    app.dragging_scrollbar = None;
}

pub fn focus_toolbar_item(app: &mut App, index: usize) {
    let buttons = toolbar_buttons(app, false);
    if let Some(button) = buttons
        .get(index)
        .filter(|_| index < buttons.len().saturating_sub(3))
    {
        app.top_focus = Some(TopFocus::Toolbar(button.action));
        app.searching = false;
    }
}

pub fn step_top(app: &mut App, direction: isize) {
    let targets = top_targets(app);
    let current = targets.iter().position(|t| Some(*t) == app.top_focus);
    let next = current
        .map(|i| (i as isize + direction).rem_euclid(targets.len() as isize) as usize)
        .unwrap_or(if direction < 0 {
            targets.len().saturating_sub(1)
        } else {
            0
        });
    app.top_focus = targets.get(next).copied();
}

pub fn focused_top_action(app: &App) -> Option<MouseAction> {
    match app.top_focus? {
        TopFocus::Toolbar(action) => toolbar_buttons(app, false)
            .iter()
            .any(|b| b.action == action)
            .then_some(action),
        TopFocus::Navigation(index) => navigation_action(app, index),
    }
}

fn has_session_tabs(app: &App) -> bool {
    !app.runs.is_empty() || app.last_log.is_some()
}

fn close_tab_action(app: &App, index: usize) -> Option<MouseAction> {
    if app.runs.is_empty() {
        return (index == 0 && app.last_log.is_some()).then_some(MouseAction::CloseLastLog);
    }
    app.runs
        .get(index)
        .filter(|run| run.session.is_none())
        .map(|_| MouseAction::CloseConsole(index))
}

fn session_tabs(app: &App, area: Rect) -> Vec<Rect> {
    if !has_session_tabs(app) {
        return vec![];
    }
    let count = app.runs.len().max(1) as u16;
    let gap = u16::from(area.width / count >= 8);
    let available = area.width.saturating_sub(gap * (count - 1));
    let mut x = area.x;
    (0..count)
        .map(|index| {
            let width = (available / count + u16::from(index < available % count)).min(56);
            let rect = Rect::new(x, area.y, width, area.height);
            x = x.saturating_add(width + gap);
            rect
        })
        .collect()
}

fn tab_close_rect(tab: Rect) -> Rect {
    Rect::new(
        tab.right().saturating_sub(1),
        tab.y,
        u16::from(tab.width > 0),
        tab.height.min(1),
    )
}

fn close_tab_hit(app: &App, area: Rect, event: MouseEvent) -> Option<MouseAction> {
    session_tabs(app, area)
        .into_iter()
        .enumerate()
        .find_map(|(index, tab)| {
            tab_close_rect(tab)
                .contains((event.column, event.row).into())
                .then(|| close_tab_action(app, index))
                .flatten()
        })
}

fn fit_tab_text(text: &str, width: u16) -> String {
    if width == 0 {
        return String::new();
    }
    let text = crate::worktree_picker::display_text(text);
    let span = Span::raw(&text);
    if span.width() <= usize::from(width) {
        return text;
    }
    let mut clipped = String::new();
    let mut columns = 0;
    for grapheme in span.styled_graphemes(Style::default()) {
        columns += Span::raw(grapheme.symbol).width();
        if columns >= usize::from(width) {
            break;
        }
        clipped.push_str(grapheme.symbol);
    }
    clipped.push('…');
    clipped
}

fn fit_tab_title(device: &str, variant: &str, width: u16) -> String {
    if variant.is_empty() || width < 7 {
        return fit_tab_text(device, width);
    }
    let available = usize::from(width - 3); // Separator.
    let device_width = Span::raw(device).width().min(available);
    let variant_width = Span::raw(variant)
        .width()
        .min((available / 2).max(available - device_width));
    format!(
        "{} · {}",
        fit_tab_text(device, (available - variant_width) as u16),
        fit_tab_text(variant, variant_width as u16),
    )
}

fn draw_session_tab(
    frame: &mut Frame,
    app: &App,
    index: usize,
    tab: Rect,
    focused: bool,
    style: Style,
) {
    let run = if app.runs.is_empty() {
        app.last_session.as_ref()
    } else {
        app.runs.get(index)
    };
    let (device, variant) = run.map_or((app.active_config.as_str(), ""), |run| {
        (
            run.device.name.as_str(),
            run.flavor.as_deref().unwrap_or(&run.config),
        )
    });
    let marker = if run.is_some_and(|run| run.session.is_some()) {
        '●'
    } else {
        '○'
    };
    let prefix = if focused { '›' } else { ' ' };
    let mut title = format!("{prefix}{}{marker}", index + 1);
    let close = close_tab_action(app, index).is_some();
    let title_width = tab.width.saturating_sub(u16::from(close));
    if title_width > 4 {
        title.push(' ');
        title.push_str(&fit_tab_title(device, variant, title_width - 4));
    }

    frame.render_widget(Block::default().style(style), tab);
    frame.render_widget(
        Paragraph::new(title).style(style),
        Rect::new(tab.x, tab.y, title_width, 1),
    );
    if close {
        frame.render_widget(Paragraph::new("×").style(style), tab_close_rect(tab));
    }
}

fn toolbar_layout(area: Rect) -> (Rect, Rect) {
    let compact = area.width < 76;
    let global_width = if compact { 20 } else { 23 };
    let global = Rect::new(
        area.right().saturating_sub(global_width),
        area.y + 1,
        global_width.min(area.width),
        1,
    );
    let context = Rect::new(
        area.x + 1,
        area.y + 1,
        global.x.saturating_sub(area.x + 2),
        1,
    );
    (context, global)
}

fn button_width(button: &Button, capacity: u16) -> u16 {
    (button
        .label
        .chars()
        .count()
        .saturating_add(2)
        .min(u16::MAX as usize) as u16)
        .min(capacity)
}

pub fn update_top_viewport(app: &mut App, area: Rect) {
    let buttons = toolbar_buttons(app, area.width < 76);
    let count = buttons.len().saturating_sub(3);
    app.toolbar_offset = app.toolbar_offset.min(count.saturating_sub(1));
    if app.top_focus.is_some() && focused_top_action(app).is_none() {
        app.top_focus = None;
    }
    let Some(TopFocus::Toolbar(action)) = app.top_focus else {
        return;
    };
    let Some(index) = buttons[..count].iter().position(|b| b.action == action) else {
        return;
    };
    let (context, _) = toolbar_layout(body_layout(area)[0]);
    let capacity = context.width.saturating_sub(1);
    app.toolbar_offset = app.toolbar_offset.min(index);
    while app.toolbar_offset < index {
        let used: usize = buttons[app.toolbar_offset..=index]
            .iter()
            .map(|b| usize::from(button_width(b, capacity)) + 1)
            .sum();
        if used <= usize::from(capacity) + 1 {
            break;
        }
        app.toolbar_offset += 1;
    }
}

fn padded_label(label: &str, width: u16) -> String {
    let limit = usize::from(width.saturating_sub(2));
    let count = label.chars().count();
    let text: String = if count > limit {
        label
            .chars()
            .take(limit.saturating_sub(1))
            .chain(std::iter::once('…'))
            .collect()
    } else {
        label.into()
    };
    format!(" {text} ")
}

fn controls(app: &App, area: Rect) -> Vec<Control> {
    let buttons = toolbar_buttons(app, area.width < 76);
    let count = buttons.len().saturating_sub(3);
    let (context, global) = toolbar_layout(area);
    let capacity = context.width.saturating_sub(1);
    let mut controls = vec![];
    let mut x = context.x;
    for button in buttons.iter().take(count).skip(app.toolbar_offset) {
        let width = button_width(button, capacity);
        if x.saturating_add(width) > context.x + capacity {
            break;
        }
        controls.push(Control {
            label: padded_label(&button.label, width),
            rect: Rect::new(x, context.y, width, 1),
            action: button.action,
        });
        x += width + 1;
    }
    let shown = controls.len();
    if app.toolbar_offset + shown < count {
        controls.push(Control {
            label: "›".into(),
            rect: Rect::new(context.right().saturating_sub(1), context.y, 1, 1),
            action: MouseAction::FocusToolbar(app.toolbar_offset + shown),
        });
    } else if app.toolbar_offset > 0 {
        controls.push(Control {
            label: "‹".into(),
            rect: Rect::new(context.right().saturating_sub(1), context.y, 1, 1),
            action: MouseAction::FocusToolbar(app.toolbar_offset - 1),
        });
    }
    x = global.x;
    for button in &buttons[count..] {
        let width = button_width(button, global.right().saturating_sub(x));
        controls.push(Control {
            label: padded_label(&button.label, width),
            rect: Rect::new(x, global.y, width, 1),
            action: button.action,
        });
        x += width + 1;
    }
    controls
}

pub fn top_hit(app: &App, area: Rect, event: MouseEvent) -> Option<TopFocus> {
    if app.actions_open || app.help || app.quit_confirmation || area.width < 34 || area.height < 12
    {
        return None;
    }
    let parts = body_layout(area);
    for control in controls(app, parts[0]) {
        if control.rect.contains((event.column, event.row).into())
            && !matches!(control.action, MouseAction::FocusToolbar(_))
        {
            return Some(TopFocus::Toolbar(control.action));
        }
    }
    let rectangles: Vec<_> = if has_session_tabs(app) {
        session_tabs(app, parts[1])
    } else {
        navigation_tabs(parts[1])
            .into_iter()
            .map(|(_, r)| r)
            .collect()
    };
    rectangles.iter().enumerate().find_map(|(index, rect)| {
        (rect.contains((event.column, event.row).into()) && navigation_action(app, index).is_some())
            .then_some(TopFocus::Navigation(index))
    })
}

fn focused_label(label: &str, focused: bool) -> String {
    if focused {
        format!("›{}", label.chars().skip(1).collect::<String>())
    } else {
        label.into()
    }
}

fn top_style(focused: bool, primary: bool) -> Style {
    if focused {
        Style::default()
            .bg(ACCENT)
            .fg(Color::Rgb(14, 19, 27))
            .bold()
    } else if primary {
        Style::default().fg(ACCENT).bold()
    } else {
        Style::default().fg(MUTED)
    }
}

fn quit_modal(area: Rect) -> (Rect, Rect, Rect) {
    let width = area.width.saturating_sub(4).min(54);
    let height = area.height.saturating_sub(2).min(8);
    let modal = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    let buttons_x = modal.x + (width.saturating_sub(21)) / 2;
    let y = modal.bottom().saturating_sub(3);
    (
        modal,
        Rect::new(buttons_x, y, 8, 1),
        Rect::new(buttons_x + 11, y, 10, 1),
    )
}

fn small_exit_buttons(area: Rect) -> Option<(Rect, Rect)> {
    (area.width >= 18 && area.height >= 3).then(|| {
        (
            Rect::new(area.x + 1, area.bottom() - 1, 6, 1),
            Rect::new(area.x + 9, area.bottom() - 1, 8, 1),
        )
    })
}

fn small_quit_text(area: Rect, active: bool) -> String {
    // At 18 × 3 the buttons leave only two rows for the consequences.
    let warning = if !active {
        "Quit Flimru?"
    } else if cfg!(unix) {
        "Quit stops all\nCtrl+t detaches"
    } else {
        "Quit stops all"
    };
    let keys = if area.width < 26 {
        "Enter/Y Quit\nEsc/N Cancel"
    } else {
        "Enter/Y Quit  Esc/N Cancel"
    };
    format!("{warning}\n{keys}")
}

/// Exact text rectangle, excluding borders and the scrollbar gutter.
pub fn console_content_area(area: Rect) -> Rect {
    let inner = panel(String::new()).inner(body_layout(area)[2]);
    Rect::new(
        inner.x,
        inner.y,
        inner.width.saturating_sub(1),
        inner.height,
    )
}

/// The scrollbar gutter for the full terminal area, shared with pointer dragging.
pub fn console_scrollbar_area(area: Rect) -> Rect {
    let inner = panel(String::new()).inner(body_layout(area)[2]);
    Rect::new(
        inner.right().saturating_sub(1),
        inner.y,
        inner.width.min(1),
        inner.height,
    )
}

fn console_summary(app: &App) -> Option<&str> {
    match app.page {
        Page::Console => app.runs.get(app.active_run),
        Page::LastLog => app.last_session.as_ref(),
        _ => None,
    }
    .and_then(|run| run.error_summary.as_deref())
}

pub fn failure_body(area: Rect, summary: Option<&str>) -> Rect {
    let Some(summary) = summary else {
        return area;
    };
    let width = usize::from(area.width.max(1));
    let height = summary
        .lines()
        .enumerate()
        .map(|(index, line)| {
            (Line::raw(line).width() + if index == 0 { 8 } else { 0 })
                .div_ceil(width)
                .max(1)
        })
        .sum::<usize>()
        .min(3) as u16;
    let height = height.min(area.height.saturating_sub(1));
    Rect::new(
        area.x,
        area.y.saturating_add(height),
        area.width,
        area.height - height,
    )
}

pub fn console_viewport(app: &App, area: Rect) -> Rect {
    failure_body(console_content_area(area), console_summary(app))
}

pub fn console_track(app: &App, area: Rect) -> Rect {
    let body = console_viewport(app, area);
    let track = console_scrollbar_area(area);
    Rect::new(track.x, body.y, track.width, body.height)
}

pub fn mouse_action(app: &App, area: Rect, event: MouseEvent) -> Option<MouseAction> {
    if !matches!(event.kind, MouseEventKind::Down(MouseButton::Left)) {
        return None;
    }
    if area.width < 34 || area.height < 12 {
        let (quit, cancel) = small_exit_buttons(area)?;
        return if quit.contains((event.column, event.row).into()) {
            Some(if app.quit_confirmation {
                MouseAction::ConfirmQuit
            } else {
                MouseAction::Quit
            })
        } else if app.quit_confirmation && cancel.contains((event.column, event.row).into()) {
            Some(MouseAction::CancelQuit)
        } else {
            None
        };
    }
    if app.quit_confirmation {
        let (_, quit, cancel) = quit_modal(area);
        return if quit.contains((event.column, event.row).into()) {
            Some(MouseAction::ConfirmQuit)
        } else if cancel.contains((event.column, event.row).into()) {
            Some(MouseAction::CancelQuit)
        } else {
            None
        };
    }
    if app.diagnostics_open {
        return None;
    }
    if app.help {
        return Some(MouseAction::DismissHelp);
    }
    if app.actions_open {
        let count = available_actions(app).len();
        let (_, list, _) = action_menu_layout(area, count);
        return if list.contains((event.column, event.row).into()) {
            if count > usize::from(list.height) && event.column == list.right().saturating_sub(1) {
                return Some(MouseAction::ScrollActions(action_scroll_index(
                    app, area, event.row,
                )));
            }
            let index = app.action_offset + usize::from(event.row - list.y);
            (index < count).then_some(MouseAction::SelectAction(index))
        } else {
            Some(MouseAction::DismissActions)
        };
    }
    let parts = body_layout(area);
    if let Some(action) = close_tab_hit(app, parts[1], event) {
        return Some(action);
    }
    if let Some(target) = top_hit(app, area, event) {
        return match target {
            TopFocus::Toolbar(action) => Some(action),
            TopFocus::Navigation(index) => navigation_action(app, index),
        };
    }
    if matches!(app.page, Page::Devices | Page::Configs)
        && parts[3].contains((event.column, event.row).into())
    {
        let (apply, clear) = search_buttons(parts[3]);
        return Some(
            if app.search.is_some() && clear.contains((event.column, event.row).into()) {
                MouseAction::ClearFilter
            } else if app.search.is_some() && apply.contains((event.column, event.row).into()) {
                MouseAction::ApplyFilter
            } else {
                MouseAction::Filter
            },
        );
    }
    for control in controls(app, parts[0]) {
        if control.rect.contains((event.column, event.row).into()) {
            return Some(control.action);
        }
    }
    match app.page {
        Page::Devices | Page::Configs => {
            let list = picker_layout(parts[2])[0];
            let inner = panel(String::new()).inner(list);
            let (selected, count, previous) = if app.page == Page::Devices {
                (
                    app.device_index,
                    app.visible_devices().len(),
                    app.device_list_offset,
                )
            } else {
                (
                    app.config_index,
                    app.visible_entries().len(),
                    app.config_list_offset,
                )
            };
            list_hit(inner, selected, count, previous, event.column, event.row).map(|index| {
                if app.page == Page::Configs {
                    MouseAction::SelectConfig(index)
                } else if event.column == inner.x + 3 && (event.row - inner.y).is_multiple_of(2) {
                    MouseAction::ToggleFavorite(index)
                } else if app.multi
                    && (inner.x + 5..inner.x + 9).contains(&event.column)
                    && (event.row - inner.y).is_multiple_of(2)
                {
                    MouseAction::ToggleDevice(index)
                } else {
                    MouseAction::SelectDevice(index)
                }
            })
        }
        Page::Console | Page::LastLog => {
            let track = console_track(app, area);
            track
                .contains((event.column, event.row).into())
                .then_some(MouseAction::ConsoleScroll(
                    event.row.saturating_sub(track.y),
                ))
        }
    }
}

pub fn draw_content(frame: &mut Frame, app: &App) {
    let area = frame.area();
    frame.render_widget(
        Block::default().style(
            Style::default()
                .bg(Color::Rgb(14, 19, 27))
                .fg(Color::Rgb(224, 232, 240)),
        ),
        area,
    );
    if area.width < 34 || area.height < 12 {
        frame.render_widget(
            if app.quit_confirmation {
                Paragraph::new(small_quit_text(area, app.running_count() > 0))
            } else {
                Paragraph::new(
                    "Enlarge the terminal to at least 34 × 12.\nCtrl+q opens quit confirmation.",
                )
            }
            .wrap(Wrap { trim: false }),
            area,
        );
        if let Some((quit, cancel)) = small_exit_buttons(area) {
            frame.render_widget(Clear, Rect::new(area.x, quit.y, area.width, 1));
            frame.render_widget(
                Paragraph::new("[Quit]").style(Style::default().fg(Color::Yellow)),
                quit,
            );
            if app.quit_confirmation {
                frame.render_widget(
                    Paragraph::new("[Cancel]").style(Style::default().fg(ACCENT)),
                    cancel,
                );
            }
        }
        return;
    }
    let parts = body_layout(area);
    let project = app
        .launch
        .workspace
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    let project = if matches!(app.page, Page::Devices | Page::Configs)
        && app.has_linked_worktrees()
        && let Some(checkout) = app.active_checkout()
    {
        let label = crate::worktree_picker::display_text(&checkout.name);
        if area.width < 54 {
            label
        } else {
            format!("{project} · {label}")
        }
    } else {
        project.into_owned()
    };
    let badge = if app.busy {
        if area.width < 60 {
            "Scanning"
        } else {
            "Scanning devices"
        }
        .into()
    } else if app.running_count() > 0 {
        format!("{} running", app.running_count())
    } else {
        let count = if app.show_incompatible {
            app.devices.len()
        } else {
            app.devices.len() - app.incompatible_count()
        };
        format!("{} device{}", count, if count == 1 { "" } else { "s" })
    };
    let badge = format!("  {badge}");
    let header = Layout::horizontal([
        Constraint::Min(1),
        Constraint::Length((badge.len() as u16).min(area.width / 3)),
    ])
    .split(Rect::new(parts[0].x, parts[0].y, parts[0].width, 1));
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(" Flimru", Style::default().bold()),
            Span::styled(
                if app.reload_error.is_some() {
                    " · Config error"
                } else if app.manual_reload_pending.is_some() {
                    " · Reloading"
                } else if app.reload_input_drain_pending {
                    " · Finishing reload…"
                } else if matches!(app.page, Page::Devices | Page::Configs)
                    && flimru::project::is_builtin(&app.launch)
                {
                    if area.width < 54 {
                        " · Built-in"
                    } else {
                        " · No launch.json"
                    }
                } else {
                    ""
                },
                Style::default().fg(Color::Yellow),
            ),
            Span::styled(format!(" / {project}"), Style::default().fg(ACCENT)),
        ])),
        header[0],
    );
    frame.render_widget(
        Paragraph::new(badge)
            .alignment(Alignment::Right)
            .style(Style::default().fg(MUTED)),
        header[1],
    );
    let (_, global) = toolbar_layout(parts[0]);
    frame.render_widget(
        Paragraph::new("│").style(Style::default().fg(Color::Rgb(45, 54, 68))),
        Rect::new(global.x.saturating_sub(1), global.y, 1, 1),
    );
    for control in controls(app, parts[0]) {
        let focused = app.top_focus == Some(TopFocus::Toolbar(control.action));
        frame.render_widget(
            Paragraph::new(focused_label(&control.label, focused)).style(top_style(
                focused,
                matches!(
                    control.action,
                    MouseAction::NextOrRun | MouseAction::Actions
                ),
            )),
            control.rect,
        );
    }
    let active = match app.page {
        Page::Devices => 0,
        Page::Configs => 1,
        _ => 2,
    };
    if has_session_tabs(app) {
        for (index, tab) in session_tabs(app, parts[1]).into_iter().enumerate() {
            let focused = app.top_focus == Some(TopFocus::Navigation(index));
            let selected =
                (app.page == Page::Console && !app.runs.is_empty() && app.active_run == index)
                    || (app.page == Page::LastLog && app.runs.is_empty());
            let style = if focused {
                top_style(true, false)
            } else if selected {
                Style::default()
                    .fg(Color::White)
                    .bg(Color::Rgb(34, 64, 78))
                    .bold()
            } else {
                Style::default().fg(MUTED).bg(PANEL)
            };
            draw_session_tab(frame, app, index, tab, focused, style);
        }
    } else {
        for (index, (text, rect)) in navigation_tabs(parts[1]).into_iter().enumerate() {
            let focused = app.top_focus == Some(TopFocus::Navigation(index));
            frame.render_widget(
                Paragraph::new(focused_label(text, focused))
                    .style(top_style(focused, index == active)),
                rect,
            );
        }
    }

    if app.console_ui_owned() {
        return;
    }
    match app.page {
        Page::Devices | Page::Configs => picker(frame, app, parts[2]),
        Page::Console => {
            if let Some(run) = app.runs.get(app.active_run)
                && let Some(screen) = run.screen()
            {
                console(
                    frame,
                    screen,
                    run.scrollback(),
                    run.outcome.as_ref().map(|_| run.offset),
                    run.error_summary.as_deref(),
                    parts[2],
                    &format!(
                        " {}{} · {}{} ",
                        run.launch_source
                            .as_ref()
                            .and_then(|source| source.label.as_deref())
                            .map(|label| format!("{label} · "))
                            .unwrap_or_default(),
                        run.config,
                        run.device.name,
                        run.outcome
                            .as_ref()
                            .map(|s| format!(" · ended ({s})"))
                            .unwrap_or_else(|| {
                                if run
                                    .session
                                    .as_ref()
                                    .is_some_and(|s| s.stop_requested.is_some())
                                {
                                    " · stopping (Esc again forces)".into()
                                } else {
                                    String::new()
                                }
                            })
                    ),
                );
                if app.top_focus.is_none()
                    && !app.help
                    && !app.actions_open
                    && !app.quit_confirmation
                    && !app.worktrees_open()
                    && run.session.is_some()
                    && app
                        .selection
                        .as_ref()
                        .is_none_or(|selection| !selection.has_range())
                    && screen.scrollback() == 0
                    && !screen.hide_cursor()
                {
                    let content = panel(String::new()).inner(parts[2]);
                    let (row, col) = screen.cursor_position();
                    if row < content.height && col < content.width.saturating_sub(1) {
                        frame.set_cursor_position((content.x + col, content.y + row));
                    }
                }
            }
        }
        Page::LastLog => {
            if let Some(parser) = &app.last_log {
                console(
                    frame,
                    parser.screen(),
                    app.last_log_scrollback,
                    Some(app.last_log_offset),
                    console_summary(app),
                    parts[2],
                    &format!(
                        " Last console · {}{} ",
                        app.saved_worktree_label()
                            .map(|label| format!("{label} · "))
                            .unwrap_or_default(),
                        app.active_config
                    ),
                );
            }
        }
    }

    if matches!(app.page, Page::Console | Page::LastLog)
        && let Some(selection) = &app.selection
        && selection.viewport == console_viewport(app, area)
        && selection.has_range()
    {
        let lines: Vec<_> = selection
            .rows()
            .map(|row| console_line(row.iter()))
            .collect();
        frame.render_widget(Paragraph::new(Text::from(lines)), selection.area);
        if let Some((position, max)) = selection.scroll_position() {
            let mut scrollbar = ScrollbarState::new(max.saturating_add(1))
                .viewport_content_length(usize::from(selection.area.height))
                .position(position);
            frame.render_stateful_widget(
                Scrollbar::new(ScrollbarOrientation::VerticalRight)
                    .begin_symbol(None)
                    .end_symbol(None)
                    .track_symbol(Some("│"))
                    .thumb_symbol("█")
                    .style(Style::default().fg(if max > 0 { ACCENT } else { MUTED })),
                console_track(app, area),
                &mut scrollbar,
            );
        }
        for row in 0..selection.area.height {
            for col in 0..selection.area.width {
                if selection.contains(row, col) {
                    frame.buffer_mut()[(selection.area.x + col, selection.area.y + row)].set_style(
                        Style::default()
                            .fg(Color::Rgb(14, 19, 27))
                            .bg(ACCENT)
                            .remove_modifier(Modifier::REVERSED | Modifier::DIM),
                    );
                }
            }
        }
    }
    let status = if let Some(search) = &app.search {
        format!(
            "  / {search}{}  {}",
            if app.searching { "▏" } else { "" },
            if app.searching {
                "Enter applies · Esc clears"
            } else {
                "Esc clears filter"
            }
        )
    } else if app.page == Page::Console
        && let Some(session) = app.active_session()
    {
        let diagnostic = session
            .animations
            .connection_error()
            .map(|error| format!(" · {error}"))
            .unwrap_or_default();
        format!(
            "  {} · {}{diagnostic}",
            app.status,
            session.animations.label()
        )
    } else {
        format!("  {}", app.status)
    };
    let picker = matches!(app.page, Page::Devices | Page::Configs);
    let mut status_area = parts[3];
    if picker {
        let (apply, clear) = search_buttons(parts[3]);
        if app.search.is_some() {
            status_area.width = apply.x.saturating_sub(status_area.x);
            frame.render_widget(
                Paragraph::new("[Apply]").style(Style::default().fg(ACCENT)),
                apply,
            );
            frame.render_widget(
                Paragraph::new("[Clear]").style(Style::default().fg(ACCENT)),
                clear,
            );
        } else {
            let filter = Rect::new(parts[3].right().saturating_sub(10), parts[3].y, 10, 1);
            status_area.width = filter.x.saturating_sub(status_area.x);
            frame.render_widget(
                Paragraph::new("[Filter /]").style(Style::default().fg(ACCENT)),
                filter,
            );
        }
    }
    frame.render_widget(
        Paragraph::new(status)
            .style(Style::default().fg(if app.search.is_some() { ACCENT } else { MUTED }))
            .wrap(Wrap { trim: false }),
        status_area,
    );
    let help = if app
        .selection
        .as_ref()
        .is_some_and(|selection| selection.keyboard)
    {
        " Arrows move · Shift+arrows select\n Enter copies · Esc clears"
    } else if app
        .selection
        .as_ref()
        .is_some_and(|selection| selection.has_range())
    {
        " Drag to edge to scroll · release copies\n Esc clears selection"
    } else if app.top_focus.is_some() {
        " ←/→ choose · Enter/Space select\n ↓ / Esc / Tab return to content"
    } else {
        match app.page {
            Page::Devices => {
                if app.show_incompatible || app.incompatible_count() > 0 {
                    match (app.multi, app.show_incompatible) {
                        (true, true) => " Space check · Enter next\n u hide incompatible",
                        (true, false) => " Space check · Enter next\n u show incompatible",
                        (false, true) => " ↑↓ select · Enter next\n u hide incompatible · / filter",
                        (false, false) => {
                            " ↑↓ select · Enter next\n u show incompatible · / filter"
                        }
                    }
                } else if app.multi {
                    " Space check · Enter next\n Tab actions · / filter · m single"
                } else if area.width < 60 {
                    " ↑↓ select · Enter next\n d diagnostics · Tab actions"
                } else {
                    " ↑↓ select · Enter next · f favorite\n Tab actions · / filter · m multi"
                }
            }
            Page::Configs => {
                if app
                    .worktrees
                    .as_ref()
                    .is_some_and(crate::worktree_picker::Worktrees::is_resolving_launch)
                {
                    " Checking worktrees… · Esc cancel"
                } else if app.manual_reload_pending.is_some() {
                    if app.has_linked_worktrees() {
                        " Reloading configurations…\n Then choose a worktree"
                    } else {
                        " Reloading configurations…\n Wait, then choose Run explicitly"
                    }
                } else if app.reload_input_drain_pending {
                    if app.has_linked_worktrees() {
                        " Finishing reload…\n Choose Worktree when it appears"
                    } else {
                        " Finishing reload…\n Choose Run when it appears"
                    }
                } else if app.targets().is_empty() {
                    " Esc back to select a device\n i details · r reload"
                } else if app.launch.entries.is_empty() {
                    " Enter / o custom run · Esc back\n i details · r reload"
                } else if app.config_index == usize::MAX {
                    if app.availability_counts().2 > 0 {
                        " Checking selected availability\n ↑↓ choose · u unavailable · / filter"
                    } else {
                        " Select a configuration to run\n ↑↓ choose · u unavailable · / filter"
                    }
                } else if app
                    .visible_entries()
                    .get(app.config_index)
                    .is_some_and(|entry| app.assessment(entry).runnable())
                {
                    if app.has_linked_worktrees() {
                        " Enter worktree · o custom · Esc back\n u unavailable · / filter · r reload"
                    } else {
                        " Enter run · o custom · Esc back\n u unavailable · i explain · / filter · r reload"
                    }
                } else {
                    " Enter explains · o custom · Esc back\n u unavailable · i details · / filter · r reload"
                }
            }
            Page::Console if cfg!(unix) && app.active_session().is_some() && area.width >= 55 => {
                " r reload · R restart · Esc stop · Ctrl+t detach\n Drag to copy · Ctrl+g actions"
            }
            Page::Console if app.active_session().is_some() => {
                " r reload · R restart · Esc stop\n Drag to copy · Ctrl+g actions"
            }
            Page::Console | Page::LastLog => {
                " Ctrl+w / × close ended tab\n Ctrl+g actions · Esc devices"
            }
        }
    };
    frame.render_widget(
        Paragraph::new(help).style(Style::default().fg(MUTED)),
        parts[4],
    );
}

pub fn review_area(area: Rect) -> Rect {
    let y = body_layout(area)[2].y;
    Rect::new(area.x, y, area.width, area.bottom().saturating_sub(y))
}

pub fn draw(frame: &mut Frame, app: &App) {
    draw_content(frame, app);
    draw_overlays(frame, app);
}

pub fn review_operation_notice(frame: &mut Frame, notice: &str) {
    let area = frame.area();
    let span = Span::raw(notice);
    let shortened = span.width() > usize::from(area.width);
    let mut text = if shortened {
        "Ctrl+p details: ".to_owned()
    } else {
        String::new()
    };
    let mut columns = Span::raw(&text).width() as u16;
    for grapheme in span.styled_graphemes(Style::default()) {
        let width = Span::raw(grapheme.symbol).width() as u16;
        let limit = if shortened {
            area.width.saturating_sub(1)
        } else {
            area.width
        };
        if columns.saturating_add(width) > limit {
            text.push('…');
            break;
        }
        columns += width;
        text.push_str(grapheme.symbol);
    }
    frame.render_widget(
        Paragraph::new(text).style(Style::default().fg(Color::Yellow).bg(PANEL)),
        Rect::new(area.x, area.bottom().saturating_sub(1), area.width, 1),
    );
}

pub fn draw_overlays(frame: &mut Frame, app: &App) {
    if frame.area().width < 34 || frame.area().height < 12 {
        return;
    }
    if app.diagnostics_open {
        diagnostics_overlay(frame, app);
    }
    if app.help {
        help_overlay(frame, app);
    }
    if app.actions_open {
        actions_overlay(frame, app);
    }
    if let Some(worktrees) = &app.worktrees {
        worktrees.draw(frame, &app.launch.workspace, &app.runs);
    }
    if let Some(dialog) = &app.custom_run {
        dialog.draw(frame, app);
    }
    if app.quit_confirmation {
        quit_overlay(frame, app.running_count());
    }
}

pub(super) fn panel(title: String) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .title(Line::styled(title, Style::default().fg(MUTED)))
        .border_style(Style::default().fg(Color::Rgb(45, 54, 68)))
        .style(Style::default().bg(PANEL))
}

fn picker(frame: &mut Frame, app: &App, area: Rect) {
    let split = picker_layout(area);
    let inner = panel(String::new()).inner(split[0]);
    let count = if app.page == Page::Devices {
        app.visible_devices().len()
    } else {
        app.visible_entries().len()
    };
    let selected = if app.page == Page::Devices {
        app.device_index
    } else {
        app.config_index
    };
    let previous = if app.page == Page::Devices {
        app.device_list_offset
    } else {
        app.config_list_offset
    };
    let offset = list_offset(selected, count, inner.height, previous);
    let capacity = usize::from(inner.height.div_ceil(2));
    let (items, selected, title) = if app.page == Page::Devices {
        let devices = app.visible_devices();
        let items: Vec<_> = devices
            .iter()
            .skip(offset)
            .take(capacity)
            .map(|device| {
                ListItem::new(vec![
                    Line::from(vec![
                        Span::styled(
                            if device.favorite { " ★ " } else { " ☆ " },
                            Style::default().fg(if device.favorite {
                                Color::Yellow
                            } else {
                                MUTED
                            }),
                        ),
                        Span::styled(
                            if app.multi {
                                if app.marked_devices.iter().any(|d| d.id == device.id) {
                                    "[x] "
                                } else {
                                    "[ ] "
                                }
                            } else {
                                ""
                            },
                            Style::default().fg(ACCENT),
                        ),
                        Span::styled(device.name.clone(), Style::default().bold()),
                    ]),
                    Line::from(vec![
                        Span::raw("   "),
                        if let Some(platform) = app.platforms.incompatible(device) {
                            Span::styled(
                                format!("{platform} · incompatible"),
                                Style::default().fg(Color::Yellow),
                            )
                        } else if let Some(source) =
                            app.running_in_another_worktree(&device.id, &app.launch.workspace)
                        {
                            Span::styled(
                                format!(
                                    "{} · in use by {}",
                                    device.platform,
                                    source.label.as_deref().unwrap_or("another worktree")
                                ),
                                Style::default().fg(Color::Yellow),
                            )
                        } else {
                            Span::styled(
                                format!(
                                    "{} · {}",
                                    device.platform,
                                    if device.available {
                                        "available"
                                    } else if device.favorite {
                                        "saved · try now"
                                    } else {
                                        "configured · try now"
                                    }
                                ),
                                Style::default().fg(if device.available { GREEN } else { MUTED }),
                            )
                        },
                    ]),
                ])
            })
            .collect();
        (
            items,
            app.device_index,
            if app.multi {
                format!(
                    " Devices · Multi {}/{} ",
                    app.marked_devices.len(),
                    crate::runs::MAX_RUNS
                )
            } else {
                format!(" Devices ({}) ", devices.len())
            },
        )
    } else {
        let configs = app.visible_entries();
        let items: Vec<_> = configs
            .iter()
            .skip(offset)
            .take(capacity)
            .map(|entry| {
                let assessment = app.assessment(entry);
                let description = if assessment.pending {
                    "checking availability · i details".into()
                } else if let Some(reason) = assessment.reasons.first() {
                    format!("blocked · {} · i explains", reason.code)
                } else if assessment.target_required {
                    "select a target · i explains".into()
                } else {
                    "ready".into()
                };
                ListItem::new(vec![
                    Line::styled(
                        format!(
                            " {}{}",
                            if assessment.pending {
                                "… "
                            } else if assessment.runnable() {
                                ""
                            } else {
                                "⊘ "
                            },
                            crate::diagnostic_text(&entry.name, crate::CONFIG_LABEL_CHARS)
                        ),
                        Style::default().bold(),
                    ),
                    Line::styled(
                        format!(" {description}"),
                        Style::default().fg(if assessment.runnable() {
                            MUTED
                        } else {
                            Color::Yellow
                        }),
                    ),
                ])
            })
            .collect();
        let (ready, blocked, pending) = app.availability_counts();
        (
            items,
            app.config_index,
            if pending == 0 {
                format!(" Configs · {ready} ready / {blocked} blocked ")
            } else {
                format!(" Configs · {pending} checking / {ready} ready ")
            },
        )
    };
    let list = List::new(items)
        .block(panel(title))
        .highlight_style(
            Style::default()
                .bg(if app.top_focus.is_some() {
                    Color::Rgb(26, 38, 49)
                } else {
                    Color::Rgb(34, 64, 78)
                })
                .fg(Color::White),
        )
        .highlight_symbol(if app.top_focus.is_some() {
            "  "
        } else {
            "› "
        });
    let mut state = ListState::default().with_selected(if selected < count {
        Some(selected.saturating_sub(offset))
    } else {
        None
    });
    frame.render_stateful_widget(list, split[0], &mut state);
    if count == 0 {
        let empty = if app.page == Page::Devices {
            if app.search.as_ref().is_some_and(|q| !q.is_empty()) {
                "No matching devices.\nEsc clears the filter."
            } else if !app.show_incompatible && app.incompatible_count() > 0 {
                "No compatible devices.\nu · show incompatible devices\nr · refresh"
            } else {
                "No devices yet.\nConnect a device or start an emulator.\nd · configuration diagnostics\nr · refresh"
            }
        } else if app.launch.entries.is_empty() && flimru::project::is_builtin(&app.launch) {
            if app.targets().is_empty() {
                "No lib/main.dart.\nEsc · choose a device for a custom run\nOr add .vscode/launch.json."
            } else {
                "No lib/main.dart.\no · custom run with another entry\nOr add .vscode/launch.json."
            }
        } else if app.launch.entries.is_empty() && app.targets().is_empty() {
            "Empty configurations array.\nEsc · choose a device for a custom run\nr · reload after adding a configuration"
        } else if app.launch.entries.is_empty() {
            "Empty configurations array.\no · custom run\nr · reload after adding a configuration"
        } else if app.search.as_ref().is_some_and(|query| !query.is_empty()) {
            "No text-filter matches.\nEsc clears the filter.\nu · show unavailable"
        } else if app.availability_counts().2 > 0 {
            "Checking availability…\nYou can inspect entries with u."
        } else {
            "No runnable configurations.\nu · show unavailable\ni · configuration diagnostics"
        };
        frame.render_widget(
            Paragraph::new(empty)
                .wrap(Wrap { trim: false })
                .style(Style::default().fg(MUTED)),
            split[0].inner(ratatui::layout::Margin {
                horizontal: 3,
                vertical: 2,
            }),
        );
    }
    if split[1].width == 0 {
        return;
    }
    let detail = if app.page == Page::Devices {
        if let Some(device) = app.visible_devices().get(app.device_index) {
            vec![
                Line::styled(device.name.clone(), Style::default().fg(ACCENT).bold()),
                Line::raw(""),
                Line::raw(format!("ID  {}", device.id)),
                Line::raw(format!("Platform  {}", device.platform)),
                Line::raw(""),
                Line::raw(if app.platforms.incompatible(device).is_some() {
                    "This project does not support this device's platform."
                } else if device.available {
                    "Seen in the last successful discovery."
                } else {
                    "This target is cached. You can launch it while discovery is still running."
                }),
                Line::raw(""),
                Line::raw(if device.favorite {
                    "★ Favorite — click the star or press f to remove."
                } else {
                    "Click ☆ or press f to save as a favorite."
                }),
                Line::raw(""),
                Line::raw(if app.platforms.incompatible(device).is_some() {
                    "u → hide incompatible devices"
                } else {
                    "Enter → choose configuration"
                }),
            ]
        } else {
            vec![
                Line::raw("Discovery runs in the background."),
                Line::raw("You can select saved favorites immediately."),
            ]
        }
    } else {
        app.diagnostics_lines().into_iter().map(Line::raw).collect()
    };
    let mut detail = detail;
    if app.page == Page::Devices && !app.launch.warnings.is_empty() {
        detail.push(Line::raw(""));
        detail.extend(app.catalog_warning_lines().into_iter().map(Line::raw));
    }
    frame.render_widget(
        Paragraph::new(detail)
            .block(panel(" Details ".into()))
            .wrap(Wrap { trim: false }),
        split[1],
    );
}

fn terminal_color(color: vt100::Color) -> Color {
    match color {
        vt100::Color::Default => Color::Reset,
        vt100::Color::Idx(index) => Color::Indexed(index),
        vt100::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

fn console_line<'a>(cells: impl Iterator<Item = &'a vt100::Cell>) -> Line<'a> {
    let mut spans = Vec::new();
    let mut plain = String::new();
    let mut ansi_colors = false;
    for cell in cells {
        if cell.is_wide_continuation() {
            continue;
        }
        let mut style = Style::default();
        ansi_colors |=
            cell.fgcolor() != vt100::Color::Default || cell.bgcolor() != vt100::Color::Default;
        if cell.fgcolor() != vt100::Color::Default {
            style = style.fg(terminal_color(cell.fgcolor()));
        }
        if cell.bgcolor() != vt100::Color::Default {
            style = style.bg(terminal_color(cell.bgcolor()));
        }
        if cell.bold() {
            style = style.bold();
        }
        if cell.italic() {
            style = style.italic();
        }
        if cell.underline() {
            style = style.underlined();
        }
        if cell.dim() {
            style = style.dim();
        }
        if cell.inverse() {
            style = style.reversed();
        }
        let text = if cell.has_contents() {
            cell.contents()
        } else {
            " "
        };
        plain.push_str(text);
        spans.push(Span::styled(text, style));
    }
    if !ansi_colors && let Some(color) = crate::console_style::fallback_color(&plain) {
        for span in &mut spans {
            span.style = span.style.fg(color);
        }
    }
    Line::from(spans)
}

pub fn console_start_row(
    screen: &vt100::Screen,
    snapshot_offset: Option<usize>,
    height: u16,
) -> u16 {
    let hidden = if snapshot_offset.is_some() {
        screen.size().0.saturating_sub(height)
    } else {
        0
    };
    hidden.saturating_sub(snapshot_offset.unwrap_or(0).min(u16::MAX as usize) as u16)
}

fn console(
    frame: &mut Frame,
    screen: &vt100::Screen,
    scrollback_len: usize,
    snapshot_offset: Option<usize>,
    error_summary: Option<&str>,
    area: Rect,
    title: &str,
) {
    let offset = snapshot_offset.unwrap_or(screen.scrollback());
    let block = panel(format!(
        "{title}{}",
        if offset > 0 { " · scrollback " } else { "" }
    ));
    let inner = block.inner(area);
    let available = Rect::new(
        inner.x,
        inner.y,
        inner.width.saturating_sub(1),
        inner.height,
    );
    let content = failure_body(available, error_summary);
    let track = Rect::new(
        inner.right().saturating_sub(1),
        content.y,
        inner.width.min(1),
        content.height,
    );
    frame.render_widget(block, area);
    if let Some(summary) = error_summary {
        frame.render_widget(
            Paragraph::new(format!("Failed: {summary}"))
                .wrap(ratatui::widgets::Wrap { trim: true })
                .style(Style::default().fg(Color::Rgb(255, 128, 142))),
            Rect::new(
                available.x,
                available.y,
                available.width,
                content.y - available.y,
            ),
        );
    }
    let (rows, cols) = screen.size();
    let hidden_rows = if snapshot_offset.is_some() {
        rows.saturating_sub(content.height)
    } else {
        0
    };
    let start_row = console_start_row(screen, snapshot_offset, content.height);
    let capacity = scrollback_len.saturating_add(usize::from(hidden_rows));
    let lines: Vec<_> = (0..rows.saturating_sub(start_row).min(content.height))
        .map(|row| {
            console_line(
                (0..cols.min(content.width)).filter_map(|col| screen.cell(start_row + row, col)),
            )
        })
        .collect();
    frame.render_widget(Paragraph::new(Text::from(lines)), content);
    let mut scrollbar = ScrollbarState::new(capacity.saturating_add(1))
        .viewport_content_length(usize::from(rows.min(content.height)))
        .position(capacity.saturating_sub(offset));
    frame.render_stateful_widget(
        Scrollbar::new(ScrollbarOrientation::VerticalRight)
            .begin_symbol(None)
            .end_symbol(None)
            .track_symbol(Some("│"))
            .thumb_symbol("█")
            .style(Style::default().fg(if capacity > 0 { ACCENT } else { MUTED })),
        track,
        &mut scrollbar,
    );
}

fn actions_overlay(frame: &mut Frame, app: &App) {
    let actions = available_actions(app);
    let (modal, list, footer) = action_menu_layout(frame.area(), actions.len());
    frame.render_widget(Clear, modal);
    frame.render_widget(panel(" Actions · Ctrl+p / Esc close ".into()), modal);
    let width = list.width.saturating_sub(1);
    let rows = actions
        .iter()
        .skip(app.action_offset)
        .take(list.height as usize)
        .enumerate();
    for (row, action) in rows {
        let hint_width = (action.shortcut.chars().count() as u16).min(width);
        let label_width = width.saturating_sub(hint_width + 5) as usize;
        let label: String = action.label.chars().take(label_width).collect();
        let hint = format!("{:>width$}", action.shortcut, width = hint_width as usize);
        let selected = app.action_offset + row == app.action_index;
        let line = Line::from(vec![
            Span::raw(if selected { "› " } else { "  " }),
            Span::raw(format!("{label:<label_width$}  ")),
            Span::styled(hint, Style::default().fg(MUTED)),
        ]);
        frame.render_widget(
            Paragraph::new(line).style(if selected {
                Style::default().bg(Color::Rgb(34, 64, 78)).fg(Color::White)
            } else {
                Style::default()
            }),
            Rect::new(list.x, list.y + row as u16, width, 1),
        );
    }
    if actions.len() > usize::from(list.height) {
        let mut state = ScrollbarState::new(actions.len())
            .position(app.action_index)
            .viewport_content_length(list.height as usize);
        frame.render_stateful_widget(
            Scrollbar::new(ScrollbarOrientation::VerticalRight)
                .begin_symbol(None)
                .end_symbol(None)
                .style(Style::default().fg(ACCENT)),
            list,
            &mut state,
        );
    }
    let hint = match actions.get(app.action_index).map(|item| item.action) {
        Some(MouseAction::BatchHotCommand(flimru::batch_commands::HotCommand::Reload)) => {
            "Hot reload · input requests"
        }
        Some(MouseAction::BatchHotCommand(flimru::batch_commands::HotCommand::Restart)) => {
            "Hot restart · input requests"
        }
        _ => "↑↓ / wheel · Enter / click",
    };
    frame.render_widget(
        Paragraph::new(hint).style(Style::default().fg(MUTED)),
        footer,
    );
}

struct DiagnosticsLayout {
    popup: Rect,
    inner: Rect,
    content: Rect,
    lines: Vec<Line<'static>>,
    max_scroll: u16,
}

fn diagnostics_layout(app: &App, area: Rect) -> DiagnosticsLayout {
    let popup = Rect::new(
        area.x + 1,
        area.y + 1,
        area.width.saturating_sub(2),
        area.height.saturating_sub(2),
    );
    let inner = panel(" Diagnostics ".into()).inner(popup);
    let content = Rect::new(
        inner.x,
        inner.y,
        inner.width,
        inner.height.saturating_sub(1),
    );
    let mut lines = Vec::<Line>::new();
    for source in app.diagnostics_lines() {
        let mut line = String::new();
        for word in source.split_whitespace() {
            if !line.is_empty()
                && Line::raw(format!("{line} {word}")).width() > usize::from(content.width)
            {
                lines.push(Line::raw(std::mem::take(&mut line)));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            for character in word.chars() {
                if Line::raw(format!("{line}{character}")).width() > usize::from(content.width)
                    && !line.is_empty()
                {
                    lines.push(Line::raw(std::mem::take(&mut line)));
                }
                line.push(character);
            }
        }
        lines.push(Line::raw(line));
        lines.push(Line::raw(""));
    }
    let max_scroll = lines
        .len()
        .saturating_sub(usize::from(content.height))
        .min(u16::MAX as usize) as u16;
    DiagnosticsLayout {
        popup,
        inner,
        content,
        lines,
        max_scroll,
    }
}

pub(super) fn clamp_diagnostics_scroll(app: &mut App, area: Rect) {
    if app.diagnostics_open {
        app.diagnostics_offset = app
            .diagnostics_offset
            .min(diagnostics_layout(app, area).max_scroll);
    }
}

fn diagnostics_overlay(frame: &mut Frame, app: &App) {
    let layout = diagnostics_layout(app, frame.area());
    frame.render_widget(Clear, layout.popup);
    frame.render_widget(
        Paragraph::new(layout.lines).scroll((app.diagnostics_offset.min(layout.max_scroll), 0)),
        layout.content,
    );
    frame.render_widget(
        Paragraph::new("↑↓ scroll · Esc close").style(Style::default().fg(ACCENT)),
        Rect::new(
            layout.inner.x,
            layout.inner.bottom().saturating_sub(1),
            layout.inner.width,
            1,
        ),
    );
    frame.render_widget(panel(" Diagnostics ".into()), layout.popup);
}

fn help_overlay(frame: &mut Frame, app: &App) {
    let area = frame.area();
    let width = area.width.saturating_sub(4).min(76);
    let height = area.height.saturating_sub(2).min(10);
    let modal = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    frame.render_widget(Clear, modal);
    let text = if app.showing_operation_details() {
        "Latest operation outcome\n↑↓ PgUp/PgDn scroll\nHome / End: first / last\nEsc / Enter / i: back\nLive message; not snapshot\nCtrl+p menu · Esc back\nProcess controls: Actions\nCtrl+q quit · any key closes"
    } else if app
        .review
        .as_ref()
        .is_some_and(|view| view.showing_source_details())
    {
        "Frozen source details\n↑↓ PgUp/PgDn scroll\nHome / End: first / last\nEsc / Enter / i: back\nQuery and position preserved\nCtrl+p menu · Ctrl+g top\nProcess controls: Actions\nCtrl+q quit · any key closes"
    } else if app.reviewing() && app.review.as_ref().is_some_and(|view| view.editing()) {
        "Query editing\nType / paste: query text\nEnter: read matches\nEsc: stop editing\nCtrl+s: edit query\nCtrl+p menu · Ctrl+g top\nProcess controls: Actions\nCtrl+q quit · any key closes"
    } else if app.reviewing() {
        "Ctrl+g top · Ctrl+p menu\nCtrl+b/f tabs · Ctrl+d pick\nCtrl+n add · Ctrl+w close\nCtrl+s edit · n/N matches\nf filter · i source\nr refresh · Esc resume\nProcess controls: Actions\nCtrl+q quit · any key closes"
    } else if app.page == Page::Configs {
        "Enter run · o custom run\ni explain · u unavailable\n/ filter · r reload\nEsc back to devices\nCtrl+g top · Ctrl+p menu\nCtrl+n add · Ctrl+b/f tabs\nCtrl+q quit\nAny key / click closes help"
    } else if app.page == Page::Devices && (app.show_incompatible || app.incompatible_count() > 0) {
        "Enter choose · f favorite\nu toggle incompatible\n/ filter · r refresh\nm multi · Space check\nCtrl+g top · Ctrl+p menu\nCtrl+n add · Ctrl+b/f tabs\nCtrl+q quit\nAny key / click closes help"
    } else {
        "Ctrl+g top · ←→ Enter select\nCtrl+w close ended tab\nCtrl+p menu · Ctrl+n add\nCtrl+b/f switch consoles\nCtrl+d devices · Ctrl+x stop\nCtrl+a slow · Ctrl+e select\nCtrl+q quit · Esc return\nAny key / click: close"
    };
    let title = if cfg!(unix) && width >= 40 {
        " Keyboard and mouse · Ctrl+t detach "
    } else {
        " Keyboard and mouse "
    };
    frame.render_widget(
        Paragraph::new(text)
            .block(panel(title.into()))
            .wrap(Wrap { trim: false }),
        modal,
    );
}

fn quit_overlay(frame: &mut Frame, running: usize) {
    let (modal, quit, cancel) = quit_modal(frame.area());
    frame.render_widget(Clear, modal);
    frame.render_widget(panel(" Quit Flimru? ".into()), modal);
    let inner = modal.inner(ratatui::layout::Margin {
        horizontal: 2,
        vertical: 1,
    });
    let message = if cfg!(unix) && running > 1 {
        "All active Flutter sessions will stop.\nCtrl+t detaches and keeps them running."
    } else if cfg!(unix) && running == 1 {
        "The active Flutter session will stop.\nCtrl+t detaches and keeps it running."
    } else if running > 1 {
        "All active Flutter sessions will be stopped."
    } else if running == 1 {
        "The active Flutter session will be stopped."
    } else {
        "Close the launcher?"
    };
    frame.render_widget(
        Paragraph::new(message)
            .style(Style::default().fg(MUTED))
            .wrap(Wrap { trim: false }),
        Rect::new(
            inner.x,
            inner.y,
            inner.width,
            quit.y.saturating_sub(inner.y),
        ),
    );
    frame.render_widget(
        Paragraph::new("[ Quit ]").style(Style::default().fg(Color::Yellow)),
        quit,
    );
    frame.render_widget(
        Paragraph::new("[ Cancel ]").style(Style::default().fg(ACCENT).bold()),
        cancel,
    );
    frame.render_widget(
        Paragraph::new("Enter/Y Quit  Esc/N Cancel").style(Style::default().fg(MUTED)),
        Rect::new(inner.x, modal.bottom().saturating_sub(2), inner.width, 1),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;
    use flimru::device::Device;
    use ratatui::{Terminal, backend::TestBackend, style::Modifier};

    fn click(x: u16, y: u16) -> MouseEvent {
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: x,
            row: y,
            modifiers: KeyModifiers::NONE,
        }
    }

    fn row_text(buffer: &ratatui::buffer::Buffer, area: Rect, y: u16) -> String {
        (area.x..area.right())
            .map(|x| buffer[(x, y)].symbol())
            .collect()
    }

    #[test]
    fn console_text_borrows_cells_without_losing_wide_or_combining_characters() {
        let mut parser = vt100::Parser::new(1, 12, 0);
        parser.process("\x1b[31mA界e\u{301}\x1b[0m!".as_bytes());
        let screen = parser.screen();
        let line = console_line((0..12).filter_map(|column| screen.cell(0, column)));
        assert!(
            line.spans
                .iter()
                .all(|span| matches!(span.content, std::borrow::Cow::Borrowed(_)))
        );
        let text: String = line
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        assert_eq!(text.trim_end(), "A界e\u{301}!");
        assert_eq!(line.spans[1].style.fg, Some(Color::Indexed(1)));
        assert_eq!(line.spans[2].content, "e\u{301}");
    }

    #[test]
    fn console_preserves_ansi_palette_rgb_background_and_modifiers() {
        let mut parser = vt100::Parser::new(5, 60, 10);
        parser.process(b"\x1b[1;3;4;31;44mRED\x1b[0m plain\r\n\x1b[38;5;208mINDEX\x1b[0m\r\n\x1b[38;2;12;200;99mRGB\x1b[0m\r\nWARNING: \x1b[35mcustom\x1b[0m body");
        let mut terminal = Terminal::new(TestBackend::new(64, 7)).unwrap();
        terminal
            .draw(|frame| {
                console(
                    frame,
                    parser.screen(),
                    0,
                    None,
                    None,
                    frame.area(),
                    " Test ",
                )
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let red = &buffer[(1, 1)];
        assert_eq!(red.fg, Color::Indexed(1));
        assert_eq!(red.bg, Color::Indexed(4));
        assert!(
            red.modifier
                .contains(Modifier::BOLD | Modifier::ITALIC | Modifier::UNDERLINED)
        );
        assert_eq!(buffer[(5, 1)].fg, Color::Reset);
        assert_eq!(buffer[(1, 2)].fg, Color::Indexed(208));
        assert_eq!(buffer[(1, 3)].fg, Color::Rgb(12, 200, 99));
        // Do not repaint an ANSI-authored line, including its reset-to-default cells.
        assert_eq!(buffer[(1, 4)].fg, Color::Reset);
        assert_eq!(buffer[(10, 4)].fg, Color::Indexed(5));
    }

    #[test]
    fn plain_severity_colors_work_in_live_and_saved_console() {
        let mut parser = vt100::Parser::new(3, 60, 10);
        parser.process(b"flutter: [Orders] WARNING: retry\r\nflutter: [Orders] SEVERE: failed");
        let mut terminal = Terminal::new(TestBackend::new(64, 5)).unwrap();
        for snapshot in [None, Some(0)] {
            terminal
                .draw(|frame| {
                    console(
                        frame,
                        parser.screen(),
                        0,
                        snapshot,
                        None,
                        frame.area(),
                        " Test ",
                    )
                })
                .unwrap();
            assert_eq!(
                terminal.backend().buffer()[(1, 1)].fg,
                Color::Rgb(255, 205, 112)
            );
            assert_eq!(
                terminal.backend().buffer()[(1, 2)].fg,
                Color::Rgb(255, 128, 142)
            );
        }
    }

    #[test]
    fn every_menu_command_remains_visible_and_clickable_at_all_supported_sizes() {
        let mut app = crate::tests::app();
        app.last_log = Some(vt100::Parser::new(2, 2, 0));
        for page in [Page::Devices, Page::Configs, Page::Console, Page::LastLog] {
            app.page = page;
            for (width, height) in [(34, 12), (80, 24), (120, 40)] {
                let area = Rect::new(0, 0, width, height);
                assert!(
                    controls(&app, body_layout(area)[0])
                        .iter()
                        .any(|control| control.action == MouseAction::Actions)
                );
                app.actions_open = true;
                let actions = available_actions(&app);
                let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                for index in 0..actions.len() {
                    app.action_index = index;
                    update_action_viewport(&mut app, area);
                    terminal.draw(|frame| draw(frame, &app)).unwrap();
                    let (_, list, _) = action_menu_layout(area, actions.len());
                    let row = list.y + (index - app.action_offset) as u16;
                    assert!(row < list.bottom());
                    assert_eq!(
                        mouse_action(&app, area, click(list.x + 1, row)),
                        Some(MouseAction::SelectAction(index))
                    );
                    assert!(
                        row_text(terminal.backend().buffer(), list, row)
                            .contains(actions[index].shortcut)
                    );
                }
                app.actions_open = false;
            }
        }
    }

    #[test]
    fn multi_checkboxes_and_console_switches_match_rendered_targets() {
        let mut app = crate::tests::app();
        app.multi = true;
        let device = app.devices[0].clone();
        app.marked_devices = vec![device.clone()];
        for (width, height) in [(34, 12), (80, 24), (120, 40)] {
            let area = Rect::new(0, 0, width, height);
            app.page = Page::Devices;
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal.draw(|f| draw(f, &app)).unwrap();
            let inner = panel(String::new()).inner(picker_layout(body_layout(area)[2])[0]);
            assert!(row_text(terminal.backend().buffer(), inner, inner.y).contains("[x]"));
            assert_eq!(
                mouse_action(&app, area, click(inner.x + 3, inner.y)),
                Some(MouseAction::ToggleFavorite(0))
            );
            assert_eq!(
                mouse_action(&app, area, click(inner.x + 6, inner.y)),
                Some(MouseAction::ToggleDevice(0))
            );
            app.runs = vec![
                crate::runs::Run::failed(device.clone(), "Demo".into(), "test".into(), 8, 40),
                crate::runs::Run::failed(device.clone(), "Demo".into(), "test".into(), 8, 40),
            ];
            app.switch_run(0);
            terminal.draw(|f| draw(f, &app)).unwrap();
            let nav = body_layout(area)[1];
            assert!(row_text(terminal.backend().buffer(), nav, nav.y).contains("1○"));
            for (index, tab) in session_tabs(&app, nav).iter().enumerate() {
                assert_eq!(
                    mouse_action(&app, area, click(tab.x + 1, nav.y)),
                    Some(MouseAction::SwitchConsole(index))
                );
                assert_eq!(
                    mouse_action(&app, area, click(tab.right() - 1, nav.y)),
                    Some(MouseAction::CloseConsole(index))
                );
            }
            app.actions_open = true;
            for index in 0..available_actions(&app).len() {
                app.action_index = index;
                update_action_viewport(&mut app, area);
                terminal.draw(|f| draw(f, &app)).unwrap();
                let (_, list, _) = action_menu_layout(area, available_actions(&app).len());
                assert_eq!(
                    mouse_action(
                        &app,
                        area,
                        click(list.x + 1, list.y + (index - app.action_offset) as u16)
                    ),
                    Some(MouseAction::SelectAction(index))
                );
            }
            app.actions_open = false;
        }
    }

    #[test]
    fn narrow_tab_title_keeps_both_device_and_flavor_when_they_fit() {
        assert_eq!(
            fit_tab_title("Pixel 9 Pro", "staging", 14),
            "Pixel… · stag…"
        );
        assert_eq!(
            fit_tab_title("iPhone 17 Pro", "staging", 23),
            "iPhone 17 Pro · staging"
        );
        assert_eq!(fit_tab_title("Demo phone", "", 16), "Demo phone");
    }

    #[test]
    fn all_eight_session_tabs_and_close_targets_fit_without_overlap() {
        let mut app = crate::tests::app();
        let mut device = app.devices[0].clone();
        device.name = "Very long phone 📱 with a wide display 日本語".into();
        app.runs = (0..crate::runs::MAX_RUNS)
            .map(|index| {
                crate::runs::Run::failed(
                    device.clone(),
                    format!("Configuration {index}"),
                    "ended".into(),
                    8,
                    40,
                )
            })
            .collect();
        for (width, height) in [(34, 12), (34, 13), (52, 18), (76, 24), (120, 40), (191, 45)] {
            let area = Rect::new(0, 0, width, height);
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            for page in [Page::Devices, Page::Configs, Page::Console] {
                app.page = page;
                terminal.draw(|frame| draw(frame, &app)).unwrap();
                let strip = body_layout(area)[1];
                let tabs = session_tabs(&app, strip);
                assert_eq!(tabs.len(), 8);
                for (index, tab) in tabs.iter().enumerate() {
                    assert_eq!(tab.height, 1);
                    assert!(tab.width >= 4 && tab.right() <= width);
                    assert!(tab.bottom() <= strip.bottom());
                    for other in &tabs[index + 1..] {
                        assert!(tab.intersection(*other).is_empty());
                    }
                    assert_eq!(
                        mouse_action(&app, area, click(tab.x + 1, tab.y)),
                        Some(MouseAction::SwitchConsole(index))
                    );
                    let close = tab_close_rect(*tab);
                    assert_eq!(
                        terminal.backend().buffer()[(close.x, close.y)].symbol(),
                        "×"
                    );
                    assert_eq!(
                        mouse_action(&app, area, click(close.x, close.y)),
                        Some(MouseAction::CloseConsole(index))
                    );
                    assert_eq!(
                        terminal.backend().buffer()[(tab.x + 1, tab.y)].symbol(),
                        (index + 1).to_string()
                    );
                }
            }
        }
    }

    #[test]
    fn every_top_action_is_visible_when_focused_and_matches_its_pointer_target() {
        let mut app = crate::tests::app();
        app.last_log = Some(vt100::Parser::new(10, 40, 0));
        app.selected_device = app.devices.first().cloned();
        let device = app.devices[0].clone();
        app.runs = vec![
            crate::runs::Run::failed(device.clone(), "Demo".into(), "one".into(), 8, 40),
            crate::runs::Run::failed(device, "Demo".into(), "two".into(), 8, 40),
        ];
        for page in [Page::Devices, Page::Configs, Page::Console, Page::LastLog] {
            app.page = page;
            for (width, height) in [(34, 12), (52, 18), (76, 24), (120, 40), (191, 45)] {
                let area = Rect::new(0, 0, width, height);
                let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                for target in top_targets(&app) {
                    app.top_focus = Some(target);
                    update_top_viewport(&mut app, area);
                    terminal.draw(|f| draw(f, &app)).unwrap();
                    let parts = body_layout(area);
                    let rect = match target {
                        TopFocus::Toolbar(action) => {
                            controls(&app, parts[0])
                                .into_iter()
                                .find(|c| c.action == action)
                                .unwrap()
                                .rect
                        }
                        TopFocus::Navigation(index) => {
                            if has_session_tabs(&app) {
                                session_tabs(&app, parts[1])[index]
                            } else {
                                navigation_tabs(parts[1])[index].1
                            }
                        }
                    };
                    assert!(rect.width > 0 && rect.right() <= width);
                    assert_eq!(top_hit(&app, area, click(rect.x, rect.y)), Some(target));
                    assert_eq!(
                        mouse_action(&app, area, click(rect.x, rect.y)),
                        focused_top_action(&app)
                    );
                    assert_eq!(terminal.backend().buffer()[(rect.x, rect.y)].symbol(), "›");
                    let controls = controls(&app, parts[0]);
                    for (i, left) in controls.iter().enumerate() {
                        for right in &controls[i + 1..] {
                            assert!(left.rect.intersection(right.rect).is_empty());
                        }
                    }
                    for action in [MouseAction::Actions, MouseAction::Help, MouseAction::Quit] {
                        assert!(controls.iter().any(|c| c.action == action));
                    }
                }
            }
        }
    }

    #[test]
    fn toolbar_pointer_hits_use_the_last_drawn_viewport() {
        let mut app = crate::tests::app();
        let area = Rect::new(0, 0, 34, 12);
        focus_top(&mut app, false);
        update_top_viewport(&mut app, area);
        let next = controls(&app, body_layout(area)[0])
            .into_iter()
            .find(|c| c.action == MouseAction::NextOrRun)
            .unwrap();
        step_top(&mut app, 1);
        step_top(&mut app, 1);
        app.mouse(click(next.rect.x, next.rect.y), area).unwrap();
        assert_eq!(app.page, Page::Configs);
        assert!(app.top_focus.is_none());
    }

    #[test]
    fn filter_field_apply_and_clear_have_pointer_targets() {
        let mut app = crate::tests::app();
        let area = Rect::new(0, 0, 34, 12);
        let status = body_layout(area)[3];
        assert_eq!(
            mouse_action(&app, area, click(status.x, status.y)),
            Some(MouseAction::Filter)
        );
        app.search = Some("phone".into());
        let (apply, clear) = search_buttons(status);
        assert_eq!(
            mouse_action(&app, area, click(apply.x, apply.y)),
            Some(MouseAction::ApplyFilter)
        );
        assert_eq!(
            mouse_action(&app, area, click(clear.x, clear.y)),
            Some(MouseAction::ClearFilter)
        );
    }

    #[test]
    fn action_scrollbar_positions_do_not_activate_commands_and_tiny_exit_is_clickable() {
        let mut app = crate::tests::app();
        app.actions_open = true;
        let area = Rect::new(0, 0, 34, 12);
        let count = available_actions(&app).len();
        let (_, list, _) = action_menu_layout(area, count);
        assert_eq!(
            mouse_action(&app, area, click(list.right() - 1, list.y)),
            Some(MouseAction::ScrollActions(0))
        );
        assert_eq!(
            mouse_action(&app, area, click(list.right() - 1, list.bottom() - 1)),
            Some(MouseAction::ScrollActions(count - 1))
        );
        app.actions_open = false;
        let tiny = Rect::new(0, 0, 20, 5);
        let (quit, cancel) = small_exit_buttons(tiny).unwrap();
        assert_eq!(
            mouse_action(&app, tiny, click(quit.x, quit.y)),
            Some(MouseAction::Quit)
        );
        app.quit_confirmation = true;
        assert_eq!(
            mouse_action(&app, tiny, click(quit.x, quit.y)),
            Some(MouseAction::ConfirmQuit)
        );
        assert_eq!(
            mouse_action(&app, tiny, click(cancel.x, cancel.y)),
            Some(MouseAction::CancelQuit)
        );
    }

    #[test]
    fn menu_clicks_follow_drawn_rows_while_keyboard_scroll_is_pending() {
        let mut app = crate::tests::app();
        app.actions_open = true;
        let area = Rect::new(0, 0, 34, 12);
        update_action_viewport(&mut app, area);
        let actions = available_actions(&app);
        let help = actions
            .iter()
            .position(|item| item.action == MouseAction::Help)
            .unwrap();
        app.action_index = help;
        update_action_viewport(&mut app, area);
        let (_, list, _) = action_menu_layout(area, actions.len());
        assert!(help - app.action_offset < usize::from(list.height));
        let row = list.y + (help - app.action_offset) as u16;
        app.action_index = actions.len() - 1; // Keyboard selection awaits a draw.
        app.mouse(click(list.x + 1, row), area).unwrap();
        assert!(app.help);
        assert!(!app.quit_confirmation);
    }

    #[test]
    fn menu_scrollbar_drag_never_sends_a_command_and_help_fits_the_minimum_size() {
        let mut app = crate::tests::app();
        app.actions_open = true;
        let area = Rect::new(0, 0, 34, 12);
        let count = available_actions(&app).len();
        let (_, list, _) = action_menu_layout(area, count);
        app.mouse(click(list.right() - 1, list.bottom() - 1), area)
            .unwrap();
        assert_eq!(app.action_index, count - 1);
        let mut event = click(list.right() - 1, list.y);
        event.kind = MouseEventKind::Drag(MouseButton::Left);
        app.mouse(event, area).unwrap();
        assert_eq!(app.action_index, 0);
        assert!(app.actions_open && !app.quit_confirmation);
        app.actions_open = false;
        app.help = true;
        let mut terminal = Terminal::new(TestBackend::new(34, 12)).unwrap();
        terminal.draw(|frame| draw(frame, &app)).unwrap();
        let text = (0..12)
            .map(|row| row_text(terminal.backend().buffer(), area, row))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("Any key / click: close"));
        assert!(text.contains("Ctrl+p menu"));
    }

    #[test]
    fn spare_row_and_borders_do_not_select_an_item() {
        let inner = Rect::new(3, 4, 20, 5);
        assert_eq!(list_hit(inner, 20, 25, 0, 4, 4), Some(19));
        assert_eq!(list_hit(inner, 20, 25, 0, 4, 6), Some(20));
        assert_eq!(list_hit(inner, 20, 25, 0, 4, 8), None);
        assert_eq!(list_hit(inner, 20, 25, 0, 2, 4), None);
        assert_eq!(list_hit(inner, 20, 25, 0, 23, 4), None);
        assert_eq!(list_hit(inner, 20, 0, 0, 4, 4), None);
    }

    #[test]
    fn device_clicks_match_rendered_scrolled_rows_at_every_layout_size() {
        let mut app = crate::tests::app();
        app.devices = (0..25)
            .map(|index| Device {
                id: format!("device-{index}"),
                name: format!("Device #{index}"),
                platform: "android".into(),
                available: true,
                modes: Default::default(),
                favorite: false,
            })
            .collect();
        app.device_index = 20;
        for (width, height) in [(34, 12), (80, 24), (120, 40)] {
            let area = Rect::new(0, 0, width, height);
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal.draw(|frame| draw(frame, &app)).unwrap();
            let inner = panel(String::new()).inner(picker_layout(body_layout(area)[2])[0]);
            let offset = list_offset(20, 25, inner.height, 0);
            for row in 0..usize::from(inner.height / 2) {
                let index = offset + row;
                let y = inner.y + row as u16 * 2;
                assert!(
                    row_text(terminal.backend().buffer(), inner, y)
                        .contains(&format!("Device #{index}"))
                );
                assert_eq!(
                    mouse_action(&app, area, click(inner.x + 6, y)),
                    Some(MouseAction::SelectDevice(index))
                );
                assert_eq!(terminal.backend().buffer()[(inner.x + 3, y)].symbol(), "☆");
                assert_eq!(
                    mouse_action(&app, area, click(inner.x + 3, y)),
                    Some(MouseAction::ToggleFavorite(index))
                );
                assert_eq!(
                    mouse_action(&app, area, click(inner.x + 3, y + 1)),
                    Some(MouseAction::SelectDevice(index))
                );
            }
            if inner.height % 2 == 1 {
                assert_eq!(
                    mouse_action(&app, area, click(inner.x + 6, inner.bottom() - 1)),
                    None
                );
            }
        }
    }

    #[test]
    fn clicking_upper_visible_item_keeps_the_viewport_and_row_label() {
        let mut app = crate::tests::app();
        app.devices = (0..25)
            .map(|index| Device {
                id: format!("device-{index}"),
                name: format!("Device #{index}"),
                platform: "android".into(),
                available: true,
                modes: Default::default(),
                favorite: false,
            })
            .collect();
        for (width, height) in [(34, 12), (80, 24), (120, 40)] {
            let area = Rect::new(0, 0, width, height);
            app.device_index = 20;
            app.device_list_offset = 0;
            update_picker_viewport(&mut app, area);
            let offset = app.device_list_offset;
            let inner = panel(String::new()).inner(picker_layout(body_layout(area)[2])[0]);
            assert_eq!(
                mouse_action(&app, area, click(inner.x + 6, inner.y)),
                Some(MouseAction::SelectDevice(offset))
            );
            app.device_index = offset;
            update_picker_viewport(&mut app, area);
            assert_eq!(app.device_list_offset, offset);
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal.draw(|frame| draw(frame, &app)).unwrap();
            assert!(
                row_text(terminal.backend().buffer(), inner, inner.y)
                    .contains(&format!("Device #{offset}"))
            );
            assert_eq!(
                mouse_action(&app, area, click(inner.x + 3, inner.y)),
                Some(MouseAction::ToggleFavorite(offset))
            );
        }
    }

    #[test]
    fn viewport_clamps_after_list_changes_and_reveals_offscreen_selection() {
        assert_eq!(list_offset(20, 25, 10, 16), 16);
        assert_eq!(list_offset(16, 25, 10, 16), 16);
        assert_eq!(list_offset(15, 25, 10, 16), 15);
        assert_eq!(list_offset(21, 25, 10, 16), 17);
        assert_eq!(list_offset(3, 4, 10, 16), 0);
        assert_eq!(list_offset(20, 25, 20, 16), 15);
        assert_eq!(list_offset(0, 0, 10, 16), 0);
    }

    #[test]
    fn reload_actions_match_each_picker_page() {
        let mut app = crate::tests::app();
        let actions = available_actions(&app);
        assert!(
            actions
                .iter()
                .any(|item| { item.action == MouseAction::Refresh && item.shortcut == "r" })
        );
        assert!(
            actions
                .iter()
                .any(|item| { item.action == MouseAction::ReloadConfigs && item.shortcut == "c" })
        );

        app.page = Page::Configs;
        let actions = available_actions(&app);
        assert!(
            !actions
                .iter()
                .any(|item| item.action == MouseAction::Refresh)
        );
        assert!(
            actions.iter().any(|item| {
                item.action == MouseAction::ReloadConfigs && item.shortcut == "r / c"
            })
        );
        for compact in [false, true] {
            let buttons = toolbar_buttons(&app, compact);
            assert!(buttons.iter().any(|button| {
                button.label == "Reload" && button.action == MouseAction::ReloadConfigs
            }));
        }
    }

    #[test]
    fn configuration_rows_and_toolbar_buttons_use_rendered_hit_regions() {
        let mut app = crate::tests::app();
        app.page = Page::Configs;
        app.selected_device = app
            .devices
            .iter()
            .find(|d| d.id == "android-device")
            .cloned();
        app.settle_availability();
        for (width, height) in [(34, 12), (80, 24), (120, 40)] {
            let area = Rect::new(0, 0, width, height);
            let inner = panel(String::new()).inner(picker_layout(body_layout(area)[2])[0]);
            assert_eq!(
                mouse_action(&app, area, click(inner.x + 3, inner.y)),
                Some(MouseAction::SelectConfig(0))
            );
            for control in controls(&app, body_layout(area)[0]) {
                assert_eq!(
                    mouse_action(&app, area, click(control.rect.x, control.rect.y)),
                    Some(control.action)
                );
            }
            assert!(
                controls(&app, body_layout(area)[0])
                    .iter()
                    .any(|control| control.action == MouseAction::Quit)
            );
        }
    }

    #[test]
    fn quit_confirmation_shows_stop_and_detach_even_at_minimum_size() {
        for running in [1, 2] {
            let mut terminal = Terminal::new(TestBackend::new(34, 12)).unwrap();
            terminal.draw(|frame| quit_overlay(frame, running)).unwrap();
            let buffer = terminal.backend().buffer();
            let text = (0..12)
                .map(|y| row_text(buffer, *buffer.area(), y))
                .collect::<Vec<_>>()
                .join(" ");
            if cfg!(unix) {
                assert!(text.contains("will stop"), "{text}");
                assert!(text.contains("Ctrl+t detaches"), "{text}");
                assert!(text.contains("running."), "{text}");
            } else {
                assert!(text.contains("stopped."), "{text}");
            }
        }
        let tiny = Rect::new(0, 0, 18, 3);
        let (quit, _) = small_exit_buttons(tiny).unwrap();
        let message = small_quit_text(tiny, true);
        let visible = message
            .lines()
            .take(usize::from(quit.y))
            .collect::<Vec<_>>();
        assert!(visible.iter().all(|line| line.len() <= tiny.width as usize));
        assert_eq!(visible[0], "Quit stops all");
        if cfg!(unix) {
            assert_eq!(visible[1], "Ctrl+t detaches");
        }
    }

    #[test]
    fn quit_confirmation_intercepts_background_clicks() {
        let mut app = crate::tests::app();
        app.quit_confirmation = true;
        for (width, height) in [(34, 12), (80, 24), (120, 40)] {
            let area = Rect::new(0, 0, width, height);
            let (_, quit, cancel) = quit_modal(area);
            assert_eq!(
                mouse_action(&app, area, click(quit.x, quit.y)),
                Some(MouseAction::ConfirmQuit)
            );
            assert_eq!(
                mouse_action(&app, area, click(cancel.x, cancel.y)),
                Some(MouseAction::CancelQuit)
            );
            assert_eq!(mouse_action(&app, area, click(0, 0)), None);
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal.draw(|frame| draw(frame, &app)).unwrap();
            assert_eq!(
                row_text(terminal.backend().buffer(), quit, quit.y),
                "[ Quit ]"
            );
            assert_eq!(
                row_text(terminal.backend().buffer(), cancel, cancel.y),
                "[ Cancel ]"
            );
        }
    }

    #[test]
    fn scrollbar_reaches_both_ends_and_preserves_content_column() {
        for (width, height) in [(34, 12), (80, 24), (120, 40)] {
            let area = Rect::new(0, 0, width, height);
            let body = body_layout(area)[2];
            let track = console_scrollbar_area(area);
            let mut parser = vt100::Parser::new(track.height, width - 3, 1000);
            for _ in 0..100 {
                parser.process(b"history\r\n");
            }
            parser.screen_mut().set_scrollback(usize::MAX);
            let scrollback_len = parser.screen().scrollback();
            parser.screen_mut().set_scrollback(0);
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| {
                    console(
                        frame,
                        parser.screen(),
                        scrollback_len,
                        None,
                        None,
                        body,
                        " Test ",
                    )
                })
                .unwrap();
            assert_eq!(
                terminal.backend().buffer()[(track.x, track.bottom() - 1)].symbol(),
                "█"
            );
            parser.screen_mut().set_scrollback(scrollback_len);
            terminal
                .draw(|frame| {
                    console(
                        frame,
                        parser.screen(),
                        scrollback_len,
                        None,
                        None,
                        body,
                        " Test ",
                    )
                })
                .unwrap();
            assert_eq!(
                terminal.backend().buffer()[(track.x, track.y)].symbol(),
                "█"
            );
            assert_eq!(track.width, 1);
            assert_eq!(track.x, width - 2);
        }
    }

    #[test]
    fn saved_console_shrinks_to_latest_rows_and_keeps_history_for_expansion() {
        let mut parser = vt100::Parser::new(20, 77, 1000);
        for index in 0..100 {
            parser.process(format!("tail{index}\r\n").as_bytes());
        }
        parser.screen_mut().set_scrollback(usize::MAX);
        let scrollback_len = parser.screen().scrollback();
        parser.screen_mut().set_scrollback(0);
        let original = parser.screen().clone();
        let mut snapshot = original.clone();
        let area = Rect::new(0, 0, 80, 17);
        let body = body_layout(area)[2];
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        let inner = panel(String::new()).inner(body);
        assert_eq!(inner.height, 8);
        terminal
            .draw(|frame| {
                console(
                    frame,
                    &snapshot,
                    scrollback_len,
                    Some(0),
                    None,
                    body,
                    " Saved ",
                )
            })
            .unwrap();
        let visible = (inner.y..inner.bottom())
            .map(|y| row_text(terminal.backend().buffer(), inner, y))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(visible.contains("tail99"));
        assert!(!visible.contains("tail81"));
        assert_eq!(
            terminal.backend().buffer()[(inner.right() - 1, inner.bottom() - 1)].symbol(),
            "█"
        );

        let virtual_offset = 30;
        let hidden_rows = 20 - usize::from(inner.height);
        snapshot.set_scrollback(virtual_offset - hidden_rows);
        terminal
            .draw(|frame| {
                console(
                    frame,
                    &snapshot,
                    scrollback_len,
                    Some(virtual_offset),
                    None,
                    body,
                    " Saved ",
                )
            })
            .unwrap();
        let visible = (inner.y..inner.bottom())
            .map(|y| row_text(terminal.backend().buffer(), inner, y))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(visible.contains("tail69"));
        assert!(!visible.contains("tail99"));

        // Restore follow mode and grow: the original screen's rows are retained.
        snapshot.set_scrollback(0);
        let expanded = Rect::new(0, 0, 80, 29);
        let expanded_body = body_layout(expanded)[2];
        let expanded_inner = panel(String::new()).inner(expanded_body);
        let mut terminal =
            Terminal::new(TestBackend::new(expanded.width, expanded.height)).unwrap();
        terminal
            .draw(|frame| {
                console(
                    frame,
                    &snapshot,
                    scrollback_len,
                    Some(0),
                    None,
                    expanded_body,
                    " Saved ",
                )
            })
            .unwrap();
        let visible = (expanded_inner.y..expanded_inner.bottom())
            .map(|y| row_text(terminal.backend().buffer(), expanded_inner, y))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(visible.contains("tail81"));
        assert!(visible.contains("tail99"));
        assert_eq!(snapshot.size(), original.size());
        assert_eq!(snapshot.contents(), original.contents());
    }
    /// Actual cell renders, retained when FLIMRU_P2_EVIDENCE_DIR is set.
    #[test]
    fn configuration_reload_render_evidence_and_run_gating() {
        use flimru::config::LaunchFile;
        use flimru::config_reload::{ReloadError, ReloadResult, ReloadSource};
        use std::sync::Arc;

        fn escape(value: &str) -> String {
            value
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('"', "&quot;")
        }
        fn color(value: Color) -> String {
            match value {
                Color::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
                Color::Yellow => "#ffff00".into(),
                Color::White => "#ffffff".into(),
                _ => "#e0e8f0".into(),
            }
        }
        let fixture = tempfile::tempdir().unwrap();
        let workspace = fixture.path().join("Example");
        std::fs::create_dir(&workspace).unwrap();
        for (width, height) in [(34, 12), (80, 24), (120, 40)] {
            for state in [
                "reload-error",
                "reload-error-filter",
                "reload-error-details",
                "recovered",
                "empty",
                "no-selection",
                "manual-pending",
                "input-drain",
                "input-drain-error",
                "selected-pending",
            ] {
                let mut app = crate::tests::app();
                app.ipad_runner = false;
                app.selected_device = Some(Device {
                    id: "selected-target".into(),
                    name: "Selected phone 界".into(),
                    platform: "ios".into(),
                    available: true,
                    modes: Default::default(),
                    favorite: false,
                });
                let raw = r#"{"configurations":[{"name":"Stable 界 é"},{"name":"Other"}]}"#;
                app.launch = Arc::new(
                    LaunchFile::parse(raw, &workspace.join("launch.json"), &workspace).unwrap(),
                );
                app.page = Page::Configs;
                app.status = "Unrelated session status remains available.".into();
                app.settle_availability();
                app.set_config_source_selection(Some(0));
                let make_result = |app: &App, raw, generation| ReloadResult {
                    generation,
                    source: ReloadSource::Automatic,
                    result: LaunchFile::parse(raw, &app.launch.path, &app.launch.workspace)
                        .map_err(|_| ReloadError::InvalidConfiguration),
                };
                if state.starts_with("reload-error") || state == "recovered" {
                    app.apply_config_reload(ReloadResult {
                        generation: 1,
                        source: ReloadSource::Automatic,
                        result: Err(ReloadError::InvalidConfiguration),
                    });
                }
                match state {
                    "reload-error-filter" => {
                        app.search = Some("Stable".into());
                        app.searching = true;
                    }
                    "reload-error-details" => {
                        app.diagnostics_open = true;
                    }
                    "recovered" => {
                        app.apply_config_reload(make_result(&app, raw, 2));
                        app.settle_availability();
                    }
                    "empty" => {
                        app.apply_config_reload(make_result(&app, r#"{"configurations":[]}"#, 1));
                        app.settle_availability();
                    }
                    "no-selection" => {
                        app.apply_config_reload(make_result(
                            &app,
                            r#"{"configurations":[{"name":"Replacement 界 é"}]}"#,
                            1,
                        ));
                        app.settle_availability();
                    }
                    "manual-pending" => {
                        app.manual_reload_pending = Some(1);
                        app.reload_generation = 1;
                    }
                    "input-drain" | "input-drain-error" => {
                        app.manual_reload_pending = Some(1);
                        let result = if state == "input-drain-error" {
                            ReloadResult {
                                generation: 1,
                                source: ReloadSource::Manual,
                                result: Err(ReloadError::InvalidConfiguration),
                            }
                        } else {
                            make_result(&app, raw, 1)
                        };
                        app.apply_config_reload(result);
                        app.settle_availability();
                    }
                    "selected-pending" => {
                        app.set_config_selection(1);
                        app.selected_device
                            .as_mut()
                            .unwrap()
                            .name
                            .push_str(" updated");
                        app.ensure_availability_context();
                        app.restore_deferred_config_selection();
                        app.apply_config_reload(make_result(
                            &app,
                            r#"{"configurations":[{"name":"Other"},{"name":"Stable 界 é"}]}"#,
                            1,
                        ));
                        let mut results = crate::tests::take_queued_previews(&app);
                        results.retain(|(source, _)| *source == 1); // Keep selected source 0 pending.
                        app.apply_availability_results(results);
                    }
                    _ => {}
                }
                let area = Rect::new(0, 0, width, height);
                update_picker_viewport(&mut app, area);
                update_top_viewport(&mut app, area);
                let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                terminal.draw(|frame| draw(frame, &app)).unwrap();
                let buffer = terminal.backend().buffer();
                let text = (0..height)
                    .map(|y| row_text(buffer, area, y))
                    .collect::<Vec<_>>()
                    .join("\n");
                assert!(!text.contains("SECRET"), "{state}: {text}");
                if state.starts_with("reload-error") {
                    assert!(text.contains("Config error"), "{state}: {text}");
                }
                if state == "reload-error-details" {
                    assert!(text.contains("last good catalog"), "{text}");
                }
                if state == "recovered" {
                    assert!(!text.contains("Config error"));
                    assert_eq!(app.selected_config_source(), Some(0));
                }
                if state == "empty" {
                    assert!(text.contains("Empty configurations array."), "{text}");
                }
                if state == "no-selection" || state == "selected-pending" {
                    assert_eq!(app.config_index, usize::MAX);
                }
                if matches!(
                    state,
                    "no-selection"
                        | "selected-pending"
                        | "manual-pending"
                        | "input-drain"
                        | "input-drain-error"
                ) {
                    assert!(
                        !available_actions(&app)
                            .iter()
                            .any(|item| item.label == "Run configuration")
                    );
                }
                if state.starts_with("input-drain") {
                    assert!(text.contains("Finishing reload…"), "{text}");
                    assert!(text.contains("Choose Run when it appears"), "{text}");
                    assert!(!text.contains("queued input"), "{text}");
                    assert!(app.reload_input_drain_pending);
                    assert_eq!(app.manual_reload_pending, None);
                    assert!(
                        !toolbar_buttons(&app, true)
                            .iter()
                            .any(|item| item.label == "Run")
                    );
                }
                if state == "manual-pending" {
                    assert!(text.contains("Reloading"), "{text}");
                    assert!(
                        !toolbar_buttons(&app, true)
                            .iter()
                            .any(|item| item.label == "Run")
                    );
                }
                if state == "no-selection" {
                    assert_eq!(app.availability_counts(), (1, 0, 0));
                    assert!(text.contains("Replacement"), "{text}");
                }
                if state == "selected-pending" {
                    assert_eq!(app.availability_counts(), (1, 0, 1));
                    assert_eq!(app.selected_config_source(), Some(0));
                    assert!(text.contains("Checking selected availability"), "{text}");
                }
                if let Some(output) = std::env::var_os("FLIMRU_P2_EVIDENCE_DIR") {
                    let output = std::path::PathBuf::from(output);
                    std::fs::create_dir_all(&output).unwrap();
                    let stem = format!("{state}-{width}x{height}");
                    std::fs::write(output.join(format!("{stem}.txt")), format!("{text}\n"))
                        .unwrap();
                    let mut svg = format!(
                        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{}" height="{}" viewBox="0 0 {} {}"><rect width="100%" height="100%" fill="#0e131b"/>"##,
                        width * 10,
                        height * 20,
                        width * 10,
                        height * 20
                    );
                    for y in 0..height {
                        for x in 0..width {
                            let cell = &buffer[(x, y)];
                            if cell.bg != Color::Reset {
                                svg.push_str(&format!(
                                    r#"<rect x="{}" y="{}" width="10" height="20" fill="{}"/>"#,
                                    x * 10,
                                    y * 20,
                                    color(cell.bg)
                                ));
                            }
                        }
                    }
                    for y in 0..height {
                        for x in 0..width {
                            let cell = &buffer[(x, y)];
                            if cell.symbol() != " " && !cell.symbol().is_empty() {
                                svg.push_str(&format!(r#"<text x="{}" y="{}" fill="{}" font-family="Menlo,monospace" font-size="15"{}>{}</text>"#, x*10,y*20+16,color(cell.fg),if cell.modifier.contains(Modifier::BOLD) { " font-weight=\"bold\"" } else { "" },escape(cell.symbol())));
                            }
                        }
                    }
                    svg.push_str("</svg>");
                    std::fs::write(output.join(format!("{stem}.svg")), svg).unwrap();
                }
            }
        }
    }

    /// Set FLIMRU_P1_EVIDENCE_DIR to retain these actual TestBackend cells.
    #[test]
    fn configuration_diagnostics_render_evidence_and_minimum_size_interactions() {
        fn escape(value: &str) -> String {
            value
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('"', "&quot;")
        }
        fn color(value: Color, fallback: &str) -> String {
            match value {
                Color::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
                Color::Yellow => "#ffff00".into(),
                Color::White => "#ffffff".into(),
                Color::Black => "#000000".into(),
                Color::Red => "#ff5555".into(),
                Color::Green => "#55ff55".into(),
                Color::Cyan => "#55ffff".into(),
                _ => fallback.into(),
            }
        }
        let directory = tempfile::tempdir().unwrap();
        for (width, height) in [(34, 12), (80, 24), (120, 40)] {
            for state in [
                "rejected-only",
                "checking",
                "partial-fill-selection",
                "warning-explanation",
                "warning-summary-explanation",
                "warning-limit-explanation-scrolled",
                "empty",
                "excluded-hidden",
                "excluded-shown",
                "no-filter-matches",
                "no-devices",
                "no-target-explanation",
                "blocked-explanation",
                "blocked-explanation-scrolled",
            ] {
                let mut app = crate::tests::app();
                app.ipad_runner = false;
                let mut warning_source = serde_json::Map::new();
                warning_source.insert("name".into(), "Many warnings".into());
                for i in 0..40 {
                    warning_source.insert(format!("unknown{i:02}"), true.into());
                }
                let warning_limit_raw =
                    serde_json::json!({"configurations":[warning_source]}).to_string();
                let raw = match state {
                    "warning-limit-explanation-scrolled" => &warning_limit_raw,
                    "warning-explanation" | "warning-summary-explanation" => {
                        r#"{"configurations":[{"name":"Selected config","selectedUnknown":true,"args":["--device-id"]},{"name":"Sibling rejected","type":"SECRET_TYPE"}],"compounds":[{}]}"#
                    }
                    "empty" => r#"{"configurations":[]}"#,
                    "partial-fill-selection" => {
                        r#"{"configurations":[{"name":"Ready first"},{"name":"Selected second"}]}"#
                    }
                    "rejected-only" => {
                        r#"{"configurations":[{"name":"Unsupported debugger 界","type":"SECRET_TYPE"}]}"#
                    }
                    _ => {
                        r#"{"configurations":[{"name":"Very long pinned configuration 界 é","deviceId":"other-target","env":{"TOKEN":"SECRET_ENV"},"args":["--dart-define=TOKEN=SECRET_DEFINE"]},{"name":"Ready config"}],"compounds":[{}]}"#
                    }
                };
                app.launch = std::sync::Arc::new(
                    flimru::config::LaunchFile::parse(
                        raw,
                        &directory.path().join("launch.json"),
                        directory.path(),
                    )
                    .unwrap(),
                );
                std::sync::Arc::make_mut(&mut app.launch).workspace = "/workspace/Example".into();
                app.page = Page::Configs;
                app.selected_device = Some(Device {
                    id: "selected-target".into(),
                    name: "Selected phone 界".into(),
                    platform: "ios".into(),
                    available: true,
                    modes: Default::default(),
                    favorite: false,
                });
                app.show_unavailable = !matches!(
                    state,
                    "excluded-hidden" | "no-filter-matches" | "partial-fill-selection"
                );
                if state == "no-filter-matches" {
                    app.search = Some("missing text".into());
                }
                if state == "no-devices" {
                    app.page = Page::Devices;
                    app.devices.clear();
                    app.selected_device = None;
                }
                if state == "no-target-explanation" {
                    app.selected_device = None;
                }
                app.diagnostics_open = state.contains("explanation");
                if state == "blocked-explanation-scrolled" {
                    app.diagnostics_offset = 4;
                }
                if state == "warning-limit-explanation-scrolled" {
                    app.diagnostics_offset = u16::MAX;
                }
                if state == "partial-fill-selection" {
                    app.set_config_source_selection(Some(1));
                    let mut results = crate::tests::take_queued_previews(&app);
                    assert_eq!(results.len(), 2);
                    results.pop(); // Keep the selected source pending in the actual UI view.
                    app.apply_availability_results(results);
                } else if state == "checking" {
                    app.ensure_availability_context();
                } else {
                    app.settle_availability();
                }
                if state == "warning-summary-explanation" {
                    app.set_config_source_selection(None);
                }
                let area = Rect::new(0, 0, width, height);
                update_picker_viewport(&mut app, area);
                update_top_viewport(&mut app, area);
                let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                terminal.draw(|frame| draw(frame, &app)).unwrap();
                let buffer = terminal.backend().buffer();
                let text = (0..height)
                    .map(|y| row_text(buffer, area, y))
                    .collect::<Vec<_>>()
                    .join("\n");
                assert!(!text.contains("SECRET"), "{state}: {text}");
                if state == "partial-fill-selection" {
                    assert!(text.contains("Ready first"), "{text}");
                    assert!(text.contains("Checking selected availability"), "{text}");
                    assert_eq!(app.config_index, usize::MAX);
                    assert_eq!(app.availability_counts(), (1, 0, 1));
                    assert!(
                        !available_actions(&app)
                            .iter()
                            .any(|item| item.label == "Run configuration")
                    );
                    let list = panel(String::new()).inner(picker_layout(body_layout(area)[2])[0]);
                    for x in list.x..list.right() {
                        assert_eq!(
                            buffer[(x, list.y)].bg,
                            PANEL,
                            "unselected ready row acquired selection highlight"
                        );
                    }
                }
                if state == "checking" {
                    assert!(text.contains("checking availability"), "{text}");
                    assert!(app.assessment(&app.launch.entries[0]).pending);
                    assert!(app.assessment(&app.launch.entries[0]).reasons.is_empty());
                    assert_eq!(app.availability_counts(), (0, 0, 2));
                    assert!(
                        !available_actions(&app)
                            .iter()
                            .any(|item| item.label == "Run configuration")
                    );
                }
                if state == "excluded-hidden" || state == "excluded-shown" {
                    // Verify actual rendered foreground, not just cell presence.
                    let title = picker_layout(body_layout(area)[2])[0];
                    let title_row = row_text(buffer, area, title.y);
                    assert!(title_row.contains("1 ready / 1 blocked"), "{title_row}");
                    for x in title.x + 2..title.right().saturating_sub(2) {
                        let cell = &buffer[(x, title.y)];
                        if cell.symbol().chars().any(char::is_alphanumeric) {
                            assert_eq!(cell.fg, MUTED);
                            assert_eq!(cell.bg, PANEL);
                        }
                    }
                }
                if state == "warning-limit-explanation-scrolled" {
                    assert!(text.contains("24 more warnings"), "{text}");
                    assert!(text.contains("--check"), "{text}");
                }
                if state == "warning-explanation" && width >= 80 {
                    assert!(text.contains("selectedUnknown"), "{text}");
                    assert!(text.contains("File warnings"), "{text}");
                    assert!(!text.contains("Sibling rejected"), "{text}");
                }
                if state == "warning-summary-explanation" {
                    assert!(!text.contains("selectedUnknown"), "{text}");
                    assert!(!text.contains("Sibling rejected"), "{text}");
                }
                if state.contains("explanation") {
                    assert!(text.contains("Diagnostics"), "{text}");
                    assert!(text.contains("Esc close"), "{text}");
                    assert!(mouse_action(&app, area, click(2, 2)).is_none());
                }
                if state == "excluded-shown" {
                    assert!(
                        !available_actions(&app)
                            .iter()
                            .any(|item| item.label == "Run configuration")
                    );
                    assert!(
                        available_actions(&app)
                            .iter()
                            .any(|item| item.action == MouseAction::ExplainConfiguration)
                    );
                }
                if let Some(output) = std::env::var_os("FLIMRU_P1_EVIDENCE_DIR") {
                    let output = std::path::PathBuf::from(output);
                    std::fs::create_dir_all(&output).unwrap();
                    let stem = format!("{state}-{width}x{height}");
                    std::fs::write(output.join(format!("{stem}.txt")), format!("{text}\n"))
                        .unwrap();
                    let mut svg = format!(
                        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{}" height="{}" viewBox="0 0 {} {}"><rect width="100%" height="100%" fill="#101722"/>"##,
                        width * 10,
                        height * 20,
                        width * 10,
                        height * 20
                    );
                    for y in 0..height {
                        for x in 0..width {
                            let cell = &buffer[(x, y)];
                            if cell.bg != Color::Reset {
                                svg.push_str(&format!(
                                    r#"<rect x="{}" y="{}" width="10" height="20" fill="{}"/>"#,
                                    x * 10,
                                    y * 20,
                                    color(cell.bg, "#101722")
                                ));
                            }
                        }
                    }
                    for y in 0..height {
                        for x in 0..width {
                            let cell = &buffer[(x, y)];
                            if cell.symbol() != " " && !cell.symbol().is_empty() {
                                svg.push_str(&format!(r#"<text x="{}" y="{}" fill="{}" font-family="Menlo,monospace" font-size="15"{}>{}</text>"#, x*10, y*20+16, color(cell.fg,"#dce3ed"), if cell.modifier.contains(Modifier::BOLD) { " font-weight=\"bold\"" } else { "" }, escape(cell.symbol())));
                            }
                        }
                    }
                    svg.push_str("</svg>");
                    std::fs::write(output.join(format!("{stem}.svg")), svg).unwrap();
                }
            }
        }
    }
}
