//! Project-scoped Unix socket. Only the workspace owner holds this listener.

use super::{Request, WireRequest};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use socket2::{Domain, SockAddr, Socket, Type};
use std::{
    collections::VecDeque,
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Read, Write},
    net::Shutdown,
    os::fd::{AsRawFd, OwnedFd},
    os::unix::{
        ffi::OsStringExt,
        fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const MAX_CONNECTIONS: usize = 16;
pub const MAX_REQUEST: usize = 32 * 1024;
const MAX_RESPONSE: usize = 16 * 1024 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);
const START_TIMEOUT: Duration = Duration::from_secs(32);
const UI_TIMEOUT: Duration = Duration::from_secs(5);
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Serialize, Deserialize)]
enum Reply {
    Success(Value),
    Error(String),
}

struct Pending {
    wire: WireRequest,
    deadline: Instant,
    reply: mpsc::SyncSender<Reply>,
}

pub struct Viewer {
    pub stream: UnixStream,
    pub catalog: Result<Option<Box<crate::worktree_picker::Prepared>>>,
}

pub struct Server {
    listener: UnixListener,
    receiver: Option<mpsc::Receiver<Pending>>,
    sender: mpsc::SyncSender<Pending>,
    workers: Vec<Worker>,
    delayed: VecDeque<Pending>,
    viewers: mpsc::SyncSender<Viewer>,
    pub views: mpsc::Receiver<Viewer>,
    endpoint: Endpoint,
    socket_identity: fs::Metadata,
    lock: File,
    pub instance: String,
    pub router: Option<Arc<super::checkout::Router>>,
}

struct Worker {
    handle: JoinHandle<()>,
    stream: UnixStream,
}

struct Endpoint {
    root: PathBuf,
    socket: PathBuf,
    lock: PathBuf,
}

impl Endpoint {
    fn new(workspace: &Path, create: bool) -> Result<Self> {
        // SAFETY: geteuid has no arguments or memory effects.
        let uid = unsafe { libc::geteuid() };
        // Keep sun_path short even when the Flutter checkout has a long path.
        let root = PathBuf::from(format!("/tmp/flimru-{uid}"));
        if create {
            match fs::DirBuilder::new().mode(0o700).create(&root) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => {
                    return Err(error).context("Could not create private Flimru directory");
                }
            }
        }
        let meta = fs::symlink_metadata(&root)?;
        ensure!(
            meta.is_dir() && meta.uid() == uid && meta.mode() & 0o777 == 0o700,
            "{} must be a real directory owned by the current user with mode 0700",
            root.display()
        );
        let key = Sha256::digest(workspace.as_os_str().as_encoded_bytes());
        let stem: String = key[..16].iter().map(|byte| format!("{byte:02x}")).collect();
        Ok(Self {
            socket: root.join(format!("{stem}.sock")),
            lock: root.join(format!("{stem}.lock")),
            root,
        })
    }

    /// Serialize lock-file creation and unlinking. The project lock itself is
    /// held for the listener's lifetime, including while the UI is idle.
    fn lock_directory(&self) -> io::Result<File> {
        let directory = File::open(&self.root)?;
        directory.lock()?;
        Ok(directory)
    }

    fn socket_exists(&self) -> io::Result<bool> {
        match fs::symlink_metadata(&self.socket) {
            Ok(meta) if meta.file_type().is_socket() => Ok(true),
            Ok(_) => Err(io::Error::other(format!(
                "Expected a Unix socket at {}",
                self.socket.display()
            ))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }
}

impl Server {
    pub fn bind(workspace: &Path) -> Result<Self> {
        let endpoint = Endpoint::new(workspace, true)?;
        let directory = endpoint.lock_directory()?;
        let existing_socket = endpoint.socket_exists()?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&endpoint.lock)?;
        ensure!(lock.metadata()?.is_file(), "Invalid Flimru workspace lock");
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                bail!("Another Flimru process already owns this workspace.")
            }
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
        let listener = (|| -> io::Result<_> {
            if existing_socket {
                match connect(&endpoint.socket) {
                    Ok(_) => return Err(io::ErrorKind::AddrInUse.into()),
                    Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => {
                        fs::remove_file(&endpoint.socket)?;
                    }
                    Err(error) => return Err(error),
                }
            }
            let listener = UnixListener::bind(&endpoint.socket)?;
            let identity = fs::symlink_metadata(&endpoint.socket)?;
            if let Err(error) = listener.set_nonblocking(true) {
                remove_owned(&endpoint.socket, Ok(identity));
                return Err(error);
            }
            Ok((listener, identity))
        })();
        let (listener, socket_identity) = match listener {
            Ok(pair) => pair,
            Err(error) => {
                remove_owned(&endpoint.lock, lock.metadata());
                return Err(error).context("Could not open the local Flimru socket");
            }
        };
        drop(directory);
        let (sender, receiver) = mpsc::sync_channel(MAX_CONNECTIONS);
        let instance = format!(
            "{:x}{:x}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos(),
            std::process::id()
        );
        let (viewers, views) = mpsc::sync_channel(2);
        Ok(Self {
            listener,
            receiver: Some(receiver),
            sender,
            workers: Vec::new(),
            delayed: VecDeque::new(),
            viewers,
            views,
            endpoint,
            instance,
            router: None,
            socket_identity,
            lock,
        })
    }

    pub fn accept(&mut self) {
        let mut index = 0;
        while index < self.workers.len() {
            if self.workers[index].handle.is_finished() {
                let _ = self.workers.swap_remove(index).handle.join();
            } else {
                index += 1;
            }
        }
        for _ in 0..4 {
            let Ok((stream, _)) = self.listener.accept() else {
                break;
            };
            if self.workers.len() >= MAX_CONNECTIONS {
                continue;
            }
            let Ok(interrupt) = stream.try_clone() else {
                continue;
            };
            let sender = self.sender.clone();
            let viewers = self.viewers.clone();
            let router = self.router.clone();
            if let Ok(handle) =
                thread::Builder::new()
                    .name("flimru-client".into())
                    .spawn(move || {
                        let _ = serve_client(stream, &sender, &viewers, router.as_deref());
                    })
            {
                self.workers.push(Worker {
                    handle,
                    stream: interrupt,
                });
            }
        }
    }

    pub fn busy(&self) -> bool {
        !self.workers.is_empty() || !self.delayed.is_empty()
    }

    pub fn service(
        &mut self,
        discovering: bool,
        mut handle: impl FnMut(WireRequest) -> Result<Value>,
    ) {
        let Some(receiver) = &self.receiver else {
            return;
        };
        // Bound the work accepted in a single UI frame. All reads/writes on
        // client sockets happen on workers, including slow or abandoned reads.
        for _ in 0..4 {
            let pending = if discovering {
                None
            } else {
                self.delayed.pop_front()
            };
            let Some(pending) = pending.or_else(|| receiver.try_recv().ok()) else {
                break;
            };
            if discovering
                && pending.wire.prepared.is_none()
                && matches!(pending.wire.request, Request::Start(_))
            {
                self.delayed.push_back(pending);
                continue;
            }
            if Instant::now() >= pending.deadline {
                continue;
            }
            let reply = match handle(pending.wire) {
                Ok(value) => Reply::Success(value),
                Err(error) => Reply::Error(
                    format!("{error:#}")
                        .chars()
                        .filter(|ch| !ch.is_control())
                        .take(4096)
                        .collect(),
                ),
            };
            let _ = pending.reply.try_send(reply);
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(router) = &self.router {
            router
                .stopping
                .store(true, std::sync::atomic::Ordering::Release);
        }
        self.receiver.take();
        self.delayed.clear();
        for worker in &self.workers {
            let _ = worker.stream.shutdown(Shutdown::Both);
        }
        for worker in self.workers.drain(..) {
            let _ = worker.handle.join();
        }
        if let Ok(_directory) = self.endpoint.lock_directory() {
            remove_owned(&self.endpoint.socket, Ok(self.socket_identity.clone()));
            remove_owned(&self.endpoint.lock, self.lock.metadata());
        }
    }
}

fn remove_owned(path: &Path, original: io::Result<fs::Metadata>) {
    if let Ok(original) = original
        && let Ok(current) = fs::symlink_metadata(path)
        && original.file_type() == current.file_type()
        && (original.dev(), original.ino()) == (current.dev(), current.ino())
    {
        let _ = fs::remove_file(path);
    }
}

fn serve_client(
    mut socket: UnixStream,
    sender: &mpsc::SyncSender<Pending>,
    viewers: &mpsc::SyncSender<Viewer>,
    router: Option<&super::checkout::Router>,
) -> Result<()> {
    // JSON requests still end at EOF. A distinct binary preamble hands off a
    // persistent terminal connection without granting raw PTY access.
    // Darwin can propagate the listener's O_NONBLOCK flag to accepted
    // sockets. A connected client may not have sent its first byte yet.
    // Only the worker reads the bounded handshake, never the UI thread.
    socket.set_nonblocking(false)?;
    socket.set_read_timeout(Some(REQUEST_TIMEOUT))?;
    let mut prefix = [0; 1];
    socket.read_exact(&mut prefix)?;
    if prefix[0] == 0 {
        let mut version = [0; 4];
        socket.read_exact(&mut version)?;
        ensure!(
            u32::from_be_bytes(version) == super::WIRE_VERSION,
            "Incompatible terminal client"
        );
        let mut length = [0; 4];
        socket.read_exact(&mut length)?;
        let length = u32::from_be_bytes(length) as usize;
        ensure!(length <= MAX_REQUEST, "Invalid workspace path length");
        let mut bytes = vec![0; length];
        socket.read_exact(&mut bytes)?;
        let workspace = PathBuf::from(std::ffi::OsString::from_vec(bytes));
        let catalog = router
            .context("Owner is unavailable")
            .and_then(|r| r.viewer(&workspace));
        socket.set_nonblocking(true)?;
        let _ = viewers.try_send(Viewer {
            stream: socket,
            catalog,
        });
        return Ok(());
    }
    let stream = &socket;
    let mut bytes = read_frame(stream, MAX_REQUEST - 1, REQUEST_TIMEOUT)?;
    bytes.insert(0, prefix[0]);
    // Slow Git or SDK probes are part of the caller's deadline. A launch
    // must not enter the queue after its client has already given up.
    let received = Instant::now();
    let wire = serde_json::from_slice::<WireRequest>(&bytes);
    let wire = match wire {
        Ok(mut wire)
            if (wire.version == super::WIRE_VERSION
                || (wire.version == 1 && wire.route.is_none() && wire.requirements.is_none()))
                // Selectors must have been resolved into a checked route.
                && !matches!(&wire.request,
                    Request::Targets { worktree: Some(_), .. }
                    | Request::Start(super::Start { worktree: Some(_), .. })) =>
        {
            if wire.route.is_some() {
                let prepared = router
                    .context("The Flimru owner cannot route this request")
                    .and_then(|r| r.prepare(&mut wire, received + START_TIMEOUT));
                if let Err(error) = prepared {
                    let message: String = format!("{error:#}")
                        .chars()
                        .filter(|ch| !ch.is_control())
                        .take(4096)
                        .collect();
                    write_frame(stream, &serde_json::to_vec(&Reply::Error(message))?)?;
                    return Ok(());
                }
            }
            Some(wire)
        }
        _ => None,
    };
    let reply = match wire {
        Some(wire) => {
            let (reply, response) = mpsc::sync_channel(1);
            let timeout = if wire.route.is_some() || matches!(wire.request, Request::Start(_)) {
                START_TIMEOUT
            } else {
                UI_TIMEOUT
            };
            let deadline = received + timeout;
            let pending = Pending {
                wire,
                deadline,
                reply,
            };
            if sender.try_send(pending).is_err() {
                Reply::Error("Flimru is busy. Wait briefly and retry.".into())
            } else {
                response.recv_timeout(deadline.saturating_duration_since(Instant::now())).unwrap_or_else(|_| {
                    Reply::Error("Flimru did not respond in time. Check the session list before retrying a launch or control.".into())
                })
            }
        }
        _ => Reply::Error("Invalid request or incompatible Flimru version. Use the same binary for the TUI and clients.".into()),
    };
    let mut bytes = serde_json::to_vec(&reply)?;
    if bytes.len() > MAX_RESPONSE {
        bytes = serde_json::to_vec(&Reply::Error(
            "Flimru reply exceeded the size limit.".into(),
        ))?;
    }
    write_frame(stream, &bytes)?;
    stream.shutdown(Shutdown::Write)?;
    Ok(())
}

fn wait_ready(stream: &UnixStream, events: libc::c_short, deadline: Instant) -> Result<()> {
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        ensure!(!left.is_zero(), "Flimru socket timed out");
        // A peer may already have closed after its last write. Darwin can
        // reject setsockopt on that socket even though a full reply remains.
        let mut fd = libc::pollfd {
            fd: stream.as_raw_fd(),
            events,
            revents: 0,
        };
        // SAFETY: fd is one initialized pollfd borrowing the live stream for the call.
        let ready = unsafe { libc::poll(&mut fd, 1, left.as_millis().max(1) as i32) };
        if ready < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error.into());
        }
        ensure!(ready != 0, "Flimru socket timed out");
        return Ok(());
    }
}

fn read_frame(mut stream: &UnixStream, limit: usize, timeout: Duration) -> Result<Vec<u8>> {
    let deadline = Instant::now() + timeout;
    let mut body = Vec::new();
    let mut buffer = [0; 8192];
    loop {
        wait_ready(stream, libc::POLLIN, deadline)?;
        match stream.read(&mut buffer) {
            Ok(0) => return Ok(body),
            Ok(count) => {
                ensure!(
                    body.len() + count <= limit,
                    "Flimru request or reply exceeded the size limit"
                );
                body.extend_from_slice(&buffer[..count]);
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                ) => {}
            Err(error) => return Err(error.into()),
        }
    }
}

fn write_frame(mut stream: &UnixStream, mut body: &[u8]) -> Result<()> {
    let deadline = Instant::now() + REQUEST_TIMEOUT;
    stream.set_nonblocking(true)?;
    while !body.is_empty() {
        wait_ready(stream, libc::POLLOUT, deadline)?;
        match stream.write(body) {
            Ok(0) => bail!("Flimru socket closed while writing"),
            Ok(count) => body = &body[count..],
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                ) => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

fn endpoint(workspace: &Path) -> Result<Option<Endpoint>> {
    match Endpoint::new(workspace, false) {
        Ok(endpoint) => Ok(Some(endpoint)),
        Err(error)
            if error
                .downcast_ref::<io::Error>()
                .is_some_and(|e| e.kind() == io::ErrorKind::NotFound) =>
        {
            Ok(None)
        }
        Err(error) => Err(error.context("Could not access the private Flimru socket directory")),
    }
}

/// A missing or refused socket can be stale. A held project lock means a
/// real owner is starting or unhealthy, so never report an empty list then.
pub fn owned(workspace: &Path) -> Result<bool> {
    let Some(endpoint) = endpoint(workspace)? else {
        return Ok(false);
    };
    let _directory = endpoint.lock_directory()?;
    let file = match OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(endpoint.lock)
    {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    ensure!(file.metadata()?.is_file(), "Invalid Flimru workspace lock");
    match file.try_lock() {
        Ok(()) => Ok(false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(e)) => Err(e.into()),
    }
}

pub fn connection(workspace: &Path) -> Result<Option<UnixStream>> {
    let Some(endpoint) = endpoint(workspace)? else {
        return Ok(None);
    };
    for attempt in 0..=4 {
        endpoint.socket_exists()?;
        match connect(&endpoint.socket) {
            Ok(stream) => return Ok(Some(stream)),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                ) =>
            {
                if !owned(workspace)? {
                    // A concurrent bind can complete between connect and lock inspection.
                    return Ok(None);
                }
                if attempt < 4 {
                    thread::sleep(Duration::from_millis(25));
                    continue;
                }
                return Err(e)
                    .context("The Flimru owner holds the lock but its socket is unreachable");
            }
            Err(e) => return Err(e).context("Could not connect to the local Flimru owner"),
        }
    }
    bail!("Could not reach the workspace owner")
}

pub(super) fn request(
    stream: UnixStream,
    request: Request,
    requirements: Option<super::Requirements>,
    route: Option<super::checkout::Destination>,
) -> Result<Value> {
    let timeout = if route.is_some() || matches!(request, Request::Start(_)) {
        START_TIMEOUT + RESPONSE_TIMEOUT
    } else {
        RESPONSE_TIMEOUT
    };
    let bytes = serde_json::to_vec(&WireRequest {
        version: if route.is_some() || requirements.is_some() {
            super::WIRE_VERSION
        } else {
            1
        },
        route,
        prepared: None,
        requirements,
        request,
    })?;
    ensure!(
        bytes.len() <= MAX_REQUEST,
        "Flimru request exceeded the size limit"
    );
    write_frame(&stream, &bytes)?;
    stream.shutdown(Shutdown::Write)?;
    let bytes = read_frame(&stream, MAX_RESPONSE, timeout)
        .context("The Flimru connection ended or timed out. Check the session list before retrying a launch or control.")?;
    match serde_json::from_slice(&bytes).context(
        "Flimru closed the connection or returned an incompatible reply. Check the session list and use the same binary for the owner and clients.",
    )? {
        Reply::Success(value) => Ok(value),
        Reply::Error(message) => bail!("{message}"),
    }
}

fn connect(path: &Path) -> io::Result<UnixStream> {
    let socket = Socket::new(Domain::UNIX, Type::STREAM, None)?;
    // A congested accept queue can block a normal UnixStream::connect.
    socket.connect_timeout(&SockAddr::unix(path)?, REQUEST_TIMEOUT)?;
    Ok(UnixStream::from(OwnedFd::from(socket)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepted_nonblocking_socket_waits_for_a_delayed_handshake() -> Result<()> {
        let (mut client, socket) = UnixStream::pair()?;
        // Model the inheritance of O_NONBLOCK on macOS, on all platforms.
        socket.set_nonblocking(true)?;
        let (sender, _requests) = mpsc::sync_channel(1);
        let (viewers, views) = mpsc::sync_channel(1);
        let worker = thread::spawn(move || serve_client(socket, &sender, &viewers, None));
        thread::sleep(Duration::from_millis(50));
        client.write_all(&[0])?;
        thread::sleep(Duration::from_millis(10));
        client.write_all(&super::super::WIRE_VERSION.to_be_bytes())?;
        client.write_all(&0_u32.to_be_bytes())?;
        worker
            .join()
            .map_err(|_| anyhow::anyhow!("Worker panicked"))??;
        ensure!(views.try_recv().is_ok(), "Terminal handoff failed");
        Ok(())
    }

    #[test]
    fn missing_locked_socket_and_replaced_endpoint_are_errors() -> Result<()> {
        let project = tempfile::tempdir()?;
        let workspace = fs::canonicalize(project.path())?;
        let server = Server::bind(&workspace)?;
        let path = server.endpoint.socket.clone();
        fs::remove_file(&path)?;
        ensure!(connection(&workspace).is_err());
        fs::write(&path, "other file")?;
        drop(server);
        let connect_error = connection(&workspace).is_err();
        let bind_error = Server::bind(&workspace).is_err();
        let contents = fs::read_to_string(&path)?;
        fs::remove_file(path)?;
        ensure!(connect_error && bind_error && contents == "other file");
        Ok(())
    }

    #[test]
    fn stale_socket_is_replaced_and_a_stalled_reader_does_not_block_other_clients() -> Result<()> {
        let project = tempfile::tempdir()?;
        let workspace = fs::canonicalize(project.path())?;
        let endpoint = Endpoint::new(&workspace, true)?;
        drop(UnixListener::bind(&endpoint.socket)?);
        let mut server = Server::bind(&workspace)?;

        let stalled = connect(&endpoint.socket)?;
        let request_bytes = serde_json::to_vec(&WireRequest {
            version: super::super::WIRE_VERSION,
            route: None,
            prepared: None,
            requirements: None,
            request: Request::Targets {
                config_offset: 0,
                show_incompatible: false,
                worktree: None,
            },
        })?;
        write_frame(&stalled, &request_bytes)?;
        stalled.shutdown(Shutdown::Write)?;
        let mut big_reply = Some(Value::String("x".repeat(4 * 1024 * 1024)));
        let deadline = Instant::now() + Duration::from_secs(3);
        while big_reply.is_some() {
            ensure!(
                Instant::now() < deadline,
                "Stalled client request was not serviced"
            );
            server.accept();
            server.service(false, |_| big_reply.take().context("Duplicate request"));
            thread::sleep(Duration::from_millis(5));
        }

        let fast_workspace = workspace.clone();
        let fast = thread::spawn(move || {
            request(
                connection(&fast_workspace)?.context("missing owner")?,
                Request::Sessions { id: None },
                None,
                None,
            )
        });
        let deadline = Instant::now() + Duration::from_secs(3);
        while !fast.is_finished() && Instant::now() < deadline {
            server.accept();
            server.service(false, |_| Ok(serde_json::json!({"sessions": []})));
            thread::sleep(Duration::from_millis(5));
        }
        let finished = fast.is_finished();
        drop(server);
        ensure!(
            fast.join()
                .map_err(|_| anyhow::anyhow!("Client panicked"))??["sessions"]
                == serde_json::json!([])
        );
        ensure!(
            finished,
            "Another client's reply was blocked by the stalled reader"
        );
        ensure!(!endpoint.socket.exists() && !endpoint.lock.exists());
        Ok(())
    }
}
