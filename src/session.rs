//! A real PTY keeps Flutter's terminal detection and single-key controls working.
use crate::animation::AnimationControl;
use crate::tool::RunCommand;
use anyhow::{Context, Result, bail};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use std::{
    io::{Read, Write},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TrySendError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

enum Output {
    Bytes(Vec<u8>),
    Closed,
    Error(String),
}

// Some device log transports render ESC as \^[ (sometimes with an extra
// backslash). Decode only SGR sequences, leaving other escaped text untouched.
#[derive(Default)]
struct EscapedSgr {
    pending: Vec<u8>,
}

impl EscapedSgr {
    fn feed(&mut self, bytes: &[u8], end: bool) -> Vec<u8> {
        self.pending.extend_from_slice(bytes);
        let mut output = Vec::with_capacity(self.pending.len());
        let mut i = 0;
        while i < self.pending.len() {
            if self.pending[i] != b'\\' {
                output.push(self.pending[i]);
                i += 1;
                continue;
            }
            let start = i;
            let mut j = i + 1;
            if self.pending.get(j) == Some(&b'\\') {
                j += 1;
            }
            let prefix = b"^[[";
            let available = &self.pending[j..];
            if available.len() < prefix.len() && prefix.starts_with(available) && !end {
                break;
            }
            if available.starts_with(prefix) {
                j += prefix.len();
                let parameters = j;
                while j < self.pending.len()
                    && (self.pending[j].is_ascii_digit() || self.pending[j] == b';')
                    && j - start < 64
                {
                    j += 1;
                }
                if j == self.pending.len() && j - start < 64 && !end {
                    break;
                }
                if self.pending.get(j) == Some(&b'm') {
                    output.extend_from_slice(b"\x1b[");
                    output.extend_from_slice(&self.pending[parameters..=j]);
                    i = j + 1;
                    continue;
                }
            }
            output.push(self.pending[i]);
            i += 1;
        }
        self.pending.drain(..i);
        output
    }
}

struct ReapOnDrop(Box<dyn Child + Send + Sync>);

impl Drop for ReapOnDrop {
    fn drop(&mut self) {
        let _ = self.0.wait();
    }
}

pub struct Session {
    pub parser: vt100::Parser,
    #[cfg(unix)]
    pub log: crate::session_log::SessionLog,
    #[cfg(unix)]
    pub interactive_flutter: bool,
    pub animations: AnimationControl,
    pub scrollback_len: usize,
    /// Lifetime width bound: vt100 retains old scrollback rows across resize.
    pub max_columns: u16,
    pub visual_revision: u64,
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    // Fields drop in declaration order. On macOS an exiting process can
    // wait for its PTY to drain. Close both master handles before wait(),
    // since the reader has already been cancelled and joined by then.
    child: ReapOnDrop,
    #[cfg(unix)]
    _task_launch_file: Option<tempfile::NamedTempFile>,
    output: Receiver<Output>,
    reader: Option<JoinHandle<()>>,
    cancelled: Arc<AtomicBool>,
    pending: Vec<u8>,
    escaped_sgr: EscapedSgr,
    pub stop_requested: Option<Instant>,
    pub read_error: Option<String>,
    closed: bool,
    exited: Option<(portable_pty::ExitStatus, Instant)>,
    interrupt_sent: bool,
    // Dropped after the animation worker and after the child has exited.
    _service_directory: Option<tempfile::TempDir>,
}

fn size(rows: u16, cols: u16) -> PtySize {
    PtySize {
        // vt100 needs two columns for a wide glyph and two rows to wrap it.
        rows: rows.max(2),
        cols: cols.max(2),
        pixel_width: 0,
        pixel_height: 0,
    }
}

/// vt100's set_size truncates both grids at the bottom and right edges,
/// even if those cells contain the most recent output. Replay only the
/// drawing grid when necessary, letting ordinary VT wrapping and scrolling
/// move any excess into the existing, bounded, full-color history.
fn resize_screen(screen: &mut vt100::Screen, rows: u16, cols: u16) {
    let (old_rows, old_cols) = screen.size();
    if rows >= old_rows
        && cols >= old_cols
        && screen.cursor_position().1 < cols
        && !screen.alternate_screen()
        && screen.scrollback() == 0
        && !(0..old_rows).any(|r| screen.row_wrapped(r))
    {
        screen.set_size(rows, cols);
        return;
    }

    // Keep the child parser's partial UTF-8/escape sequence intact. These
    // screen-only commands must never go to Flutter or the agent transcript.
    let mut resize = vt100::Parser::new(2, 2, 0);
    std::mem::swap(resize.screen_mut(), screen);
    let alternate = resize.screen().alternate_screen();
    // DEC mode 47 switches grids without clearing or saving cursor state.
    // A cut through a wide glyph must not leave a dangling head on either
    // grid, including a temporarily hidden primary console.
    if alternate {
        resize.process(b"\x1b[?47l");
    }
    let primary = prepare_grid(&mut resize, rows, cols);
    let offset = resize.screen().scrollback();
    resize.process(b"\x1b[?47h");
    let secondary = prepare_grid(&mut resize, rows, cols);
    resize.screen_mut().set_size(rows, cols);
    resize.process(&secondary);
    resize.process(b"\x1b[?47l");
    resize.screen_mut().set_scrollback(offset);
    resize.process(&primary);
    if alternate {
        resize.process(b"\x1b[?47h");
    }
    std::mem::swap(resize.screen_mut(), screen);
}

fn prepare_grid(parser: &mut vt100::Parser, rows: u16, cols: u16) -> Vec<u8> {
    let offset = parser.screen().scrollback();
    parser.screen_mut().set_scrollback(0);
    let screen = parser.screen();
    let (height, width) = screen.size();
    let (row, col) = screen.cursor_position();
    let mut lines: Vec<_> = screen.rows_formatted(0, width).collect();
    // Preserve explicit blank lines through the cursor, but not unused
    // space below it. A progress indicator may have moved the cursor up.
    while lines.len() > usize::from(row) + 1 && lines.last().is_some_and(Vec::is_empty) {
        lines.pop();
    }
    let used = lines.len() as u16;
    let wrapped = (0..height).any(|r| screen.row_wrapped(r));
    // At the right margin vt100 stores a pending wrap as col == width.
    // set_size would clamp that cursor onto the final printed character.
    let clipped = col >= cols
        || (cols < width
            && (0..used).any(|r| {
                (cols..width).any(|c| {
                    screen
                        .cell(r, c)
                        .is_some_and(|cell| cell.has_contents() || cell.is_wide_continuation())
                })
            }));
    if !clipped && !wrapped {
        // No reflow needed. Move complete physical rows to history in
        // their original width before vt100 discards them.
        let shift = used.saturating_sub(rows);
        parser.screen_mut().set_scrollback(offset);
        if shift > 0 {
            parser.process(format!("\x1b[{shift}S\x1b[{shift}A").as_bytes());
        }
        return Vec::new();
    }
    let mut output = b"\x1b[m\x1b[2J\x1b[H".to_vec();
    for (index, line) in lines.into_iter().enumerate() {
        if index > 0 && !screen.row_wrapped(index as u16 - 1) {
            output.extend_from_slice(b"\r\n");
        }
        output.extend_from_slice(&line);
        // Each formatted row assumes default attributes at its start.
        output.extend_from_slice(b"\x1b[m");
    }
    // For ordinary streamed output the replay already ends at the correct
    // cursor, even when it moved with the text. Restore explicit positioning
    // for a carriage return or a cursor within previously drawn output.
    if row + 1 != used
        || (col..width).any(|c| screen.cell(row, c).is_some_and(vt100::Cell::has_contents))
    {
        let target = row.saturating_sub(used.saturating_sub(rows));
        output.extend_from_slice(
            format!("\x1b[{};{}H", target + 1, col.saturating_add(1)).as_bytes(),
        );
    }
    output.extend(screen.attributes_formatted());
    parser.screen_mut().set_scrollback(offset);
    output
}

#[cfg(unix)]
fn wait_for_output(fd: Option<std::os::fd::RawFd>) -> std::io::Result<()> {
    let Some(fd) = fd else {
        thread::sleep(Duration::from_millis(5));
        return Ok(());
    };
    let mut descriptor = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: descriptor is writable for one pollfd. The caller keeps master
    // alive until the reader is joined, so fd is valid throughout this call.
    // The deadline bounds cancellation when a descendant retains an idle slave.
    let ready = unsafe { libc::poll(&mut descriptor, 1, 100) };
    if ready < 0 {
        let error = std::io::Error::last_os_error();
        if error.kind() != std::io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
    if descriptor.revents & libc::POLLNVAL != 0 {
        return Err(std::io::Error::from_raw_os_error(libc::EBADF));
    }
    Ok(())
}

impl Session {
    pub const SCROLLBACK_CAPACITY: usize = 10_000;
    /// Request colored child output while honoring explicit launch.json env overrides.
    pub fn start(plan: &RunCommand, rows: u16, cols: u16) -> Result<Self> {
        let mut args = plan.args.clone();
        let options = crate::tool::before_separator(&plan.args);
        // Preserve an explicitly configured output file. Custom runners, tests,
        // and release builds continue to use console detection only.
        let service_directory = if plan.capture_vm_service
            && !options.iter().any(|arg| {
                arg == "--vmservice-out-file" || arg.starts_with("--vmservice-out-file=")
            }) {
            let mut directory = tempfile::Builder::new();
            directory.prefix("flimru-vm-service-");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                directory.permissions(std::fs::Permissions::from_mode(0o700));
            }
            let directory = directory.tempdir()?;
            args.insert(
                options.len(),
                format!(
                    "--vmservice-out-file={}",
                    directory.path().join("service-uri").display()
                ),
            );
            Some(directory)
        } else {
            None
        };
        let initial_size = size(rows, cols);
        let pair = native_pty_system()
            .openpty(initial_size)
            .context("Could not open a pseudo-terminal")?;
        let mut reader = pair.master.try_clone_reader()?;
        let writer = pair.master.take_writer()?;
        #[cfg(unix)]
        let reader_fd = pair.master.as_raw_fd();
        #[cfg(unix)]
        if let Some(fd) = reader_fd {
            // The cloned reader and writer share this file description. Both are
            // nonblocking, so neither a full output channel nor pasted input can
            // hold up shutdown or the UI.
            // SAFETY: pair.master owns this live descriptor. F_GETFL takes no
            // extra argument and leaves descriptor ownership unchanged.
            let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
            if flags < 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            // SAFETY: the master remains live; F_SETFL receives the required
            // integer flags argument and does not transfer ownership.
            if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
                return Err(std::io::Error::last_os_error().into());
            }
        }
        #[cfg(unix)]
        let task_launch_file = if plan.tasks.is_empty() {
            None
        } else {
            Some(
                crate::tasks::TaskLaunch {
                    tasks: &plan.tasks,
                    executable: &plan.executable,
                    args: &args,
                    env: &plan.env,
                }
                .write()?,
            )
        };
        let mut command = CommandBuilder::new(&plan.executable);
        command.args(&args);
        #[cfg(unix)]
        if let Some(file) = &task_launch_file {
            command = CommandBuilder::new(std::env::current_exe()?);
            command.arg("--internal-pre-launch-plan");
            command.arg(file.path());
        }
        command.cwd(&plan.cwd);
        command.env("TERM", "xterm-256color");
        command.env("COLORTERM", "truecolor");
        command.env_remove("NO_COLOR");
        command.env("CLICOLOR", "1");
        command.env("CLICOLOR_FORCE", "1");
        command.env("FORCE_COLOR", "3");
        if plan.tasks.is_empty() {
            for (name, value) in &plan.env {
                command.env(name, value);
            }
        }
        let child = pair
            .slave
            .spawn_command(command)
            .with_context(|| format!("Could not start {}", plan.executable.display()))?;
        drop(pair.slave);
        let (tx, output) = mpsc::sync_channel(128);
        let cancelled = Arc::new(AtomicBool::new(false));
        let reader_cancelled = cancelled.clone();
        let reader_thread = thread::spawn(move || {
            let mut buffer = [0; 8192];
            while !reader_cancelled.load(Ordering::Relaxed) {
                let message = match reader.read(&mut buffer) {
                    Ok(0) => Output::Closed,
                    Ok(count) => Output::Bytes(buffer[..count].to_vec()),
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        #[cfg(unix)]
                        match wait_for_output(reader_fd) {
                            Ok(()) => continue,
                            Err(error) => Output::Error(error.to_string()),
                        }
                        #[cfg(not(unix))]
                        {
                            thread::sleep(Duration::from_millis(5));
                            continue;
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    // Linux PTYs return EIO when their last slave closes.
                    #[cfg(unix)]
                    Err(error) if error.raw_os_error() == Some(libc::EIO) => Output::Closed,
                    Err(error) => Output::Error(error.to_string()),
                };
                let done = !matches!(message, Output::Bytes(_));
                let mut pending = message;
                loop {
                    match tx.try_send(pending) {
                        Ok(()) => break,
                        Err(TrySendError::Disconnected(_)) => return,
                        Err(TrySendError::Full(message)) => {
                            if reader_cancelled.load(Ordering::Relaxed) {
                                return;
                            }
                            pending = message;
                            thread::sleep(Duration::from_millis(5));
                        }
                    }
                }
                if done {
                    break;
                }
            }
        });
        Ok(Self {
            parser: vt100::Parser::new(
                initial_size.rows,
                initial_size.cols,
                Self::SCROLLBACK_CAPACITY,
            ),
            #[cfg(unix)]
            log: Default::default(),
            #[cfg(unix)]
            interactive_flutter: !matches!(
                plan.hot_capabilities,
                crate::batch_commands::HotCapabilities::Unsupported(
                    crate::batch_commands::HotExclusion::Test
                        | crate::batch_commands::HotExclusion::CustomRunner
                )
            ) && !options.iter().any(|arg| {
                matches!(
                    arg.as_str(),
                    "--machine" | "--machine=true" | "--no-resident" | "--resident=false"
                )
            }),
            animations: match &service_directory {
                Some(directory) => {
                    AnimationControl::with_service_file(directory.path().join("service-uri"))
                }
                None => AnimationControl::new(
                    !options
                        .iter()
                        .any(|arg| matches!(arg.as_str(), "--release" | "--release=true")),
                ),
            },
            scrollback_len: 0,
            max_columns: initial_size.cols,
            visual_revision: 0,
            master: pair.master,
            writer,
            child: ReapOnDrop(child),
            #[cfg(unix)]
            _task_launch_file: task_launch_file,
            output,
            reader: Some(reader_thread),
            cancelled,
            pending: vec![],
            escaped_sgr: EscapedSgr::default(),
            stop_requested: None,
            read_error: None,
            closed: false,
            exited: None,
            interrupt_sent: false,
            _service_directory: service_directory,
        })
    }

    pub fn reconnect_animations(&mut self) -> Result<()> {
        self.animations.reconnect()?;
        // Flutter's help command reprints debugger addresses without restarting
        // the app. This also recovers custom runners without a service file.
        self.send(b"h")
    }

    pub fn send(&mut self, bytes: &[u8]) -> Result<()> {
        if self.pending.len() + bytes.len() > 65_536 {
            bail!("Input queue is full; wait for Flutter to read input");
        }
        self.parser.screen_mut().set_scrollback(0);
        self.pending.extend_from_slice(bytes);
        if bytes == b"R" {
            self.animations.restarting();
        }
        self.flush_input()
    }

    fn flush_input(&mut self) -> Result<()> {
        while !self.pending.is_empty() {
            match self.writer.write(&self.pending) {
                Ok(0) => bail!("Flutter's input stream closed"),
                Ok(count) => {
                    self.pending.drain(..count);
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }

    pub fn request_stop(&mut self) -> Result<()> {
        if self.stop_requested.is_some() {
            self.force_stop();
            return Ok(());
        }
        self.stop_requested = Some(Instant::now());
        self.send(b"q")
    }

    pub fn force_stop(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self.child.0.process_id() {
            // portable-pty starts the command as a new session/group leader.
            // Signal only the owned group, including build/SDK subprocesses.
            // SAFETY: kill accesses no Rust memory. portable-pty created this
            // child's process group, and its negative id addresses that group.
            unsafe {
                libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
            }
        }
        #[cfg(not(unix))]
        {
            let _ = self.child.0.kill();
        }
    }

    /// Drains a bounded amount of output per frame and polls for completion.
    pub fn tick(&mut self) -> Result<Option<portable_pty::ExitStatus>> {
        self.tick_with_budget(Duration::from_millis(8))
    }

    /// Smaller per-session budgets keep a batch responsive under output floods.
    pub fn tick_with_budget(
        &mut self,
        budget: Duration,
    ) -> Result<Option<portable_pty::ExitStatus>> {
        let started = Instant::now();
        let mut had_output = false;
        // Input errors must not hide a process exit that happened concurrently.
        if let Err(error) = self.flush_input() {
            self.read_error = Some(error.to_string());
            self.pending.clear();
        }
        for _ in 0..64 {
            match self.output.try_recv() {
                Ok(Output::Bytes(bytes)) => {
                    had_output = true;
                    self.animations.feed(&bytes);
                    self.process_output(&bytes, false);
                    self.visual_revision = self.visual_revision.wrapping_add(1);
                }
                Ok(Output::Closed) => {
                    self.process_output(&[], true);
                    self.closed = true;
                }
                Ok(Output::Error(error)) => {
                    self.read_error = Some(error);
                    self.process_output(&[], true);
                    self.closed = true;
                }
                Err(_) => break,
            }
            // Keep flooding child output from monopolizing the UI thread.
            if started.elapsed() >= budget {
                break;
            }
        }
        self.update_scroll_bounds();
        if self.exited.is_none()
            && let Some(status) = self.child.0.try_wait()?
        {
            self.exited = Some((status, Instant::now()));
        }
        if let Some(start) = self.stop_requested.filter(|_| self.exited.is_none()) {
            if start.elapsed() >= Duration::from_secs(8) {
                self.force_stop();
            } else if start.elapsed() >= Duration::from_secs(1) && !self.interrupt_sent {
                // Tests and builds don't consume `q`; interrupt their owned group
                // so Flutter has a chance to clean up before the hard deadline.
                #[cfg(unix)]
                if let Some(pid) = self.child.0.process_id() {
                    // SAFETY: kill accesses no Rust memory; the negative id
                    // targets the group portable-pty created for this child.
                    unsafe {
                        libc::kill(-(pid as libc::pid_t), libc::SIGINT);
                    }
                }
                #[cfg(not(unix))]
                {
                    let _ = self.send(&[3]);
                }
                self.interrupt_sent = true;
            }
        }
        // Usually EOF follows immediately. A descendant retaining the PTY must
        // not prevent returning to the picker; Drop cleans up that owned group.
        if let Some((status, when)) = &self.exited
            && (self.closed
                || (!had_output && when.elapsed() >= Duration::from_millis(300))
                || when.elapsed() >= Duration::from_secs(2))
        {
            return Ok(Some(status.clone()));
        }
        Ok(None)
    }

    fn process_output(&mut self, bytes: &[u8], end: bool) {
        let normalized = self.escaped_sgr.feed(bytes, end);
        self.parser.process(&normalized);
        #[cfg(unix)]
        self.log.feed(&normalized);
    }

    #[cfg(unix)]
    pub fn take_log(&mut self) -> crate::session_log::SessionLog {
        self.process_output(&[], true);
        self.log.finish();
        std::mem::take(&mut self.log)
    }

    pub fn resize(&mut self, rows: u16, cols: u16) -> Result<()> {
        let next = size(rows, cols);
        if self.parser.screen().size() != (next.rows, next.cols) {
            self.master.resize(next)?;
            resize_screen(self.parser.screen_mut(), next.rows, next.cols);
            self.max_columns = self.max_columns.max(next.cols);
            self.update_scroll_bounds();
            self.visual_revision = self.visual_revision.wrapping_add(1);
        }
        Ok(())
    }

    pub fn scroll(&mut self, amount: isize) {
        let offset = self
            .parser
            .screen()
            .scrollback()
            .saturating_add_signed(amount);
        self.parser.screen_mut().set_scrollback(offset);
    }

    pub fn snapshot(&self) -> vt100::Screen {
        self.parser.screen().clone()
    }

    /// Transfer completed console history without duplicating its 10k-row heap.
    pub fn take_console(&mut self) -> vt100::Parser {
        std::mem::replace(&mut self.parser, vt100::Parser::new(1, 1, 0))
    }

    fn update_scroll_bounds(&mut self) {
        let screen = self.parser.screen_mut();
        let offset = screen.scrollback();
        screen.set_scrollback(usize::MAX);
        self.scrollback_len = screen.scrollback();
        screen.set_scrollback(offset);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
        self.force_stop();
        if let Some(reader) = self.reader.take() {
            #[cfg(unix)]
            {
                let _ = reader.join();
            }
            #[cfg(not(unix))]
            {
                drop(reader);
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    #[allow(clippy::unwrap_used)]
    fn snapshot_text(parser: &vt100::Parser) -> String {
        crate::console_snapshot::ConsoleSnapshot::capture(
            parser.screen().clone(),
            &AtomicBool::new(false),
        )
        .unwrap()
        .plain_text()
        .to_owned()
    }

    #[test]
    fn attaching_shorter_keeps_the_colored_tail_and_earlier_scrollback() {
        let mut parser = vt100::Parser::new(23, 109, 100);
        for n in 0..31 {
            parser.process(format!("line {n}\r\n").as_bytes());
        }
        parser.process(b"\x1b[38;2;12;200;99mREADY\x1b[m\r\n");
        let before = snapshot_text(&parser);
        parser.screen_mut().set_scrollback(4);
        let anchor = parser.screen().rows(0, 77).next();
        resize_screen(parser.screen_mut(), 9, 77);
        assert_eq!(parser.screen().rows(0, 77).next(), anchor);
        parser.screen_mut().set_scrollback(0);
        assert_eq!(snapshot_text(&parser), before);
        assert_eq!(parser.screen().cursor_position(), (8, 0));
        assert_eq!(
            parser.screen().cell(7, 0).unwrap().fgcolor(),
            vt100::Color::Rgb(12, 200, 99)
        );
        resize_screen(parser.screen_mut(), 25, 115);
        assert_eq!(snapshot_text(&parser), before);
    }

    #[test]
    fn height_change_preserves_a_pending_wrap_at_the_right_margin() {
        let mut parser = vt100::Parser::new(5, 6, 10);
        parser.process(b"before");
        resize_screen(parser.screen_mut(), 3, 6);
        parser.process(b"after");
        assert_eq!(snapshot_text(&parser), "beforeafter");
    }

    #[test]
    fn narrowing_reflows_soft_wraps_and_preserves_partial_child_sequences() {
        let mut parser = vt100::Parser::new(6, 12, 100);
        parser.process(b"before\r\n\x1b[38;2;12;200;99mabcdefghijklmnop\x1b[3");
        resize_screen(parser.screen_mut(), 4, 6);
        assert_eq!(snapshot_text(&parser), "before\nabcdefghijklmnop");
        assert_eq!(
            parser.screen().cell(3, 0).unwrap().fgcolor(),
            vt100::Color::Rgb(12, 200, 99)
        );
        parser.process(b"1mQ\xf0\x9f");
        resize_screen(parser.screen_mut(), 8, 24);
        parser.process(b"\x9a\x80");
        assert_eq!(snapshot_text(&parser), "before\nabcdefghijklmnopQ🚀");
        assert_eq!(
            parser.screen().cell(1, 16).unwrap().fgcolor(),
            vt100::Color::Idx(1)
        );
    }

    #[test]
    fn shrinking_through_a_wide_glyph_keeps_both_grids_safe_to_erase() {
        let mut parser = vt100::Parser::new(4, 8, 10);
        parser.process("abc界\x1b[?47habc界".as_bytes());
        resize_screen(parser.screen_mut(), 4, 4);
        assert!(parser.screen().alternate_screen());
        for _ in 0..2 {
            assert!(parser.screen().contents().contains('界'));
            parser.process(b"\x1b[H\x1b[K\x1b[?47l");
        }
        let mut session = Session::start(&command("exec sleep 30"), 0, 0).unwrap();
        assert_eq!(session.parser.screen().size(), (2, 2));
        session.parser.process("界界界".as_bytes());
        session.resize(1, 1).unwrap();
        assert_eq!(session.parser.screen().size(), (2, 2));
    }

    #[test]
    fn escaped_device_colors_survive_chunk_boundaries_and_preserve_other_text() {
        let input = br"flutter: \^[[2m[AutoRoute]\^[[0m \\^[[90mFINEST:\\^[[0m Popped \^[[2J";
        for split in 0..=input.len() {
            let mut decoder = super::EscapedSgr::default();
            let mut output = decoder.feed(&input[..split], false);
            output.extend(decoder.feed(&input[split..], false));
            output.extend(decoder.feed(&[], true));
            assert_eq!(
                output,
                b"flutter: \x1b[2m[AutoRoute]\x1b[0m \x1b[90mFINEST:\x1b[0m Popped \\^[[2J"
            );
            let mut parser = vt100::Parser::new(2, 100, 0);
            parser.process(&output);
            assert!(
                parser
                    .screen()
                    .contents()
                    .contains("[AutoRoute] FINEST: Popped")
            );
            assert_eq!(
                parser.screen().cell(0, 21).unwrap().fgcolor(),
                vt100::Color::Idx(8)
            );
        }
    }
    use super::*;
    fn command(script: &str) -> RunCommand {
        RunCommand {
            tasks: Default::default(),
            capture_vm_service: false,
            hot_capabilities: crate::batch_commands::HotCapabilities::Supported,
            executable: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            cwd: std::env::temp_dir(),
            env: Default::default(),
        }
    }

    #[test]
    fn service_files_are_private_per_session_and_cleaned_after_children_exit() {
        let directory = tempfile::tempdir().unwrap();
        let mut plan = command(
            "printf '%s' \"$1\" > \"$URI_LOG\"; printf 'CAPTURE READY\\r\\n'; exec sleep 30",
        );
        plan.capture_vm_service = true;
        plan.args.push("fixture".into());
        // Capture must be a Flutter option, before the application separator.
        plan.args
            .extend(["--".into(), "application argument".into()]);
        plan.env.insert(
            "URI_LOG".into(),
            directory
                .path()
                .join("uri.log")
                .to_string_lossy()
                .into_owned(),
        );
        let mut first = Session::start(&plan, 10, 80).unwrap();
        let first_path = first
            ._service_directory
            .as_ref()
            .unwrap()
            .path()
            .to_path_buf();
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&first_path).unwrap().permissions().mode() & 0o077,
            0
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while !first.parser.screen().contents().contains("CAPTURE READY") {
            assert!(Instant::now() < deadline);
            first.tick().unwrap();
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            std::fs::read_to_string(directory.path().join("uri.log")).unwrap(),
            format!(
                "--vmservice-out-file={}",
                first_path.join("service-uri").display()
            )
        );
        let second = Session::start(&plan, 10, 80).unwrap();
        let second_path = second
            ._service_directory
            .as_ref()
            .unwrap()
            .path()
            .to_path_buf();
        assert_ne!(first_path, second_path);
        drop(first);
        assert!(!first_path.exists());
        assert!(second_path.exists());
        drop(second);
        assert!(!second_path.exists());
    }

    #[test]
    fn explicit_service_output_is_not_overridden_or_deleted() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("user-service-uri");
        std::fs::write(&path, "user data").unwrap();
        let mut plan = command("exec sleep 30");
        plan.capture_vm_service = true;
        plan.args.extend([
            "fixture".into(),
            format!("--vmservice-out-file={}", path.display()),
        ]);
        let session = Session::start(&plan, 10, 80).unwrap();
        assert!(session._service_directory.is_none());
        drop(session);
        assert_eq!(std::fs::read_to_string(path).unwrap(), "user data");
    }

    #[test]
    fn pty_controls_resize_and_exit() {
        let mut session = Session::start(&command("stty raw -echo; printf 'ready\\r\\n'; while :; do c=$(dd bs=1 count=1 2>/dev/null); printf 'key:%s\\r\\n' \"$c\"; [ \"$c\" = q ] && exit 7; done"), 20, 90).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !session.parser.screen().contents().contains("ready") {
            assert!(Instant::now() < deadline);
            session.tick().unwrap();
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(session.max_columns, 90);
        session.resize(15, 120).unwrap();
        session.resize(15, 60).unwrap();
        assert_eq!(session.parser.screen().size(), (15, 60));
        assert_eq!(session.max_columns, 120);
        session.send(b"h").unwrap();
        session.send(b"v").unwrap();
        session.request_stop().unwrap();
        loop {
            assert!(Instant::now() < deadline);
            if let Some(status) = session.tick().unwrap() {
                assert_eq!(status.exit_code(), 7);
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(session.parser.screen().contents().contains("key:h"));
        assert!(session.parser.screen().contents().contains("key:v"));
    }

    #[test]
    fn dropping_a_session_with_backlogged_output_closes_the_pty_and_reaps_the_child() {
        let mut session = Session::start(&command("exec yes 'streaming output'"), 10, 40).unwrap();
        let pid = session.child.0.process_id().unwrap() as libc::pid_t;
        let deadline = Instant::now() + Duration::from_secs(3);
        while !session.parser.screen().contents().contains("streaming") {
            assert!(Instant::now() < deadline);
            session.tick().unwrap();
            thread::sleep(Duration::from_millis(5));
        }
        // Stop consuming so a busy writer can fill the PTY and reader queue.
        thread::sleep(Duration::from_millis(100));
        let (done, finished) = mpsc::sync_channel(1);
        thread::spawn(move || {
            drop(session);
            let _ = done.send(());
        });
        finished.recv_timeout(Duration::from_secs(3)).unwrap();
        // SAFETY: a null status pointer is permitted, and this pid identifies
        // only the child spawned above. An unreaped zombie would return pid.
        let result = unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) };
        assert_eq!(result, -1);
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ECHILD)
        );
    }

    #[test]
    fn ignored_quit_can_be_forced_and_reaped() {
        let mut session =
            Session::start(&command("trap '' HUP; while :; do sleep 1; done"), 10, 40).unwrap();
        session.request_stop().unwrap();
        session.request_stop().unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while session.tick().unwrap().is_none() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn child_color_policy_and_project_environment_overrides_are_explicit() {
        for (override_no_color, expected) in [
            (None, "env:xterm-256color|truecolor|3|unset"),
            (Some("project"), "env:xterm-256color|truecolor|3|project"),
        ] {
            let mut plan = command(
                "printf 'env:%s|%s|%s|%s' \"$TERM\" \"$COLORTERM\" \"$FORCE_COLOR\" \"${NO_COLOR-unset}\"",
            );
            if let Some(value) = override_no_color {
                plan.env.insert("NO_COLOR".into(), value.into());
            }
            let mut session = Session::start(&plan, 5, 100).unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            while session.tick().unwrap().is_none() {
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(5));
            }
            assert!(session.parser.screen().contents().contains(expected));
        }
    }

    #[test]
    fn retained_console_moves_its_cells_without_copying_history() {
        let mut session = Session::start(
            &command("printf 'saved output\\r\\n'; exec sleep 30"),
            12,
            60,
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while !session.parser.screen().contents().contains("saved output") {
            assert!(Instant::now() < deadline);
            session.tick().unwrap();
            thread::sleep(Duration::from_millis(5));
        }
        let cell = session.parser.screen().cell(0, 0).unwrap() as *const vt100::Cell;
        let console = session.take_console();
        assert_eq!(
            cell,
            console.screen().cell(0, 0).unwrap() as *const vt100::Cell
        );
        assert!(console.screen().contents().contains("saved output"));
        assert_eq!(session.parser.screen().size(), (1, 1));
    }
}
