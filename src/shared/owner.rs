//! The owner keeps App, the Flutter PTYs and their actual VT parsers alive.
//! Only terminal input and Ratatui's rendered output cross the viewer socket.
use super::{
    Request, Requirements,
    transport::{self, Server},
};
use crate::{App, Input, Settings, create_app, init_terminal, shutdown_signal, terminal_input};
use anyhow::{Context, Result, bail, ensure};
use flimru::{config::LaunchFile, config_reload::ConfigReloader, project, tool::FlutterTool};
use ratatui::{
    Terminal, TerminalOptions, Viewport,
    backend::CrosstermBackend,
    layout::{Rect, Size},
};
use std::{
    cell::RefCell,
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::{net::UnixStream, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    rc::Rc,
    sync::{Arc, atomic::Ordering},
    thread,
    time::{Duration, Instant},
};

const ENDED_RETENTION: Duration = Duration::from_secs(15);
const START_GRACE: Duration = Duration::from_secs(4);
const VIEW_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_INPUT: usize = 1024 * 1024;
const MAX_FRAME: usize = 16 * 1024 * 1024;
const DETACHED: u32 = u32::MAX;
const OCCUPIED: u32 = u32::MAX - 1;
const FINAL_EXPORT: u32 = u32::MAX - 2;

/// Start the same executable in a new OS session, disconnected from both
/// terminal and MCP stdio. The existing workspace flock decides startup races.
/// A one-line handshake is the only output inherited by the invoking client.
pub(super) fn start(workspace: &Path, settings: &Settings, key: &Path) -> Result<UnixStream> {
    if key != workspace {
        super::checkout::guard_upgrade(workspace)?;
    }
    let mut command = Command::new(std::env::current_exe()?);
    command
        .arg("--session-owner")
        .arg(workspace)
        .arg("--refresh-interval")
        .arg(settings.refresh_interval.to_string());
    for (flag, value) in [
        ("--launch", &settings.launch),
        ("--flutter", &settings.flutter),
        ("--state", &settings.state),
    ] {
        if let Some(value) = value {
            command.arg(flag).arg(value);
        }
    }
    for (flag, set) in [
        ("--fvm", settings.fvm),
        ("--no-project-helpers", settings.no_project_helpers),
        ("--multi", settings.multi),
    ] {
        if set {
            command.arg(flag);
        }
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // SAFETY: setsid is async-signal-safe and uses no pointers. This runs
    // only in the newly forked owner, before exec and before it creates PTYs.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command
        .spawn()
        .context("Could not start the Flimru session owner")?;
    let output = child.stdout.take().context("No owner startup pipe")?;
    // Long-lived MCP clients also reap a losing contender or an idle owner.
    thread::spawn(move || {
        let _ = child.wait();
    });
    let mut status = String::new();
    BufReader::new(output).take(8192).read_line(&mut status)?;
    if let Some(stream) = transport::connection(key)? {
        return Ok(stream);
    }
    ensure!(!status.is_empty(), "Flimru owner exited during startup");
    ensure!(
        status.trim() != "ready",
        "Flimru owner became unreachable after startup"
    );
    bail!("{}", status.trim())
}

pub fn owner(workspace: PathBuf, settings: Settings) -> Result<()> {
    // At exec, before opening anything or starting workers, discard stray
    // inherited handles. In particular a concurrent launcher's capture pipe
    // must reach EOF even when our Flutter session lives for hours.
    portable_pty::unix::close_random_fds();
    let startup = (|| -> Result<_> {
        ensure!(
            workspace.canonicalize()? == workspace,
            "Workspace path changed before owner startup"
        );
        let key = super::checkout::key(&workspace)?;
        let mut server = Server::bind(&key)?;
        server.router = Some(Arc::new(super::checkout::Router {
            key,
            origin: workspace.clone(),
            settings: settings.clone(),
            stopping: Default::default(),
            file_backed: Default::default(),
        }));
        let app = create_app(&settings, workspace)?;
        if let Some(router) = &server.router {
            router.remember(&app.launch);
        }
        let quit = shutdown_signal()?;
        Ok((server, app, quit))
    })();
    let (mut server, mut app, quit) = match startup {
        Ok(started) => started,
        Err(error) => {
            let _ = writeln!(io::stdout(), "{error:#}");
            return Err(error);
        }
    };
    crossterm::style::force_color_output(true);
    let _ = writeln!(io::stdout(), "ready");
    let mut origin = Origin::from_app(&app);
    let mut observed_catalog = Arc::downgrade(&app.launch);
    let mut terminal = None::<View>;
    let mut area = Size::new(112, 32);
    let mut startup = app.availability_counts().2 != 0;
    let mut redraw = true;
    let mut animations = None;
    let mut idle = Instant::now();
    let mut had_view = false;
    let instance = server.instance.clone();
    while !quit.load(Ordering::Relaxed) {
        let started = Instant::now();
        server.accept();
        let update = app.advance(area, &mut startup)?;
        redraw |= update.redraw;
        if !observed_catalog.ptr_eq(&Arc::downgrade(&app.launch)) {
            if let Some(router) = &server.router {
                router.remember(&app.launch);
            }
            observed_catalog = Arc::downgrade(&app.launch);
        }
        if app.launch.workspace == origin.launch.workspace
            && !Arc::ptr_eq(&app.launch, &origin.launch)
        {
            origin = Origin::from_app(&app);
        }
        if terminal.is_none() {
            // A reload can complete after the foreground client disappears.
            // There are no queued terminal keys left to drain in this state.
            app.input_queue_idle();
        }
        if let Some(view) = &mut terminal {
            match view.poll(&mut app, &mut area, &mut redraw) {
                Ok(Outcome::Continue) => (),
                Ok(Outcome::Quit) => break,
                Ok(Outcome::Detach) | Err(_) => {
                    // A broken pipe, a hung terminal, or a protocol error is
                    // local to this viewer. Never drop a live child here.
                    if app.detach {
                        view.finish(DETACHED);
                    }
                    terminal = None;
                    app.detach_view();
                    origin.restore(&mut app);
                }
            }
        }
        while let Ok(transport::Viewer {
            mut stream,
            catalog,
        }) = server.views.try_recv()
        {
            if terminal.is_some() {
                let _ = stream.write_all(&OCCUPIED.to_be_bytes());
                continue;
            }
            if let Err(error) = catalog.and_then(|catalog| {
                if let Some(prepared) = catalog {
                    prepared.identity.verify(&prepared.checkout.root)?;
                    let watcher = ConfigReloader::for_project(
                        prepared.launch.path.clone(),
                        prepared.launch.workspace.clone(),
                        !project::is_builtin(&prepared.launch),
                    )?;
                    if let Some(trees) = &mut app.worktrees {
                        trees.active_identity = Some(prepared.identity);
                        if !trees
                            .rows
                            .iter()
                            .any(|r| r.workspace == prepared.checkout.workspace)
                        {
                            trees.rows.push(prepared.checkout);
                        }
                    }
                    app.switch_catalog(
                        Arc::new(prepared.launch),
                        prepared.tool,
                        prepared.ipad_runner,
                        Some(watcher),
                    );
                    app.input_queue_idle();
                }
                Ok(())
            }) {
                // A broken checkout must not hide an already running child.
                app.status = format!(
                    "Could not open requested catalog ({error}). Using {}.",
                    app.launch.workspace.display()
                );
            }
            if let Some(active) = app
                .runs
                .get(app.active_run)
                .filter(|r| r.session.is_some())
                .or_else(|| app.runs.iter().find(|r| r.session.is_some()))
                .map(|r| r.id)
                && let Some(index) = app.runs.iter().position(|run| run.id == active)
            {
                app.switch_run(index);
                app.runs[index].set_offset(0);
            }
            terminal = Some(View::new(stream, area)?);
            had_view = true;
            redraw = true;
        }
        let active_before = app.active_run_id();
        server.service(app.initial_scan, |wire| {
            if let Some(prepared) = wire.prepared {
                return prepared.apply(&mut app, &instance, area, &mut redraw);
            }
            if let Some(expected) = wire.requirements {
                origin.check(expected)?;
            }
            app.handle_shared(wire.request, &instance, area, &mut redraw)
        });
        if app.active_run_id() != active_before
            && let Some(view) = &mut terminal
        {
            view.changed_focus = true;
        }
        let next = app.active_session().map(|session| {
            (
                session.animations.state(),
                session.animations.connection_error(),
            )
        });
        redraw |= animations != next;
        animations = next;
        if terminal.is_some() || app.running_count() > 0 {
            idle = Instant::now();
        } else {
            let retention = if app.last_session.is_some() || !app.runs.is_empty() {
                ENDED_RETENTION
            } else if had_view {
                Duration::ZERO
            } else {
                START_GRACE
            };
            if idle.elapsed() >= retention && !server.busy() {
                break;
            }
        }
        let interval = if terminal.is_some() {
            8
        } else if update.output_received {
            16
        } else {
            35
        };
        thread::sleep(Duration::from_millis(interval).saturating_sub(started.elapsed()));
    }
    // A confirmed Quit acknowledges only after reaping all owned children
    // and unlinking this instance's socket and lock.
    app.shutdown_history();
    app.runs.clear();
    app.review.take();
    let final_export = app.shutdown_export();
    drop(app);
    drop(server);
    if let Some(mut view) = terminal {
        if let Some(message) = final_export {
            // This outcome belongs on the restored terminal. A normal draw
            // would disappear with the alternate screen and expect more input.
            view.finish(FINAL_EXPORT);
            let _ = view.send(message.as_bytes());
        } else {
            view.finish(DETACHED);
        }
    }
    Ok(())
}

/// The UI may browse sibling worktrees. The shared socket always belongs
/// to the startup checkout and keeps its SDK and last accepted catalog.
pub(super) struct Origin {
    launch: Arc<LaunchFile>,
    tool: FlutterTool,
    ipad_runner: bool,
}

impl Origin {
    pub(super) fn new(launch: LaunchFile, tool: FlutterTool, ipad_runner: bool) -> Self {
        Self {
            launch: Arc::new(launch),
            tool,
            ipad_runner,
        }
    }
    pub(super) fn from_app(app: &App) -> Self {
        Self {
            launch: app.launch.clone(),
            tool: app.tool.clone(),
            ipad_runner: app.ipad_runner,
        }
    }

    pub(super) fn check(&self, expected: Requirements) -> Result<()> {
        if let Some(path) = expected.launch {
            ensure!(
                path.is_file()
                    && (path == self.launch.path
                        || path.canonicalize().is_ok_and(|requested| self
                            .launch
                            .path
                            .canonicalize()
                            .is_ok_and(|active| requested == active))),
                "The requested --launch file is missing or differs from the active workspace catalog. List sessions or attach with plain flimru to control existing runs."
            );
        }
        if let Some((executable, prefix)) = expected.tool {
            ensure!(
                self.tool.executable == executable && self.tool.prefix == prefix,
                "The requested Flutter SDK differs from the active workspace SDK. Attach with plain flimru to control existing runs."
            );
        }
        ensure!(
            !expected.no_helpers || !self.ipad_runner,
            "The active workspace has the Designed for iPad runner enabled."
        );
        Ok(())
    }

    fn restore(&self, app: &mut App) {
        if app.launch.workspace == self.launch.workspace {
            return;
        }
        if let Some(trees) = &mut app.worktrees {
            trees.active_identity = None;
        }
        let watcher = ConfigReloader::for_project(
            self.launch.path.clone(),
            self.launch.workspace.clone(),
            !project::is_builtin(&self.launch),
        );
        app.switch_catalog(
            self.launch.clone(),
            self.tool.clone(),
            self.ipad_runner,
            watcher.ok(),
        );
        if let Err(error) = app.refresh_catalog() {
            app.status = format!("{error:#}");
        }
        app.input_queue_idle();
    }
}

impl App {
    fn active_run_id(&self) -> Option<u64> {
        self.runs.get(self.active_run).map(|r| r.id)
    }

    fn detach_view(&mut self) {
        self.detach = false;
        self.terminal_output.clear();
        self.quit_confirmation = false;
        self.custom_run = None;
        self.pending_worktree_launch = None;
        if let Some(worktrees) = &mut self.worktrees {
            worktrees.close();
        }
        self.batch_report = None;
        if self.export_dialog_open() {
            self.cancel_export();
        }
        self.back();
        self.show_incompatible_devices(false);
        self.input_queue_idle();
    }
}

#[derive(Clone, Default)]
struct Output(Rc<RefCell<Vec<u8>>>);
impl Write for Output {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

enum Outcome {
    Continue,
    Detach,
    Quit,
}

// Only these whole-window shortcuts remain safe if an agent switches the
// active tab between a displayed frame and the viewer's next input batch.
fn global_shortcut(event: &crossterm::event::Event) -> bool {
    use crossterm::event::{Event, KeyCode, KeyModifiers};
    matches!(event, Event::Key(key) if key.modifiers == KeyModifiers::CONTROL
        && matches!(key.code, KeyCode::Char('t' | 'q')))
}

#[test]
fn pending_console_input_is_unsafe_after_an_agent_changes_tabs() {
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
    let key = |code, modifiers| Event::Key(KeyEvent::new(code, modifiers));
    for event in [
        key(KeyCode::Char('q'), KeyModifiers::NONE),
        key(KeyCode::Char('r'), KeyModifiers::NONE),
        key(KeyCode::Esc, KeyModifiers::NONE),
        key(KeyCode::Enter, KeyModifiers::NONE),
        Event::Paste("q".into()),
    ] {
        assert!(!global_shortcut(&event));
    }
    for ch in ['t', 'q'] {
        assert!(global_shortcut(&key(
            KeyCode::Char(ch),
            KeyModifiers::CONTROL
        )));
    }
}

/// One request in flight per attached viewer. All owner-side I/O is
/// nonblocking so a slow terminal cannot stall PTY draining or agent calls.
struct View {
    socket: UnixStream,
    terminal: Terminal<CrosstermBackend<Output>>,
    output: Output,
    incoming: Vec<u8>,
    outgoing: Vec<u8>,
    written: usize,
    last_input: Instant,
    changed_focus: bool,
}
impl View {
    fn terminal(output: &Output, area: Size) -> io::Result<Terminal<CrosstermBackend<Output>>> {
        Terminal::with_options(
            CrosstermBackend::new(output.clone()),
            TerminalOptions {
                viewport: Viewport::Fixed(Rect::new(0, 0, area.width, area.height)),
            },
        )
    }

    fn new(socket: UnixStream, area: Size) -> Result<Self> {
        let output = Output::default();
        let terminal = Self::terminal(&output, area)?;
        Ok(Self {
            socket,
            terminal,
            output,
            incoming: Vec::new(),
            outgoing: Vec::new(),
            written: 0,
            last_input: Instant::now(),
            changed_focus: false,
        })
    }

    fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.outgoing
            .extend_from_slice(&(bytes.len() as u32).to_be_bytes());
        self.outgoing.extend_from_slice(bytes);
        self.flush()
    }

    fn flush(&mut self) -> io::Result<()> {
        while self.written < self.outgoing.len() {
            match self.socket.write(&self.outgoing[self.written..]) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => self.written += n,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                Err(error) => return Err(error),
            }
        }
        self.written = 0;
        self.outgoing.clear();
        Ok(())
    }

    fn finish(&mut self, code: u32) {
        let _ = self.socket.write_all(&code.to_be_bytes());
    }

    fn poll(&mut self, app: &mut App, area: &mut Size, redraw: &mut bool) -> Result<Outcome> {
        ensure!(
            self.last_input.elapsed() < VIEW_TIMEOUT,
            "Terminal disconnected"
        );
        self.flush()?;
        if !self.outgoing.is_empty() {
            return Ok(Outcome::Continue);
        }
        let mut buffer = [0; 8192];
        loop {
            match self.socket.read(&mut buffer) {
                Ok(0) => return Ok(Outcome::Detach),
                Ok(n) => self.incoming.extend_from_slice(&buffer[..n]),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    return Ok(Outcome::Continue);
                }
                Err(error) => return Err(error.into()),
            }
            ensure!(self.incoming.len() <= MAX_INPUT, "Terminal input too large");
            if self.incoming.last() == Some(&b'\n') {
                break;
            }
        }
        let mut input: Input = serde_json::from_slice(&self.incoming)?;
        // An agent added a tab after the last drawn frame. Never apply
        // outstanding console keys to a different, still unseen child.
        if std::mem::take(&mut self.changed_focus) && !input.events.is_empty() {
            input.events.retain(global_shortcut);
            app.status = "Active run changed. Repeat your command on the displayed tab.".into();
        }
        self.incoming.clear();
        self.last_input = Instant::now();
        ensure!(
            input.cols <= 1024 && input.rows <= 512 && input.events.len() <= 128,
            "Terminal dimensions or input count exceeded limits"
        );
        if *area != input.area().as_size() {
            let size = input.area().as_size();
            // Resizing a Ratatui fixed viewport queries the backend's size
            // while clearing it. The detached owner has no controlling TTY.
            self.terminal = Self::terminal(&self.output, size)?;
            crossterm::queue!(
                self.output,
                crossterm::terminal::Clear(crossterm::terminal::ClearType::All)
            )?;
            app.selection = None;
            *area = size;
            *redraw = true;
        }
        if app.interact(input, redraw)? {
            return Ok(if app.detach {
                Outcome::Detach
            } else {
                Outcome::Quit
            });
        }
        if *redraw {
            self.terminal.draw(|frame| app.render(frame))?;
            *redraw = false;
        }
        app.terminal_output.append(&mut self.output.0.borrow_mut());
        self.send(&app.terminal_output)?;
        app.terminal_output.clear();
        Ok(Outcome::Continue)
    }
}

pub fn attach(workspace: PathBuf, settings: Settings, no_mouse: bool) -> Result<()> {
    let key = super::checkout::key(&workspace)?;
    // Resolve local constraints before connecting. Git and SDK discovery
    // must not consume the bounded socket handshake timeout.
    let requirements = settings.requirements(&workspace)?;
    let destination = if requirements.is_some() {
        super::checkout::local_destination(&workspace, &settings)?
    } else {
        None
    };
    let mut stream = match transport::connection(&key)? {
        Some(stream) => stream,
        None => start(&workspace, &settings, &key)?,
    };
    // Recheck even after spawning. A different simultaneous starter can
    // win the lock with different settings.
    if let Some(expected) = requirements {
        transport::request(
            stream,
            Request::Sessions { id: None },
            Some(expected),
            destination,
        )?;
        stream =
            transport::connection(&key)?.context("The Flimru owner exited before attachment")?;
    }
    stream.set_read_timeout(Some(VIEW_TIMEOUT))?;
    stream.set_write_timeout(Some(VIEW_TIMEOUT))?;
    stream.write_all(&[0])?;
    stream.write_all(&super::WIRE_VERSION.to_be_bytes())?;
    let path = workspace.as_os_str().as_encoded_bytes();
    stream.write_all(&(path.len() as u32).to_be_bytes())?;
    stream.write_all(path)?;
    let quit = shutdown_signal()?;
    let (restore, terminal) = init_terminal(no_mouse)?;
    let mut final_export = None;
    let result = (|| -> Result<()> {
        let mut wait = Duration::ZERO;
        let mut buffer = Vec::new();
        while !quit.load(Ordering::Relaxed) && terminal_input::connected()? {
            let input = Input::read(wait, no_mouse)?;
            let started = Instant::now();
            buffer.clear();
            serde_json::to_writer(&mut buffer, &input)?;
            buffer.push(b'\n');
            ensure!(buffer.len() <= MAX_INPUT, "Pasted input is too large");
            stream.write_all(&buffer)?;
            let mut size = [0; 4];
            stream
                .read_exact(&mut size)
                .context("The Flimru session owner disconnected")?;
            let len = match u32::from_be_bytes(size) {
                DETACHED => break,
                OCCUPIED => {
                    bail!("Another Flimru window is attached. Detach it with Ctrl+T first.")
                }
                FINAL_EXPORT => {
                    stream.read_exact(&mut size)?;
                    let len = u32::from_be_bytes(size) as usize;
                    ensure!(len <= MAX_FRAME, "Invalid final export size");
                    buffer.resize(len, 0);
                    stream.read_exact(&mut buffer)?;
                    final_export = Some(String::from_utf8(buffer)?);
                    break;
                }
                len => len as usize,
            };
            ensure!(len <= MAX_FRAME, "Invalid terminal frame size");
            if len > 0 {
                buffer.resize(len, 0);
                stream.read_exact(&mut buffer)?;
                let mut stdout = io::stdout().lock();
                stdout.write_all(&buffer)?;
                stdout.flush()?;
            }
            wait = Duration::from_millis(32).saturating_sub(started.elapsed());
        }
        Ok(())
    })();
    let disconnected = !terminal_input::connected().unwrap_or(false);
    if disconnected {
        let _ = terminal_input::detach_output();
    }
    drop(terminal);
    drop(restore);
    if disconnected {
        return Ok(());
    }
    if let Some(message) = final_export {
        eprintln!("{message}");
    }
    result
}
