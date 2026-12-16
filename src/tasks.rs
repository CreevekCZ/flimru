//! Resolve VS Code tasks before spawning, then execute them inside the run PTY.

use crate::config::{expand_variables, parse_jsonc};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Tasks(Vec<Task>);

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
struct Task {
    label: String,
    command: Option<Command>,
    dependencies: Vec<usize>,
    sequential: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
struct Command {
    executable: String,
    args: Vec<String>,
    cwd: PathBuf,
    env: BTreeMap<String, String>,
}

impl Tasks {
    pub fn load(workspace: &Path, label: &str) -> Result<Self> {
        if !cfg!(unix) {
            bail!("preLaunchTask is currently supported on Unix only");
        }
        let path = workspace.join(".vscode/tasks.json");
        let raw = crate::config_reload::read_text(&path)
            .map_err(|error| anyhow::anyhow!("Could not read .vscode/tasks.json ({error:?})"))?;
        let root = parse_jsonc(&raw, &path)?;
        let root = root.as_object().context("tasks.json must be an object")?;
        check_fields(root, &["version", "tasks", "inputs"], "tasks.json")?;
        ensure!(
            root.get("version").and_then(Value::as_str) == Some("2.0.0"),
            "tasks.json version must be 2.0.0"
        );
        let tasks = root
            .get("tasks")
            .and_then(Value::as_array)
            .context("tasks.json must have a tasks array")?;
        ensure!(tasks.len() <= 256, "tasks.json exceeds the 256-task limit");
        let mut definitions = HashMap::new();
        let mut default_build = Vec::new();
        for entry in tasks {
            let Some(label) = entry.get("label").and_then(Value::as_str) else {
                continue;
            };
            definitions
                .entry(label)
                .or_insert_with(Vec::new)
                .push(entry);
            if let Some(group) = entry.get("group")
                && group.get("kind").and_then(Value::as_str) == Some("build")
                && group.get("isDefault").and_then(Value::as_bool) == Some(true)
            {
                default_build.push(label);
            }
        }
        let label = if label == "${defaultBuildTask}" {
            let [label] = default_build.as_slice() else {
                bail!("tasks.json must define a single default build task");
            };
            label
        } else {
            label
        };
        let mut resolver = Resolver {
            workspace,
            definitions,
            indices: HashMap::new(),
            tasks: Vec::new(),
        };
        resolver.resolve(label)?;
        Ok(Self(resolver.tasks))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn environment_values(&self) -> impl Iterator<Item = &String> {
        self.0
            .iter()
            .filter_map(|task| task.command.as_ref())
            .flat_map(|command| command.env.values())
    }
}

struct Resolver<'a> {
    workspace: &'a Path,
    definitions: HashMap<&'a str, Vec<&'a Value>>,
    // None marks an active visit, which detects cycles in the reachable graph.
    indices: HashMap<String, Option<usize>>,
    tasks: Vec<Task>,
}

impl Resolver<'_> {
    fn resolve(&mut self, label: &str) -> Result<usize> {
        if let Some(index) = self.indices.get(label) {
            return index.with_context(|| format!("Task dependency cycle at '{}'", visible(label)));
        }
        let [entry] = self.definitions.get(label).map_or(&[][..], Vec::as_slice) else {
            bail!("A referenced task is missing or has duplicate labels in .vscode/tasks.json");
        };
        let entry = entry.as_object().context("Task must be an object")?;
        self.indices.insert(label.to_owned(), None);
        let task = self
            .task(entry, label)
            .with_context(|| format!("Task '{}'", visible(label)))?;
        let index = self.tasks.len();
        self.tasks.push(task);
        self.indices.insert(label.to_owned(), Some(index));
        Ok(index)
    }

    fn task(&mut self, entry: &Map<String, Value>, label: &str) -> Result<Task> {
        check_fields(
            entry,
            &[
                "label",
                "type",
                "command",
                "args",
                "options",
                "dependsOn",
                "dependsOrder",
                "isBackground",
                "problemMatcher",
                "group",
                "detail",
                "presentation",
                "hide",
            ],
            "task",
        )?;
        ensure!(
            !entry.contains_key("isBackground") || entry["isBackground"].as_bool() == Some(false),
            "Background tasks are unsupported"
        );
        ensure!(
            !entry.contains_key("problemMatcher")
                || entry["problemMatcher"]
                    .as_array()
                    .is_some_and(Vec::is_empty),
            "Problem matchers are unsupported"
        );
        let sequential = match entry.get("dependsOrder") {
            None => false,
            Some(value) => match value.as_str() {
                Some("sequence") => true,
                Some("parallel") => false,
                _ => bail!("dependsOrder must be sequence or parallel"),
            },
        };
        let references = match entry.get("dependsOn") {
            None => Vec::new(),
            Some(Value::String(label)) => vec![label.as_str()],
            Some(Value::Array(entries)) => entries
                .iter()
                .map(|entry| {
                    entry
                        .as_str()
                        .context("dependsOn entries must be task labels")
                })
                .collect::<Result<_>>()?,
            Some(_) => bail!("dependsOn must be a task label or an array of labels"),
        };
        let command = match entry.get("type").and_then(Value::as_str) {
            None if !entry.contains_key("type")
                && !entry.contains_key("command")
                && !references.is_empty() =>
            {
                ensure!(
                    !entry.contains_key("args") && !entry.contains_key("options"),
                    "A dependency-only task cannot specify args or options"
                );
                None
            }
            Some(kind @ ("shell" | "process")) => Some(parse_command(entry, kind, self.workspace)?),
            _ => bail!("Only shell, process, and dependency-only tasks are supported"),
        };
        let dependencies = references
            .into_iter()
            .map(|name| self.resolve(name))
            .collect::<Result<_>>()?;
        Ok(Task {
            label: label.to_owned(),
            command,
            dependencies,
            sequential,
        })
    }
}

fn check_fields(object: &Map<String, Value>, supported: &[&str], location: &str) -> Result<()> {
    for name in object.keys() {
        ensure!(
            supported.contains(&name.as_str()),
            "Unsupported {location} field '{}'",
            visible(name)
        );
    }
    Ok(())
}

fn visible(text: &str) -> String {
    text.chars()
        .filter(|ch| !ch.is_control())
        .take(200)
        .collect()
}

fn parse_command(entry: &Map<String, Value>, kind: &str, workspace: &Path) -> Result<Command> {
    let empty = Map::new();
    let options = entry
        .get("options")
        .map(|value| value.as_object().context("options must be an object"))
        .transpose()?
        .unwrap_or(&empty);
    check_fields(options, &["cwd", "env", "shell"], "task options")?;
    let expand = |text| expand_variables(text, workspace);
    let cwd = options
        .get("cwd")
        .map(|value| {
            let cwd = expand(value.as_str().context("options.cwd must be a string")?)?;
            ensure!(!cwd.is_empty(), "options.cwd must not be empty");
            Ok::<_, anyhow::Error>(workspace.join(cwd))
        })
        .transpose()?
        .unwrap_or_else(|| workspace.to_owned());
    let mut env = BTreeMap::new();
    if let Some(value) = options.get("env") {
        for (key, value) in value.as_object().context("options.env must be an object")? {
            ensure!(
                !key.is_empty() && !key.contains(['=', '\0']),
                "options.env contains an invalid name"
            );
            env.insert(
                key.clone(),
                expand(
                    value
                        .as_str()
                        .context("options.env values must be strings")?,
                )?,
            );
        }
    }
    let command = entry.get("command").context("Task is missing command")?;
    let args = entry
        .get("args")
        .map(|value| value.as_array().context("args must be an array"))
        .transpose()?
        .map_or(&[][..], Vec::as_slice);
    let (executable, args) = if kind == "process" {
        ensure!(
            !options.contains_key("shell"),
            "options.shell requires a shell task"
        );
        let program = expand(
            command
                .as_str()
                .context("Process command must be a string")?,
        )?;
        let program = if Path::new(&program).is_relative() && program.contains('/') {
            cwd.join(program).to_string_lossy().into_owned()
        } else {
            program
        };
        let args = args
            .iter()
            .map(|arg| expand(arg.as_str().context("Process args must be strings")?))
            .collect::<Result<_>>()?;
        (program, args)
    } else {
        let (shell, mut shell_args) = if let Some(options) = options.get("shell") {
            let options = options
                .as_object()
                .context("options.shell must be an object")?;
            check_fields(options, &["executable", "args"], "shell options")?;
            let shell = expand(
                options
                    .get("executable")
                    .and_then(Value::as_str)
                    .context("options.shell.executable must be a string")?,
            )?;
            let args = options
                .get("args")
                .and_then(Value::as_array)
                .context("options.shell.args must be an array ending with -c")?;
            let args: Vec<_> = args
                .iter()
                .map(|arg| expand(arg.as_str().context("Shell options args must be strings")?))
                .collect::<Result<_>>()?;
            ensure!(
                args.last().is_some_and(|arg| arg == "-c"),
                "Only POSIX-compatible shells with args ending in -c are supported"
            );
            (shell, args)
        } else {
            ("/bin/sh".into(), vec!["-c".into()])
        };
        let mut line = if let Some(command) = command.as_str().filter(|_| args.is_empty()) {
            expand(command)?
        } else {
            shell_word(command, workspace)?
        };
        ensure!(!line.trim().is_empty(), "Task command must not be empty");
        for arg in args {
            line.push(' ');
            line.push_str(&shell_word(arg, workspace)?);
        }
        shell_args.push(line);
        (shell, shell_args)
    };
    ensure!(
        !executable.trim().is_empty(),
        "Task executable must not be empty"
    );
    Ok(Command {
        executable,
        args,
        cwd,
        env,
    })
}

fn shell_word(value: &Value, workspace: &Path) -> Result<String> {
    let (text, quoting) = if let Some(text) = value.as_str() {
        (text, None)
    } else {
        let object = value
            .as_object()
            .context("Shell command and args must be strings or quoted values")?;
        check_fields(object, &["value", "quoting"], "quoted value")?;
        (
            object
                .get("value")
                .and_then(Value::as_str)
                .context("Quoted value must have a string value")?,
            Some(
                object
                    .get("quoting")
                    .and_then(Value::as_str)
                    .context("Quoted value must have string quoting")?,
            ),
        )
    };
    let has_substitution = text.contains("${");
    let text = expand_variables(text, workspace)?;
    Ok(match quoting {
        None if !has_substitution && !needs_shell_quotes(&text) => text,
        None | Some("strong") => format!("'{}'", text.replace('\'', "'\\''")),
        Some("weak") => format!("\"{}\"", text.replace('"', "\\\"")),
        Some("escape") if text.is_empty() => "''".into(),
        Some("escape") => text
            .chars()
            .flat_map(|ch| {
                if ch == '\n' {
                    vec!['\'', ch, '\'']
                } else {
                    vec!['\\', ch]
                }
            })
            .collect(),
        _ => bail!("quoting must be strong, weak, or escape"),
    })
}

// VS Code treats unquoted words as shell syntax and quotes words containing
// unquoted whitespace. Explicit quoting also allows variables to be passed
// literally. We quote Flimru-expanded paths and values as data by default.
fn needs_shell_quotes(text: &str) -> bool {
    let mut quote = None;
    let mut escaped = false;
    for ch in text.chars() {
        if std::mem::take(&mut escaped) {
            continue;
        }
        match quote {
            Some(active) if ch == active => quote = None,
            Some('\'') => {}
            _ if ch == '\\' => escaped = true,
            None if matches!(ch, '\'' | '"') => quote = Some(ch),
            None if ch.is_whitespace() => return true,
            _ => {}
        }
    }
    text.is_empty() || quote.is_some() || escaped
}

#[cfg(unix)]
pub struct TaskLaunch<'a> {
    pub tasks: &'a Tasks,
    pub executable: &'a Path,
    pub args: &'a [String],
    pub env: &'a BTreeMap<String, String>,
}

#[cfg(unix)]
impl TaskLaunch<'_> {
    pub fn write(&self) -> Result<tempfile::NamedTempFile> {
        #[derive(Serialize)]
        struct Launch<'a> {
            tasks: &'a Tasks,
            executable: &'a Path,
            args: &'a [String],
            env: &'a BTreeMap<String, String>,
        }
        let mut file = tempfile::NamedTempFile::new()?;
        serde_json::to_writer(
            file.as_file_mut(),
            &Launch {
                tasks: self.tasks,
                executable: self.executable,
                args: self.args,
                env: self.env,
            },
        )
        .context("Could not prepare pre-launch task runner")?;
        Ok(file)
    }
}

#[cfg(unix)]
pub fn run_launch(path: &Path) -> Result<()> {
    use std::{fs::File, io::BufReader, os::unix::process::CommandExt, process::Command};
    #[derive(Deserialize)]
    struct Launch {
        tasks: Tasks,
        executable: PathBuf,
        args: Vec<String>,
        env: BTreeMap<String, String>,
    }
    let launch: Launch = serde_json::from_reader(BufReader::new(File::open(path)?))
        .map_err(|_| anyhow::anyhow!("Could not load the pre-launch task plan"))?;
    let tasks = &launch.tasks.0;
    let mut states: Vec<_> = (0..tasks.len()).map(|_| TaskState::Pending).collect();
    if let Some(root) = tasks.len().checked_sub(1) {
        let mut visited = vec![false; tasks.len()];
        while !advance(root, tasks, &mut states, &mut visited)? {
            visited.fill(false);
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
    }
    let error = Command::new(launch.executable)
        .args(launch.args)
        .envs(launch.env)
        .exec();
    Err(error).context("Could not start Flutter after preLaunchTask")
}

#[cfg(unix)]
enum TaskState {
    Pending,
    Running(std::process::Child),
    Done,
}

#[cfg(unix)]
fn advance(
    index: usize,
    tasks: &[Task],
    states: &mut [TaskState],
    visited: &mut [bool],
) -> Result<bool> {
    use std::process::{Command, Stdio};
    let task = tasks
        .get(index)
        .context("Invalid pre-launch task dependency")?;
    let state = states
        .get_mut(index)
        .context("Invalid pre-launch task state")?;
    if std::mem::replace(&mut visited[index], true) {
        return Ok(matches!(state, TaskState::Done));
    }
    match state {
        TaskState::Done => return Ok(true),
        TaskState::Running(child) => {
            let Some(status) = child.try_wait()? else {
                return Ok(false);
            };
            ensure!(
                status.success(),
                "preLaunchTask '{}' failed ({status})",
                visible(&task.label)
            );
            *state = TaskState::Done;
            return Ok(true);
        }
        TaskState::Pending => {}
    }
    let mut ready = true;
    for &dependency in &task.dependencies {
        ensure!(dependency < index, "Invalid pre-launch task order");
        ready &= advance(dependency, tasks, states, visited)?;
        if task.sequential && !ready {
            return Ok(false);
        }
    }
    if !ready {
        return Ok(false);
    }
    if let Some(command) = &task.command {
        println!("Running task '{}'", visible(&task.label));
        let child = Command::new(&command.executable)
            .args(&command.args)
            .current_dir(&command.cwd)
            .envs(&command.env)
            .stdin(Stdio::null())
            .spawn()
            .with_context(|| format!("Could not start preLaunchTask '{}'", visible(&task.label)))?;
        states[index] = TaskState::Running(child);
        Ok(false)
    } else {
        states[index] = TaskState::Done;
        Ok(true)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn rejects_cycles_and_unsupported_reachable_tasks() {
        let directory = tempfile::tempdir().unwrap();
        let parent = directory.path().join(".vscode");
        std::fs::create_dir(&parent).unwrap();
        std::fs::write(
            parent.join("tasks.json"),
            r#"{"version":"2.0.0","tasks":[
            {"label":"a","dependsOn":"b"},
            {"label":"b","dependsOn":"a"},
            {"label":"watch","type":"shell","command":"echo secret","isBackground":true},
            {"label":"ok","type":"process","command":"/bin/true"}
        ]}"#,
        )
        .unwrap();
        let load = |name| Tasks::load(directory.path(), name);
        assert!(format!("{:#}", load("a").unwrap_err()).contains("dependency cycle"));
        let error = format!("{:#}", load("watch").unwrap_err());
        assert!(error.contains("Background tasks are unsupported"));
        assert!(!error.contains("secret"));
        assert!(load("ok").is_ok());
    }
}
