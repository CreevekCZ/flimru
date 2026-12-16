//! Private, checkout-scoped history of completed and deliberately stopped runs.

use crate::{config_reload, session_log, tool::RunCommand};
use aho_corasick::{AhoCorasickBuilder, MatchKind};
use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, SyncSender},
    thread::{self, JoinHandle},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub const RUN_LIMIT: usize = 10;
const TEXT_LIMIT: usize = 256 * 1024;
const FILE_LIMIT: u64 = 1024 * 1024;
const WITHHELD: &str = "[Transcript withheld because known values could not be redacted.]\n";

pub fn checkout(workspace: &Path) -> &Path {
    workspace
        .ancestors()
        .find(|ancestor| ancestor.join(".git").symlink_metadata().is_ok())
        .unwrap_or(workspace)
}

#[derive(Clone)]
pub struct History(PathBuf);

#[derive(Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub started_millis: u64,
    pub configuration: String,
    pub device: String,
    pub outcome: String,
    pub error_summary: Option<String>,
    pub truncated: bool,
}

#[derive(Serialize, Deserialize)]
pub struct SavedLog {
    #[serde(flatten)]
    pub entry: Entry,
    pub text: String,
}

struct Job {
    history: History,
    entry: Entry,
    text: String,
    secrets: Redactions,
}

pub struct Capture {
    history: History,
    entry: Entry,
    secrets: Redactions,
}

impl Capture {
    pub fn new(
        history: History,
        run: u64,
        configuration: String,
        device: String,
        plan: &RunCommand,
    ) -> Self {
        let since_epoch = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        Self {
            history,
            entry: Entry {
                id: format!(
                    "{:020}-{}-{run}",
                    since_epoch.as_micros(),
                    std::process::id()
                ),
                started_millis: since_epoch.as_millis() as u64,
                configuration,
                device,
                outcome: String::new(),
                error_summary: None,
                truncated: false,
            },
            secrets: Redactions::new(plan),
        }
    }

    pub fn finish(
        mut self,
        log: &session_log::SessionLog,
        outcome: String,
        failed: bool,
        writer: &mut Writer,
    ) -> Result<()> {
        let (text, truncated) = log.archive_tail(TEXT_LIMIT);
        self.entry.truncated = truncated;
        self.entry.outcome = outcome;
        self.entry.error_summary = failed.then(String::new);
        writer.enqueue(Job {
            history: self.history,
            entry: self.entry,
            text,
            secrets: self.secrets,
        })
    }
}

/// One owned writer per app. Drop flushes queued log files before owner exit.
#[derive(Default)]
pub struct Writer {
    sender: Option<SyncSender<Job>>,
    worker: Option<JoinHandle<()>>,
    errors: Option<Receiver<()>>,
}

impl Writer {
    fn enqueue(&mut self, job: Job) -> Result<()> {
        if self.sender.is_none() {
            let (send_jobs, jobs) = mpsc::sync_channel::<Job>(16);
            let (send_errors, errors) = mpsc::sync_channel(1);
            let worker = thread::Builder::new()
                .name("flimru-history".into())
                .spawn(move || {
                    while let Ok(job) = jobs.recv() {
                        let Job {
                            history,
                            entry,
                            text,
                            secrets,
                        } = job;
                        if history.save(secrets.redact(entry, text)).is_err() {
                            let _ = send_errors.try_send(());
                        }
                    }
                })?;
            self.errors = Some(errors);
            self.worker = Some(worker);
            self.sender = Some(send_jobs);
        }
        let sender = self.sender.as_ref().context("History writer unavailable")?;
        // Never block a console frame on a busy disk.
        sender
            .try_send(job)
            .map_err(|_| anyhow::anyhow!("History writer is busy or unavailable"))
    }

    pub fn failed(&self) -> bool {
        self.errors
            .as_ref()
            .is_some_and(|errors| errors.try_recv().is_ok())
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl History {
    pub fn new(state_path: &Path, checkout: &Path) -> Self {
        let key = Sha256::digest(checkout.as_os_str().as_encoded_bytes());
        Self(
            state_path
                .with_file_name("flimru-run-history")
                .join(format!("{key:x}")),
        )
    }

    pub fn list(&self) -> Result<Vec<Entry>> {
        let ids = self.ids()?;
        let mut entries = Vec::new();
        for id in ids.into_iter().take(RUN_LIMIT) {
            match self.read(&id) {
                Ok(log) => entries.push(log.entry),
                Err(_) if !self.0.join(format!("{id}.json")).exists() => {} // Pruned after listing.
                Err(error) => return Err(error),
            }
        }
        Ok(entries)
    }

    pub fn read(&self, id: &str) -> Result<SavedLog> {
        ensure!(valid_id(id), "Invalid saved run ID");
        ensure!(self.validate(false)?, "No saved logs in this checkout");
        let file = private_file(&self.0.join(format!("{id}.json")), false)
            .context("Could not read the saved run")?;
        let mut bytes = Vec::new();
        file.take(FILE_LIMIT + 1).read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= FILE_LIMIT,
            "Saved log exceeds its size limit"
        );
        let log: SavedLog =
            serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("Saved log is invalid"))?;
        ensure!(log.entry.id == id, "Saved log has an invalid ID");
        Ok(log)
    }

    fn ids(&self) -> Result<Vec<String>> {
        if !self.validate(false)? {
            return Ok(Vec::new());
        }
        let mut ids = Vec::new();
        for file in fs::read_dir(&self.0)? {
            let name = file?.file_name();
            if let Some(id) = name
                .to_str()
                .and_then(|name| name.strip_suffix(".json"))
                .filter(|id| valid_id(id))
            {
                ids.push(id.to_owned());
            }
        }
        ids.sort_unstable_by(|a, b| b.cmp(a));
        Ok(ids)
    }

    fn validate(&self, create: bool) -> Result<bool> {
        let root = self.0.parent().context("History root is missing")?;
        if create {
            fs::create_dir_all(
                root.parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or(Path::new(".")),
            )?;
        }
        for directory in [root, &self.0] {
            if create {
                match fs::DirBuilder::new().mode(0o700).create(directory) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(error.into()),
                }
            }
            let metadata = match directory.symlink_metadata() {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound && !create => {
                    return Ok(false);
                }
                Err(error) => return Err(error.into()),
            };
            ensure!(
                metadata.is_dir() && private(&metadata, 0o700),
                "Run history requires private directories owned by the current user"
            );
        }
        Ok(true)
    }

    fn save(&self, log: SavedLog) -> Result<()> {
        self.validate(true)?;
        let lock = private_file(&self.0.join(".lock"), true)?;
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while let Err(error) = lock.try_lock() {
            match error {
                std::fs::TryLockError::WouldBlock if std::time::Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(10));
                }
                other => return Err(other.into()),
            }
        }
        let id = &log.entry.id;
        let mut file = tempfile::NamedTempFile::new_in(&self.0)?;
        serde_json::to_writer(&mut file, &log)?;
        ensure!(
            file.as_file().metadata()?.len() <= FILE_LIMIT,
            "Saved log exceeds its size limit"
        );
        file.flush()?;
        file.as_file().sync_all()?;
        file.persist_noclobber(self.0.join(format!("{id}.json")))?;
        for expired in self.ids()?.into_iter().skip(RUN_LIMIT) {
            fs::remove_file(self.0.join(format!("{expired}.json")))?;
        }
        Ok(())
    }
}

fn valid_id(id: &str) -> bool {
    let mut parts = id.split('-');
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    parts
        .next()
        .is_some_and(|part| part.len() == 20 && digits(part))
        && parts
            .next()
            .is_some_and(|part| part.len() <= 10 && digits(part))
        && parts
            .next()
            .is_some_and(|part| part.len() <= 20 && digits(part))
        && parts.next().is_none()
}

fn private(metadata: &fs::Metadata, mode: u32) -> bool {
    // SAFETY: geteuid has no arguments and accesses no Rust memory.
    let uid = unsafe { libc::geteuid() };
    metadata.uid() == uid && metadata.mode() & 0o777 == mode
}

fn private_file(path: &Path, create: bool) -> Result<File> {
    let file = File::options()
        .read(true)
        .write(create)
        .create(create)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file() && private(&metadata, 0o600),
        "Run history requires private files owned by the current user"
    );
    Ok(file)
}

struct Redactions {
    values: Vec<String>,
    files: Vec<PathBuf>,
}

impl Redactions {
    fn new(plan: &RunCommand) -> Self {
        let mut values: Vec<_> = std::env::vars_os()
            .filter_map(|(_, value)| value.into_string().ok())
            .collect();
        values.extend(
            plan.env
                .values()
                .chain(plan.tasks.environment_values())
                .cloned(),
        );
        let mut files = Vec::new();
        let mut args = crate::tool::before_separator(&plan.args)
            .iter()
            .map(String::as_str);
        while let Some(arg) = args.next() {
            if let Some(define) = arg
                .strip_prefix("--dart-define=")
                .or_else(|| (arg == "--dart-define").then(|| args.next()).flatten())
            {
                add_define(&mut values, define);
            } else if let Some(path) = arg.strip_prefix("--dart-define-from-file=").or_else(|| {
                (arg == "--dart-define-from-file")
                    .then(|| args.next())
                    .flatten()
            }) {
                files.push(plan.cwd.join(path));
            }
        }
        Self { values, files }
    }

    fn redact(mut self, mut entry: Entry, mut text: String) -> SavedLog {
        let decoded = self
            .files
            .iter()
            .try_for_each(|file| load_defines(file, &mut self.values));
        let patterns = self
            .values
            .iter()
            .flat_map(|value| {
                let normalized = value.replace("\r\n", "\n").replace('\r', "\n");
                let escaped = serde_json::to_string(value).unwrap_or_default();
                value
                    .lines()
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .chain([
                        value.clone(),
                        normalized,
                        escaped
                            .get(1..escaped.len().saturating_sub(1))
                            .unwrap_or_default()
                            .to_owned(),
                    ])
            })
            .filter(|value| !value.is_empty())
            .collect::<std::collections::BTreeSet<_>>();
        match decoded.and_then(|()| {
            anyhow::Ok(
                AhoCorasickBuilder::new()
                    .match_kind(MatchKind::LeftmostLongest)
                    .build(patterns)?,
            )
        }) {
            Ok(matcher) => {
                for target in [
                    &mut entry.configuration,
                    &mut entry.device,
                    &mut entry.outcome,
                ] {
                    *target = redact_text(&matcher, target, 1024).0;
                }
                let (cleaned, truncated) = redact_text(&matcher, &text, TEXT_LIMIT);
                text = cleaned;
                entry.truncated |= truncated;
                if entry.error_summary.is_some() {
                    entry.error_summary =
                        Some(crate::failure_summary::summarize(&text, &entry.outcome));
                }
            }
            Err(_) => {
                entry.configuration = "Saved run".into();
                entry.device.clear();
                entry.outcome = "Output withheld".into();
                entry.error_summary = None;
                text = WITHHELD.into();
            }
        }
        SavedLog { entry, text }
    }
}

fn redact_text(matcher: &aho_corasick::AhoCorasick, text: &str, limit: usize) -> (String, bool) {
    let mut cleaned = String::new();
    let mut start = 0;
    for found in matcher.find_iter(text) {
        cleaned.push_str(&text[start..found.start()]);
        cleaned.push_str("[redacted]");
        if cleaned.len() > limit {
            cleaned.truncate(cleaned.floor_char_boundary(limit));
            return (cleaned, true);
        }
        start = found.end();
    }
    cleaned.push_str(&text[start..]);
    let truncated = cleaned.len() > limit;
    cleaned.truncate(cleaned.floor_char_boundary(limit));
    (cleaned, truncated)
}

fn add_define(values: &mut Vec<String>, define: &str) {
    let value = define.split_once('=').map_or(define, |(_, value)| value);
    values.push(value.to_owned());
    values.push(STANDARD.encode(define));
}

fn load_defines(path: &Path, values: &mut Vec<String>) -> Result<()> {
    let raw = config_reload::read_text(path)?;
    if raw
        .trim_start_matches('\u{feff}')
        .trim_start()
        .starts_with('{')
    {
        let defines: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(raw.trim_start_matches('\u{feff}'))?;
        for (key, value) in defines {
            let plain = match value {
                serde_json::Value::String(value) => value,
                serde_json::Value::Bool(_)
                | serde_json::Value::Number(_)
                | serde_json::Value::Null => value.to_string(),
                _ => anyhow::bail!("Unsupported define value"),
            };
            add_define(values, &format!("{key}={plain}"));
        }
    } else {
        for line in raw
            .trim_start_matches('\u{feff}')
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
        {
            let (key, value) = line.split_once('=').context("Unsupported define file")?;
            let value = value.trim();
            add_define(
                values,
                &format!("{}={value}", key.trim().trim_start_matches("export ")),
            );
            values.push(value.trim_matches(['\'', '"']).to_owned());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn entry() -> Entry {
        Entry {
            id: String::new(),
            started_millis: 0,
            configuration: "Debug".into(),
            device: "Test device".into(),
            outcome: "Exit code 1".into(),
            error_summary: Some(String::new()),
            truncated: false,
        }
    }

    #[test]
    fn history_prunes_by_start_and_keeps_each_checkout_private() {
        let directory = tempfile::tempdir().unwrap();
        let state = directory.path().join("settings/state.json");
        let a = History::new(&state, Path::new("/test/checkout-a"));
        let b = History::new(&state, Path::new("/test/checkout-b"));
        for number in [1, 2, 4, 5, 6, 7, 8, 9, 10, 11, 12, 3] {
            let mut entry = entry();
            entry.id = format!("{number:020}-1-1");
            a.save(SavedLog {
                entry,
                text: format!("run {number}"),
            })
            .unwrap();
        }
        let entries = a.list().unwrap();
        assert_eq!(entries.len(), RUN_LIMIT);
        assert_eq!(a.read(&entries[0].id).unwrap().text, "run 12");
        assert_eq!(a.read(&entries[9].id).unwrap().text, "run 3");
        assert!(a.read("00000000000000000002-1-1").is_err());
        assert!(b.list().unwrap().is_empty());
        assert_eq!(a.0.metadata().unwrap().mode() & 0o777, 0o700);
        assert_eq!(
            a.0.join(format!("{}.json", entries[0].id))
                .metadata()
                .unwrap()
                .mode()
                & 0o777,
            0o600
        );
        assert!(a.read("../state").is_err());
    }

    #[test]
    fn redaction_handles_define_encodings_files_and_bounded_replacements() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(
            directory.path().join("vars.json"),
            r#"{"API":"private-from-file"}"#,
        )
        .unwrap();
        let plan = RunCommand {
            executable: "flutter".into(),
            cwd: directory.path().into(),
            capture_vm_service: false,
            hot_capabilities: crate::batch_commands::HotCapabilities::Supported,
            tasks: Default::default(),
            env: BTreeMap::from([
                ("env".into(), "secret-env".into()),
                ("flag".into(), "x".into()),
            ]),
            args: [
                "--dart-define=INLINE=private-inline",
                "--dart-define",
                "OTHER=private-split",
                "--dart-define-from-file=vars.json",
            ]
            .map(str::to_owned)
            .to_vec(),
        };
        let encoded = STANDARD.encode("INLINE=private-inline");
        let log = Redactions::new(&plan).redact(
            entry(),
            format!("Error: {encoded} secret-env private-inline private-split private-from-file\n"),
        );
        assert!(!log.text.contains("private-"));
        assert!(!log.text.contains("secret-env"));
        assert!(!log.text.contains(&encoded));
        assert_eq!(
            log.entry.error_summary.as_deref(),
            Some("Error: [redacted] [redacted] [redacted] [redacted] [redacted]")
        );
        let long = Redactions::new(&plan).redact(entry(), "x".repeat(TEXT_LIMIT));
        assert!(long.entry.truncated);
        assert!(long.text.len() <= TEXT_LIMIT);
        assert!(!long.text.contains('x'));
        std::fs::remove_file(directory.path().join("vars.json")).unwrap();
        let withheld = Redactions::new(&plan).redact(entry(), "unknown file secret".into());
        assert_eq!(withheld.text, WITHHELD);
    }
}
