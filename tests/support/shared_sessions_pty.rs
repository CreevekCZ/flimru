//! Real Flimru TUI, CLI and MCP subprocesses with two fake Flutter devices.

use super::*;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader},
    process::{self, ChildStdin, ChildStdout, Command, Output, Stdio},
    sync::mpsc,
};

fn assert_guidance(text: &str) {
    for expected in [
        ".vscode/launch.json",
        "simple apps",
        "authorized",
        "Gradle",
        "Xcode shared schemes",
        "Dart entry points",
        "scripts",
        "project docs",
        "all verified",
        "flavors",
        "secrets",
        "flimru_targets",
        "flimru_start",
    ] {
        assert!(text.contains(expected), "Missing {expected} in {text}");
    }
}

pub(super) fn flimru() -> Command {
    Command::new(env!("CARGO_BIN_EXE_flimru"))
}

pub(super) fn shell(project: &Path, args: &[&str]) -> Output {
    flimru()
        .current_dir(project)
        .arg("session")
        .args(args)
        .output()
        .unwrap()
}

pub(super) fn succeeded(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

pub(super) fn cli(tui: &mut Terminal, project: &Path, args: &[&str]) -> Value {
    let output = while_draining(tui, || shell(project, args));
    serde_json::from_str(&succeeded(output)).unwrap()
}

pub(super) fn while_draining<T: Send>(tui: &mut Terminal, request: impl FnOnce() -> T + Send) -> T {
    thread::scope(|scope| {
        let worker = scope.spawn(request);
        while !worker.is_finished() {
            tui.read();
            thread::sleep(Duration::from_millis(10));
        }
        worker.join().unwrap()
    })
}

pub(super) fn eventually(tui: &mut Terminal, mut ready: impl FnMut(&mut Terminal) -> bool) {
    let end = Instant::now() + Duration::from_secs(6);
    loop {
        tui.read();
        if ready(tui) {
            break;
        }
        assert!(
            Instant::now() < end,
            "Condition timed out:\n{}",
            tui.screen.screen().contents()
        );
        thread::sleep(Duration::from_millis(20));
    }
}

pub(super) struct Mcp {
    child: process::Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    id: u64,
}

impl Mcp {
    pub(super) fn connect(project: &Path) -> Self {
        Self::version(project, "2025-11-25")
    }

    pub(super) fn version(project: &Path, version: &str) -> Self {
        Self::configured(project, version, true)
    }

    pub(super) fn configured(project: &Path, version: &str, explicit_sdk: bool) -> Self {
        let mut command = flimru();
        command.args(["mcp", "--project"]).arg(project);
        if explicit_sdk {
            command.arg("--flutter").arg(project.join("fake-flutter"));
        }
        let mut child = command
            .arg("--state")
            .arg(project.join("agent-state.json"))
            .env("FAKE_PID", project.join("child.pid"))
            .env("FAKE_LOG", project.join("session.log"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let mut client = Self {
            child,
            input,
            output,
            id: 0,
        };
        let initialize = client.request(
            "initialize",
            json!({
                "protocolVersion": version, "capabilities": {},
                "clientInfo": {"name": "test", "version": "0.1.0"}
            }),
        );
        assert_eq!(initialize["protocolVersion"], version);
        assert_guidance(initialize["instructions"].as_str().unwrap());
        writeln!(
            client.input,
            "{}",
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"})
        )
        .unwrap();
        let list = client.request("tools/list", json!({}));
        let tools = list["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 6);
        for name in ["flimru_targets", "flimru_start"] {
            let tool = tools.iter().find(|t| t["name"] == name).unwrap();
            assert_eq!(
                tool["inputSchema"]["properties"]["worktree"]["type"],
                "string"
            );
            assert!(tool["description"].as_str().unwrap().contains("worktree"));
        }
        assert_guidance(
            tools
                .iter()
                .find(|t| t["name"] == "flimru_targets")
                .unwrap()["description"]
                .as_str()
                .unwrap(),
        );
        assert!(tools.iter().any(|tool| tool["name"] == "flimru_logs"));
        client
    }

    pub(super) fn request(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        writeln!(
            self.input,
            "{}",
            json!({
                "jsonrpc": "2.0", "id": self.id, "method": method, "params": params
            })
        )
        .unwrap();
        let mut line = String::new();
        assert_ne!(self.output.read_line(&mut line).unwrap(), 0);
        let message: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(message["id"], self.id);
        assert_eq!(message["jsonrpc"], "2.0");
        assert!(message["error"].is_null(), "{message}");
        message["result"].clone()
    }

    pub(super) fn tool(&mut self, name: &str, arguments: Value) -> Value {
        self.request("tools/call", json!({"name": name, "arguments": arguments}))
    }

    pub(super) fn call(&mut self, tui: &mut Terminal, name: &str, arguments: Value) -> Value {
        let result = while_draining(tui, || self.tool(name, arguments));
        assert_ne!(result["isError"], true, "{result}");
        assert!(result["structuredContent"].is_object(), "{result}");
        result["structuredContent"].clone()
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Follower {
    process: process::Child,
    lines: mpsc::Receiver<String>,
    reader: Option<thread::JoinHandle<()>>,
}

impl Follower {
    fn start(project: &Path, id: &str) -> Self {
        let mut process = flimru()
            .current_dir(project)
            .args(["session", "logs", id, "--follow"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = process.stdout.take().unwrap();
        let (sender, lines) = mpsc::sync_channel(16);
        let reader = Some(thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if sender.try_send(line).is_err() {
                    break;
                }
            }
        }));
        Self {
            process,
            lines,
            reader,
        }
    }

    fn next(&mut self, tui: &mut Terminal, expected: &str) {
        let lines = &mut self.lines;
        assert_eq!(
            while_draining(tui, move || lines
                .recv_timeout(Duration::from_secs(6))
                .unwrap()),
            expected
        );
    }

    fn wait_for_end(&mut self) {
        let end = Instant::now() + Duration::from_secs(6);
        loop {
            if let Some(status) = self.process.try_wait().unwrap() {
                assert!(status.success());
                break;
            }
            assert!(
                Instant::now() < end,
                "Follow did not exit after the session ended"
            );
            thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Follower {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
        if let Some(reader) = self.reader.take() {
            reader.join().unwrap();
        }
    }
}

#[test]
fn shared_mcp_and_cli_observe_and_control_both_launch_directions() {
    let project = multi_project();
    let workspace = project.path();
    let mut mcp = Mcp::connect(workspace);
    let closed = mcp.tool("flimru_targets", json!({}));
    assert_eq!(
        closed["structuredContent"]["devices"][0]["id"], "alpha",
        "{closed}"
    );
    let mut tui = Terminal::start(workspace, &workspace.join("state.json"));
    tui.until("Alpha");

    let targets = mcp.call(&mut tui, "flimru_targets", json!({}));
    assert_eq!(targets["devices"][0]["id"], "alpha");
    assert_eq!(targets["devices"][1]["id"], "beta");
    assert_eq!(targets["configurations"][0]["name"], "Demo debug");
    tui.send(b"\r");
    tui.until_control("Run");
    tui.send(b"\r");
    tui.until("READY:alpha");

    let subdirectory = workspace.join("lib");
    std::fs::create_dir(&subdirectory).unwrap();
    let sessions = cli(&mut tui, &subdirectory, &["list"]);
    let alpha = sessions["sessions"][0]["id"].as_str().unwrap();
    let alpha_status = mcp.call(&mut tui, "flimru_sessions", json!({"id": alpha}));
    assert_eq!(alpha_status["device"]["id"], "alpha");
    assert!(alpha_status["controls"]["reload"].is_null());
    let alpha_logs = mcp.call(&mut tui, "flimru_logs", json!({"id": alpha}));
    assert_eq!(alpha_logs["text"], "READY:alpha\n");
    let alpha_cursor = alpha_logs["cursor"].as_u64().unwrap();

    let mut follow_alpha = Follower::start(workspace, alpha);
    follow_alpha.next(&mut tui, "READY:alpha");
    tui.send(b"r");
    tui.until("shortcut:alpha:r");
    follow_alpha.next(&mut tui, "shortcut:alpha:r");
    drop(follow_alpha);
    let incremental = mcp.call(
        &mut tui,
        "flimru_logs",
        json!({"id": alpha, "cursor": alpha_cursor}),
    );
    assert_eq!(incremental["text"], "shortcut:alpha:r\n");
    assert_eq!(incremental["state"], "running");

    // Start while the human browses devices. The first run remains owned.
    tui.send(b"\x04");
    tui.until("Devices (2)");
    let beta_run = mcp.call(
        &mut tui,
        "flimru_start",
        json!({"device": "beta", "config": "Demo debug"}),
    );
    let beta = beta_run["id"].as_str().unwrap();
    assert_ne!(beta, alpha);
    tui.until("READY:beta");
    assert_eq!(
        cli(&mut tui, workspace, &["list"])["sessions"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    drop(mcp);

    // An independent agent reconnects and can read the earlier output.
    let mut mcp = Mcp::connect(workspace);
    let mut follow_beta = Follower::start(workspace, beta);
    follow_beta.next(&mut tui, "READY:beta");
    cli(&mut tui, workspace, &["reload", beta]);
    tui.until("shortcut:beta:r");
    follow_beta.next(&mut tui, "shortcut:beta:r");
    let result = mcp.call(
        &mut tui,
        "flimru_control",
        json!({"id": beta, "control": "restart"}),
    );
    assert_eq!(result["message"], "Hot restart requested");
    tui.until("shortcut:beta:R");
    follow_beta.next(&mut tui, "shortcut:beta:R");
    cli(&mut tui, workspace, &["control", beta, "help"]);
    follow_beta.next(&mut tui, "shortcut:beta:h");

    mcp.call(
        &mut tui,
        "flimru_control",
        json!({"id": beta, "control": "stop"}),
    );
    follow_beta.next(&mut tui, "shortcut:beta:q");
    while_draining(&mut tui, || follow_beta.wait_for_end());
    assert_eq!(
        cli(&mut tui, workspace, &["inspect", beta])["state"],
        "ended"
    );
    assert_eq!(
        cli(&mut tui, workspace, &["inspect", alpha])["state"],
        "running"
    );
    tui.send(b"\x02");
    tui.until("READY:alpha");
    tui.send(b"q");
    eventually(&mut tui, |tui| {
        cli(tui, workspace, &["inspect", alpha])["state"] == "ended"
    });
    let retained = succeeded(while_draining(&mut tui, || {
        shell(workspace, &["logs", alpha])
    }));
    assert_eq!(
        retained,
        "READY:alpha\nshortcut:alpha:r\nshortcut:alpha:q\n"
    );
    let routed = std::fs::read_to_string(workspace.join("session.log")).unwrap();
    assert_eq!(
        routed,
        "key:alpha:r\nkey:beta:r\nkey:beta:R\nkey:beta:h\nkey:beta:q\nkey:alpha:q\n"
    );

    let launched = cli(
        &mut tui,
        workspace,
        &["start", "--device", "beta", "--config-index", "1"],
    );
    let new_beta = launched["id"].as_str().unwrap();
    assert_ne!(new_beta, beta);
    tui.until("READY:beta");
    cli(&mut tui, workspace, &["stop", new_beta]);
    eventually(&mut tui, |tui| {
        cli(tui, workspace, &["inspect", new_beta])["state"] == "ended"
    });
    assert_eq!(
        succeeded(while_draining(&mut tui, || shell(
            workspace,
            &["logs", new_beta]
        ))),
        "READY:beta\nshortcut:beta:q\n"
    );
    tui.quit();
    assert_multi_children_reaped(workspace);
    let closed = mcp.tool("flimru_sessions", json!({}));
    assert_eq!(closed["structuredContent"]["sessions"], json!([]));
}

#[test]
fn shared_ownership_is_project_scoped_and_start_errors_are_actionable() {
    let project = multi_project();
    let workspace = project.path();
    let other = multi_project();
    let config = workspace.join(".vscode/launch.json");
    std::fs::write(
        &config,
        r#"{"configurations":[
        {"name":"Demo debug"}, {"name":"Demo debug"},
        {"name":"Blocked","preLaunchTask":"unsupported"},
        {"name":"Release","flutterMode":"release"}
    ]}"#,
    )
    .unwrap();
    let mut primary = Terminal::start(workspace, &workspace.join("primary-state.json"));
    primary.until("Alpha");
    let mut secondary = Terminal::start(workspace, &workspace.join("secondary-state.json"));
    secondary.until("Another Flimru window");
    assert_eq!(
        cli(&mut primary, workspace, &["list"])["sessions"],
        json!([])
    );
    let wrong_project = shell(other.path(), &["list"]);
    assert_eq!(
        serde_json::from_str::<Value>(&succeeded(wrong_project)).unwrap()["sessions"],
        json!([])
    );

    for (device, config, expected) in [
        ("alpha", "Demo debug", "ambiguous"),
        ("alpha", "Blocked", "preLaunchTask"),
        ("missing", "Release", "Unknown device ID"),
    ] {
        let output = while_draining(&mut primary, || {
            shell(
                workspace,
                &["start", "--device", device, "--config", config],
            )
        });
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(expected),
            "{output:?}"
        );
    }
    let run = cli(
        &mut primary,
        workspace,
        &["start", "--device", "alpha", "--config", "Release"],
    );
    let id = run["id"].as_str().unwrap();
    primary.until("READY:alpha");
    assert!(
        run["controls"]["reload"]
            .as_str()
            .unwrap()
            .contains("release")
    );
    let reload = while_draining(&mut primary, || shell(workspace, &["reload", id]));
    assert!(!reload.status.success());
    assert!(String::from_utf8_lossy(&reload.stderr).contains("release"));
    assert!(!workspace.join("session.log").exists());

    primary.quit();
    let closed = shell(workspace, &["list"]);
    assert_eq!(
        serde_json::from_str::<Value>(&succeeded(closed)).unwrap()["sessions"],
        json!([])
    );
    assert!(!secondary.child.wait().unwrap().success());
    let mut reopened = Terminal::start(workspace, &workspace.join("reopened-state.json"));
    reopened.until("Alpha");
    let stale = while_draining(&mut reopened, || shell(workspace, &["stop", id]));
    assert!(!stale.status.success());
    assert!(String::from_utf8_lossy(&stale.stderr).contains("earlier or different"));
    reopened.quit();
}

pub(super) fn git_worktree_fixture(cwd: &Path, args: &[&str]) {
    succeeded(
        Command::new("git")
            .current_dir(cwd)
            .args([
                "-c",
                "user.name=Flimru test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap(),
    );
}

pub(super) fn initialize_git_fixture(origin: &Path) {
    git_worktree_fixture(origin, &["init", "-q", "-b", "main"]);
    git_worktree_fixture(origin, &["add", "."]);
    git_worktree_fixture(origin, &["commit", "-qm", "fixture"]);
}

pub(super) fn link_worktree_fixture(origin: &Path, sibling: &Path) {
    git_worktree_fixture(
        origin,
        &[
            "worktree",
            "add",
            "-qb",
            "feature/sibling",
            sibling.to_str().unwrap(),
        ],
    );
}

pub(super) fn initialize_worktree_fixture(origin: &Path, sibling: &Path) {
    initialize_git_fixture(origin);
    link_worktree_fixture(origin, sibling);
}

fn open_worktree_launch(tui: &mut Terminal) {
    tui.until_control("Worktree");
    tui.send(b"\r");
    tui.until("Run in worktree");
    tui.until("feature/sibling");
    tui.until("[Run]");
}

fn cancel_worktree_launch(tui: &mut Terminal) {
    tui.send(b"\x1b");
    eventually(tui, |tui| {
        let screen = tui.screen.screen().contents();
        screen.contains("Configs") && !screen.contains("Run in worktree")
    });
}

#[test]
fn worktree_picker_launches_each_checkout_and_keeps_the_original_run() {
    let project = multi_project();
    let origin = project.path();
    let sibling_parent = tempfile::tempdir().unwrap();
    let sibling = sibling_parent.path().join("sibling-checkout");
    std::fs::write(
        origin.join(".vscode/launch.json"),
        r#"{"configurations":[
          {"name":"Origin decoy"},
          {"name":"Demo debug","toolArgs":["--flavor","staging","--dart-define=CHECKOUT=origin"]}
        ]}"#,
    )
    .unwrap();
    let tool = origin.join("fake-flutter");
    let script = std::fs::read_to_string(&tool)
        .unwrap()
        .replace(
            "while [ \"$#\" -gt 0 ]; do",
            r#"for argument in "$@"; do
  case "$argument" in --dart-define=CHECKOUT=*) checkout_option=$argument;; esac
done
while [ "$#" -gt 0 ]; do"#,
        )
        .replace(
            "stty raw -echo",
            r#"stty raw -echo
printf 'CHECKOUT:%s\r\n' "${PWD##*/}"
printf 'OPTION:%s\r\n' "$checkout_option"
printf 'PTY:%s\r\n' "$(stty size)""#,
        );
    std::fs::write(&tool, script).unwrap();
    initialize_worktree_fixture(origin, &sibling);
    std::fs::write(
        sibling.join(".vscode/launch.json"),
        r#"{"configurations":[
          {"name":"Demo debug","args":["--flavor=staging","--dart-define=CHECKOUT=sibling"]},
          {"name":"Sibling decoy"}
        ]}"#,
    )
    .unwrap();

    let mut tui = Terminal::start(origin, &origin.join("state.json"));
    tui.until("Devices (2)");
    tui.until("Alpha");
    tui.send(b"\r");
    tui.until("Origin decoy");
    tui.until("Demo debug");
    tui.send(b"\x1b[B");
    open_worktree_launch(&mut tui);
    assert!(
        cli(&mut tui, origin, &["list"])["sessions"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    cancel_worktree_launch(&mut tui);
    assert!(!origin.join("child.pid.alpha").exists());
    assert!(
        cli(&mut tui, origin, &["list"])["sessions"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    // Cancel returns to the selected configuration. The current checkout is the default.
    open_worktree_launch(&mut tui);
    tui.send(b"\r");
    tui.until("READY:alpha");
    tui.until("OPTION:--dart-define=CHECKOUT=origin");
    tui.until("PTY:23 109");
    tui.until("1● Alpha · staging");

    tui.send(b"\x0e");
    tui.until("Devices (2)");
    tui.send(b"\x1b[H\r");
    tui.until("Origin decoy");
    tui.until("Demo debug");
    tui.send(b"\x1b[H\x1b[B");
    open_worktree_launch(&mut tui);
    tui.send(b"\x1b[B\r");
    tui.until("is in use by main in this window");
    assert_eq!(
        cli(&mut tui, origin, &["list"])["sessions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    cancel_worktree_launch(&mut tui);

    tui.send(b"\x1b");
    tui.until("Devices (2)");
    tui.send(b"\x1b[H\x1b[B\r");
    tui.until("Origin decoy");
    tui.until("Demo debug");
    tui.send(b"\x1b[H\x1b[B");
    open_worktree_launch(&mut tui);
    tui.send(b"\x1b[B\r");
    tui.until("CHECKOUT:sibling-checkout");
    tui.until("OPTION:--dart-define=CHECKOUT=sibling");
    tui.until("READY:beta");
    tui.until("PTY:23 109");
    tui.until("2● Beta · staging");
    let (tabs, console_title) = {
        let mut rows = tui.screen.screen().rows(0, 112).skip(2);
        (rows.next().unwrap(), rows.next().unwrap())
    };
    assert!(tabs.contains("1● Alpha · staging") && tabs.contains("2● Beta · staging"));
    assert!(!tabs.contains("main") && !tabs.contains("feature/sibling"));
    assert!(console_title.starts_with("┌ feature/sibling · Demo debug · Beta "));

    let sessions = cli(&mut tui, origin, &["list"]);
    let runs = sessions["sessions"].as_array().unwrap();
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[0]["worktree_label"], "main");
    assert_eq!(runs[1]["worktree_label"], "feature/sibling");
    assert_eq!(
        runs[1]["launch_directory"],
        sibling.canonicalize().unwrap().to_str().unwrap()
    );
    let original_id = runs[0]["id"].as_str().unwrap();
    cli(&mut tui, origin, &["reload", original_id]);
    tui.click_text("1● Alpha · staging");
    tui.until("shortcut:alpha:r");
    let logs = while_draining(&mut tui, || shell(origin, &["logs", original_id]));
    assert!(succeeded(logs).contains("shortcut:alpha:r"));
    let targets = cli(&mut tui, origin, &["targets"]);
    assert_eq!(targets["configurations"][0]["name"], "Origin decoy");
    let launched = cli(
        &mut tui,
        origin,
        &["start", "--device", "alpha", "--config", "Origin decoy"],
    );
    let launched_id = launched["id"].as_str().unwrap();
    assert_eq!(
        cli(&mut tui, origin, &["inspect", launched_id])["worktree_label"],
        "main"
    );
    tui.quit();
}

#[test]
fn worktree_launch_rejects_mismatched_destination_configs_without_spawning() {
    for (destination, expected_error) in [
        (
            r#"{"name":"Another config","args":["--flavor=staging"]}"#,
            "not found",
        ),
        (
            r#"{"name":"Demo debug","args":["--flavor=production"]}"#,
            "different Flutter flavor",
        ),
        (
            r#"{"name":"Demo debug","args":["--flavor=staging"]},{"name":"Demo debug"}"#,
            "ambiguous in this worktree",
        ),
    ] {
        let project = multi_project();
        let origin = project.path();
        let sibling_parent = tempfile::tempdir().unwrap();
        let sibling = sibling_parent.path().join("sibling-checkout");
        std::fs::write(
            origin.join(".vscode/launch.json"),
            r#"{"configurations":[{"name":"Demo debug","args":["--flavor=staging"]}]}"#,
        )
        .unwrap();
        initialize_worktree_fixture(origin, &sibling);
        std::fs::write(
            sibling.join(".vscode/launch.json"),
            format!(r#"{{"configurations":[{destination}]}}"#),
        )
        .unwrap();

        let mut tui = Terminal::start(origin, &origin.join("state.json"));
        tui.until("Devices (2)");
        tui.until("Alpha");
        tui.send(b"\r");
        tui.until("Demo debug");
        open_worktree_launch(&mut tui);
        tui.send(b"\x1b[B\r");
        tui.until(expected_error);
        assert!(tui.screen.screen().contents().contains("Run in worktree"));
        assert!(
            cli(&mut tui, origin, &["list"])["sessions"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert!(!origin.join("child.pid.alpha").exists());

        cancel_worktree_launch(&mut tui);
        open_worktree_launch(&mut tui);
        tui.send(b"\r");
        tui.until("READY:alpha");
        tui.until("1● Alpha · staging");
        tui.quit();
    }
}

#[test]
fn worktree_picker_refuses_to_launch_a_replacement_repository() {
    let project = multi_project();
    let origin = project.path();
    let sibling_parent = tempfile::tempdir().unwrap();
    let sibling = sibling_parent.path().join("sibling-checkout");
    initialize_worktree_fixture(origin, &sibling);
    let mut tui = Terminal::start(origin, &origin.join("state.json"));
    tui.until("Devices (2)");
    tui.until("Alpha");
    tui.send(b"\r");
    tui.until("Demo debug");
    open_worktree_launch(&mut tui);

    git_worktree_fixture(
        origin,
        &["worktree", "remove", "--force", sibling.to_str().unwrap()],
    );
    std::fs::create_dir_all(sibling.join(".vscode")).unwrap();
    std::fs::copy(
        origin.join(".vscode/launch.json"),
        sibling.join(".vscode/launch.json"),
    )
    .unwrap();
    git_worktree_fixture(&sibling, &["init", "-q", "-b", "unrelated"]);
    git_worktree_fixture(&sibling, &["add", "."]);
    git_worktree_fixture(&sibling, &["commit", "-qm", "replacement repository"]);

    tui.send(b"\x1b[B\r");
    tui.until("no longer belongs to this repository");
    assert!(tui.screen.screen().contents().contains("Run in worktree"));
    let sessions = cli(&mut tui, origin, &["list"]);
    assert!(sessions["sessions"].as_array().unwrap().is_empty());
    assert!(!origin.join("child.pid.alpha").exists());
    cancel_worktree_launch(&mut tui);
    tui.quit();
}

#[test]
fn worktree_launch_rejects_replaced_branch_and_runs_it_after_refresh() {
    for replacement in ["feature/replacement", "feature/sibling"] {
        check_worktree_replacement(replacement);
    }
}

fn check_worktree_replacement(replacement: &str) {
    let project = multi_project();
    let origin = project.path();
    let sibling_parent = tempfile::tempdir().unwrap();
    let sibling = sibling_parent.path().join("sibling-checkout");
    initialize_worktree_fixture(origin, &sibling);
    let mut tui = Terminal::start(origin, &origin.join("state.json"));
    tui.until("Devices (2)");
    tui.until("Alpha");
    tui.send(b"\r");
    tui.until("Demo debug");
    open_worktree_launch(&mut tui);

    git_worktree_fixture(
        origin,
        &["worktree", "remove", "--force", sibling.to_str().unwrap()],
    );
    let path = sibling.to_str().unwrap();
    if replacement == "feature/sibling" {
        git_worktree_fixture(origin, &["worktree", "add", "-q", path, replacement]);
    } else {
        git_worktree_fixture(origin, &["worktree", "add", "-qb", replacement, path]);
    }

    // Both changes keep the same path. Reusing the branch also keeps the same
    // visible row, so the listing identity must detect checkout replacement.
    tui.send(b"\x1b[B\r");
    tui.until("Worktree changed since it was listed");
    assert!(tui.screen.screen().contents().contains("Run in worktree"));
    assert!(
        cli(&mut tui, origin, &["list"])["sessions"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(!origin.join("child.pid.alpha").exists());

    tui.send(b"r");
    eventually(&mut tui, |tui| {
        let screen = tui.screen.screen().contents();
        screen.contains(replacement)
            && screen.contains("[Run]")
            && !screen.contains("Worktree changed since it was listed")
    });
    tui.send(b"\x1b[H\x1b[B\r");
    tui.until("READY:alpha");
    tui.until(&format!("{replacement} · Demo debug · Alpha"));
    let sessions = cli(&mut tui, origin, &["list"]);
    let runs = sessions["sessions"].as_array().unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0]["worktree_label"], replacement);
    assert_eq!(
        runs[0]["launch_directory"],
        sibling.canonicalize().unwrap().to_str().unwrap()
    );
    tui.quit();
}

#[test]
fn worktree_launch_rejects_a_workspace_that_became_a_nested_checkout() {
    let project = multi_project();
    let root = project.path();
    let sibling_parent = tempfile::tempdir().unwrap();
    let sibling = sibling_parent.path().join("sibling-checkout");
    let relative = "apps/example";
    let workspace = root.join(relative);
    std::fs::create_dir_all(&workspace).unwrap();
    for file in [".vscode", "fake-flutter"] {
        std::fs::rename(root.join(file), workspace.join(file)).unwrap();
    }
    initialize_worktree_fixture(root, &sibling);
    let mut tui = Terminal::start(&workspace, &workspace.join("state.json"));
    tui.until("Alpha");
    tui.send(b"\r");
    tui.until("Demo debug");
    open_worktree_launch(&mut tui);
    git_worktree_fixture(&sibling.join(relative), &["init", "-q", "-b", "nested"]);
    tui.send(b"\x1b[B\r");
    tui.until("Worktree changed since it was listed");
    assert!(!workspace.join("child.pid.alpha").exists());
    assert_eq!(cli(&mut tui, &workspace, &["list"])["sessions"], json!([]));
    tui.quit();
}

pub(super) fn fallback_project() -> TempDir {
    let dir = multi_project();
    let root = dir.path();
    std::fs::remove_file(root.join(".vscode/launch.json")).unwrap();
    std::fs::remove_dir(root.join(".vscode")).unwrap();
    std::fs::create_dir(root.join("lib")).unwrap();
    std::fs::write(root.join("lib/main.dart"), "void main() {}").unwrap();
    std::fs::write(root.join("lib/dev.dart"), "void main() {}").unwrap();
    std::fs::write(
        root.join("pubspec.yaml"),
        "name: fixture\ndependencies:\n  flutter: {sdk: flutter}\n",
    )
    .unwrap();
    // Even a plain invocation from lib/ must use only this fake checkout SDK.
    let bin = root.join(".fvm/flutter_sdk/bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(root.join(".fvmrc"), "{}").unwrap();
    std::os::unix::fs::symlink(root.join("fake-flutter"), bin.join("flutter")).unwrap();
    let tool = root.join("fake-flutter");
    let script = std::fs::read_to_string(&tool)
        .unwrap()
        .replace(
            "while [ \"$#\" -gt 0 ]; do",
            r#"printf '%s\n' "$*" >> launches
printf '%s\n' "$PPID" > owner.pid
while [ "$#" -gt 0 ]; do"#,
        )
        .replace(
            "printf 'READY:%s",
            r#"printf '\033[38;2;12;200;99mRETAINED\033[0m\r\n'
printf 'READY:%s"#,
        )
        .replace(
            "  [ \"$key\" = q ]",
            r#"  if [ "$key" = z ]; then printf 'SIZE:%s\r\n' "$(stty size)"; fi
  [ "$key" = q ]"#,
        )
        .replace(
            "IFS= read -rsn1 key || continue",
            "IFS= read -rsn1 -t 45 key || exit 1",
        );
    std::fs::write(tool, script).unwrap();
    dir
}

fn prepare_builtin_batch(tui: &mut Terminal) {
    tui.until("Alpha");
    tui.send(b" \x1b[B ");
    tui.until("Multi 2/8");
    tui.send(b"\r");
    tui.until("Debug");
    tui.until_control("Run");
}

fn check_single_catalog_is_available(tui: &mut Terminal) {
    eventually(tui, |tui| {
        let open = tui.screen.screen().contents().contains("[Use worktree]");
        if !open {
            tui.send(b"w");
        }
        open
    });
    tui.send(b"\x1b");
    eventually(tui, |tui| {
        !tui.screen.screen().contents().contains("[Use worktree]")
    });
}

#[test]
fn worktree_single_device_file_launches_directly_from_main() {
    let project = multi_project();
    let root = project.path();
    initialize_git_fixture(root);
    let mut tui = Terminal::start(root, &root.join("state.json"));
    tui.until("Alpha");
    tui.send(b"\r");
    tui.until("Demo debug");
    tui.until_control("Run");
    tui.click_control("Run");
    tui.until("READY:alpha");
    let sessions = cli(&mut tui, root, &["list"]);
    assert_eq!(sessions["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(sessions["sessions"][0]["worktree_label"], "main");
    assert_eq!(sessions["sessions"][0]["configuration"], "Demo debug");
    tui.quit();
}

#[test]
fn worktree_batch_launches_directly_outside_git_and_from_a_single_checkout() {
    for in_git in [false, true] {
        let project = fallback_project();
        let root = project.path();
        if in_git {
            initialize_git_fixture(root);
        }
        let mut tui = Terminal::start_with_options(root, &root.join("state.json"), true);
        prepare_builtin_batch(&mut tui);
        if in_git {
            // The manual catalog remains accessible even when there is no
            // destination choice in the regular launch flow.
            check_single_catalog_is_available(&mut tui);
        }
        tui.send(b"\r");
        tui.until("READY:alpha");
        tui.until("2● Beta · Debug");
        let sessions = cli(&mut tui, root, &["list"]);
        let runs = sessions["sessions"].as_array().unwrap();
        assert_eq!(runs.len(), 2);
        let expected = if in_git { json!("main") } else { Value::Null };
        for (run, device) in runs.iter().zip(["alpha", "beta"]) {
            assert_eq!(run["device"]["id"], device);
            assert_eq!(run["worktree_label"], expected);
            assert_eq!(
                run["launch_directory"],
                root.canonicalize().unwrap().to_str().unwrap()
            );
        }
        let launches = std::fs::read_to_string(root.join("launches")).unwrap();
        assert_eq!(launches.lines().count(), 2, "{launches}");
        assert_eq!(
            launches.matches("--debug --target lib/main.dart").count(),
            2
        );
        tui.quit();
    }
}

#[test]
fn worktree_added_after_startup_requires_a_destination_for_the_whole_batch() {
    let project = fallback_project();
    let origin = project.path();
    let sibling_parent = tempfile::tempdir().unwrap();
    let sibling = sibling_parent.path().join("sibling");
    initialize_git_fixture(origin);
    let mut tui = Terminal::start_with_options(origin, &origin.join("state.json"), true);
    prepare_builtin_batch(&mut tui);
    check_single_catalog_is_available(&mut tui);
    link_worktree_fixture(origin, &sibling);
    tui.send(b"\r");
    tui.until("Run in worktree");
    tui.until("feature/sibling");
    assert!(!origin.join("launches").exists());
    assert!(!sibling.join("launches").exists());
    tui.send(b"\x1b[B\r");
    tui.until("READY:alpha");
    tui.until("2● Beta · Debug");
    let sessions = cli(&mut tui, origin, &["list"]);
    let runs = sessions["sessions"].as_array().unwrap();
    assert_eq!(runs.len(), 2);
    for run in runs {
        assert_eq!(run["worktree_label"], "feature/sibling");
        assert_eq!(
            run["launch_directory"],
            sibling.canonicalize().unwrap().to_str().unwrap()
        );
    }
    assert!(!origin.join("launches").exists());
    assert_eq!(
        std::fs::read_to_string(sibling.join("launches"))
            .unwrap()
            .lines()
            .count(),
        2
    );
    tui.quit();
}

#[test]
fn worktree_discovery_failure_does_not_launch_directly() {
    let project = fallback_project();
    let root = project.path();
    let mut tui = Terminal::start(root, &root.join("state.json"));
    tui.until("Alpha");
    tui.send(b"\r");
    tui.until_control("Run");
    std::fs::write(root.join(".git"), "gitdir: missing\n").unwrap();
    tui.send(b"\r");
    tui.until("Run in worktree");
    tui.until("Git rev-parse --show-toplevel failed");
    assert!(!root.join("launches").exists());
    assert!(!root.join("child.pid.alpha").exists());
    tui.quit();
}

#[test]
fn worktree_one_off_batch_runs_on_the_active_checkout() {
    let project = fallback_project();
    let root = project.path();
    initialize_git_fixture(root);
    let mut tui = Terminal::start_with_options(root, &root.join("state.json"), true);
    prepare_builtin_batch(&mut tui);
    check_single_catalog_is_available(&mut tui);
    tui.send(b"o");
    tui.until("Custom run · one time");
    tui.send(b"\x15\x1b[200~lib/dev.dart\x1b[201~\t\tdev");
    tui.until("Flavor  dev");
    tui.send(b"\r");
    tui.until("READY:alpha");
    tui.until("2● Beta · dev");
    let launches = std::fs::read_to_string(root.join("launches")).unwrap();
    assert_eq!(launches.lines().count(), 2, "{launches}");
    assert_eq!(
        launches
            .matches("--debug --target lib/dev.dart --flavor dev")
            .count(),
        2
    );
    assert!(!root.join(".vscode").exists());
    tui.quit();
}

#[test]
fn worktree_custom_run_rechecks_the_entry_in_the_selected_checkout() {
    let project = fallback_project();
    let root = project.path();
    let parent = tempfile::tempdir().unwrap();
    let sibling = parent.path().join("sibling");
    initialize_worktree_fixture(root, &sibling);
    write_verified_file(&sibling);
    let mut tui = Terminal::start(root, &root.join("state.json"));
    tui.until("Alpha");
    tui.send(b"\r");
    tui.until_control("Worktree");
    tui.send(b"o");
    tui.until("Custom run · one time");
    tui.send(b"\x15\x1b[200~lib/dev.dart\x1b[201~\t\tstaging\r");
    tui.until("Run in worktree");
    tui.until("feature/sibling");
    let entry = sibling.join("lib/dev.dart");
    std::fs::remove_file(&entry).unwrap();
    tui.send(b"\x1b[B\r");
    tui.until("Choose an existing workspace-relative");
    assert!(!root.join("launches").exists() && !sibling.join("launches").exists());
    std::fs::write(&entry, "void main() {}\n").unwrap();
    tui.send(b"\r");
    tui.until("READY:alpha");
    assert!(!root.join("launches").exists());
    let launches = std::fs::read_to_string(sibling.join("launches")).unwrap();
    assert_eq!(launches.lines().count(), 1);
    assert!(
        launches.contains("--target lib/dev.dart --flavor staging"),
        "{launches}"
    );
    assert_eq!(
        cli(&mut tui, root, &["list"])["sessions"][0]["workspace"],
        json!(sibling.canonicalize().unwrap())
    );
    tui.quit();
}

pub(super) fn result_value(result: &Value, structured: bool) -> Value {
    assert_ne!(result["isError"], true, "{result}");
    assert_eq!(result["content"][0]["type"], "text");
    let text: Value = serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
    if structured {
        assert_eq!(text, result["structuredContent"]);
    } else {
        assert!(result.get("structuredContent").is_none());
    }
    text
}

pub(super) fn fixture_cli(project: &Path, args: &[&str]) -> Output {
    flimru()
        .current_dir(project.join("lib"))
        .arg("session")
        .arg("--state")
        .arg(project.join("agent-state.json"))
        .env("FAKE_PID", project.join("child.pid"))
        .env("FAKE_LOG", project.join("session.log"))
        .args(args)
        .output()
        .unwrap()
}

pub(super) fn no_view(project: &Path, args: &[&str]) -> Value {
    serde_json::from_str(&succeeded(fixture_cli(project, args))).unwrap()
}

pub(super) fn write_verified_file(root: &Path) {
    std::fs::create_dir_all(root.join(".vscode")).unwrap();
    std::fs::write(root.join(".vscode/launch.json"),
        r#"{"configurations":[{"name":"Real dev","type":"dart","request":"launch","program":"lib/dev.dart","toolArgs":["--flavor","dev"]}]}"#).unwrap();
}

#[test]
fn closed_mcp_guidance_reaches_text_and_structured_clients_then_disappears_on_refresh() {
    for version in ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"] {
        let project = fallback_project();
        let root = project.path();
        let structured = matches!(version, "2025-11-25" | "2025-06-18");
        let mut mcp = Mcp::version(root, version);
        for tool in ["flimru_sessions", "flimru_targets"] {
            let value = result_value(&mcp.tool(tool, json!({})), structured);
            assert_eq!(value["launch_file"]["status"], "missing");
            assert_guidance(value["guidance"].as_str().unwrap());
            if tool == "flimru_sessions" {
                assert_eq!(value["sessions"], json!([]));
            } else {
                assert_eq!(value["configuration_source"], "builtin");
                assert!(value.get("worktree").is_none());
                assert_eq!(value["worktrees"], json!([]));
                for (i, name) in ["Debug", "Profile", "Release"].iter().enumerate() {
                    assert_eq!(value["configurations"][i]["name"], *name);
                    assert_eq!(value["configurations"][i]["index"], i + 1);
                }
            }
        }
        assert!(!root.join(".vscode").exists());
        assert!(!root.join("agent-state.json").exists());
        write_verified_file(root);
        for tool in ["flimru_targets", "flimru_sessions"] {
            let value = result_value(&mcp.tool(tool, json!({})), structured);
            assert_eq!(value["launch_file"]["status"], "present");
            assert!(value.get("guidance").is_none());
            if tool == "flimru_targets" {
                assert_eq!(value["configuration_source"], "launch_file");
                assert_eq!(value["configurations"].as_array().unwrap().len(), 1);
                assert_eq!(value["configurations"][0]["name"], "Real dev");
            }
        }
        std::fs::write(root.join(".vscode/launch.json"), "{broken").unwrap();
        let broken = mcp.tool("flimru_targets", json!({}));
        assert_eq!(broken["isError"], true);
        assert!(
            broken["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("invalid JSONC")
        );
        assert!(!root.join("launches").exists());
    }
}

#[test]
fn picker_refuses_a_broken_new_file_then_runs_the_verified_catalog() {
    let project = fallback_project();
    let root = project.path();
    let mut tui = Terminal::start(root, &root.join("ui-state.json"));
    tui.until("Alpha");
    tui.send(b"\r");
    tui.until("3 ready / 0 blocked");
    tui.until("Release");
    std::fs::create_dir(root.join(".vscode")).unwrap();
    std::fs::write(root.join(".vscode/launch.json"), "{incomplete").unwrap();
    // Try the selected Debug row before the watcher's debounce expires.
    tui.send(b"\r");
    tui.until("Config error");
    assert!(!root.join("launches").exists());
    write_verified_file(root);
    tui.until("Real dev");
    tui.until("1 ready / 0 blocked");
    tui.send(b"\x1b[H");
    tui.until_control("Run");
    tui.send(b"\r");
    tui.until("READY:alpha");
    let launches = std::fs::read_to_string(root.join("launches")).unwrap();
    assert_eq!(launches.lines().count(), 1);
    assert!(
        launches.contains("lib/dev.dart") && launches.contains("--flavor dev"),
        "{launches}"
    );
    tui.quit();
}

#[test]
fn agent_first_reattaches_colored_console_with_same_process_after_hangup_and_detach() {
    let project = fallback_project();
    let root = project.path();
    let lib = root.join("lib");
    let mut mcp = Mcp::connect(root);
    let started = result_value(
        &mcp.tool("flimru_start", json!({"device":"alpha","config_index":1})),
        true,
    );
    let id = started["id"].as_str().unwrap();
    assert_eq!(started["configuration"], "Debug");
    drop(mcp);
    let mut tui = Terminal::plain(&lib);
    tui.until("READY:alpha");
    tui.until_color("RETAINED", vt100::Color::Rgb(12, 200, 99));
    let pid = std::fs::read_to_string(root.join("child.pid.alpha")).unwrap();
    let check = || {
        assert_eq!(
            std::fs::read_to_string(root.join("child.pid.alpha")).unwrap(),
            pid
        );
        let launches = std::fs::read_to_string(root.join("launches")).unwrap();
        assert_eq!(launches.lines().count(), 1);
        assert!(launches.starts_with(
            "run --device-id alpha --debug --target lib/main.dart --vmservice-out-file="
        ));
        assert_eq!(no_view(root, &["list"])["sessions"][0]["id"], id);
    };
    check();
    tui.send(b"r");
    tui.until("shortcut:alpha:r");
    tui.hang_up();
    tui.wait_for_exit(Instant::now() + Duration::from_secs(2));
    check();
    assert_eq!(
        no_view(root, &["restart", id])["message"],
        "Hot restart requested"
    );
    write_verified_file(root);
    let mut mcp = Mcp::connect(root);
    let updated = result_value(&mcp.tool("flimru_targets", json!({})), true);
    assert_eq!(updated["configurations"][0]["name"], "Real dev");
    assert!(updated.get("guidance").is_none());
    std::fs::write(root.join(".vscode/launch.json"), "{invalid").unwrap();
    assert_eq!(mcp.tool("flimru_targets", json!({}))["isError"], true);
    assert_eq!(
        mcp.tool("flimru_start", json!({"device":"beta","config_index":1}))["isError"],
        true
    );
    let mut attached = Terminal::plain(root);
    attached.until("shortcut:alpha:R");
    attached.until_color("RETAINED", vt100::Color::Rgb(12, 200, 99));
    attached
        .master
        .resize(PtySize {
            rows: 24,
            cols: 90,
            pixel_width: 0,
            pixel_height: 0,
        })
        .unwrap();
    attached.screen.screen_mut().set_size(24, 90);
    attached.until("shortcut:alpha:r");
    eventually(&mut attached, |t| {
        if t.screen.screen().contents().contains("SIZE:15 87") {
            true
        } else {
            t.send(b"z");
            false
        }
    });
    attached.send(b"\x14");
    attached.wait_for_exit(Instant::now() + Duration::from_secs(3));
    check();
    let mut again = Terminal::plain(root);
    again.until("shortcut:alpha:R");
    let response = mcp.call(
        &mut again,
        "flimru_control",
        json!({"id":id,"control":"stop"}),
    );
    assert_eq!(response["message"], "Stop requested");
    eventually(&mut again, |t| {
        cli(t, root, &["inspect", id])["state"] == "ended"
    });
    assert!(succeeded(shell(root, &["logs", id])).contains("shortcut:alpha:q"));
    check();
    again.quit();
    assert_eq!(no_view(root, &["list"])["sessions"], json!([]));
}

#[test]
fn concurrent_cli_starts_use_one_owner_and_keep_other_devices_independent() {
    let project = fallback_project();
    let root = project.path();
    let targets = no_view(root, &["targets"]);
    assert_eq!(targets["configurations"][0]["name"], "Debug");
    let starts = thread::scope(|scope| {
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(4));
        let jobs: Vec<_> = (0..4)
            .map(|_| {
                let ready = barrier.clone();
                scope.spawn(move || {
                    ready.wait();
                    fixture_cli(root, &["start", "--device", "alpha"])
                })
            })
            .collect();
        jobs.into_iter()
            .map(|j| j.join().unwrap())
            .collect::<Vec<_>>()
    });
    let mut tui = Terminal::plain(root);
    tui.until("READY:alpha");
    assert_eq!(
        starts.iter().filter(|s| s.status.success()).count(),
        1,
        "{starts:?}"
    );
    for result in starts.iter().filter(|s| !s.status.success()) {
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("Already running"),
            "{result:?}"
        );
    }
    let first = cli(&mut tui, root, &["list"])["sessions"][0].clone();
    std::fs::copy(root.join("fake-flutter"), root.join("other-sdk")).unwrap();
    for extra in [["--launch", "absent.json"], ["--flutter", "./other-sdk"]] {
        let rejected = shell(
            root,
            &[
                extra[0],
                extra[1],
                "start",
                "--device",
                "beta",
                "--config-index",
                "1",
            ],
        );
        assert!(!rejected.status.success(), "{rejected:?}");
        assert!(
            String::from_utf8_lossy(&rejected.stderr).contains("requested"),
            "{rejected:?}"
        );
    }
    let mut mcp = Mcp::connect(root);
    for args in [
        json!({"device":"alpha","entry":"./lib/main.dart","mode":"debug"}),
        json!({"device":"beta","config":"Profile","mode":"release"}),
        json!({"device":"beta","flavor":"--verbose"}),
        json!({"device":"beta","entry":"../main.dart"}),
        json!({"device":"beta","config_index":0}),
        json!({"device":"beta","args":["run"]}),
    ] {
        assert_eq!(mcp.tool("flimru_start", args)["isError"], true);
    }
    let second = mcp.call(
        &mut tui,
        "flimru_start",
        json!({"device":"beta","entry":"lib/dev.dart","mode":"profile","flavor":"dev"}),
    );
    tui.until("READY:beta");
    assert_eq!(
        first["id"].as_str().unwrap().split('-').next(),
        second["id"].as_str().unwrap().split('-').next()
    );
    tui.send(b"\x02");
    tui.until("READY:alpha");
    tui.send(b"\x14");
    tui.wait_for_exit(Instant::now() + Duration::from_secs(2));
    let mut reattached = Terminal::plain(&root.join("lib"));
    reattached.until("READY:alpha");
    reattached.send(b"\x06");
    reattached.until("READY:beta");
    let launches = std::fs::read_to_string(root.join("launches")).unwrap();
    assert_eq!(launches.lines().count(), 2);
    assert!(launches.contains("run --device-id beta --profile --target lib/dev.dart --flavor dev"));
    assert!(!root.join(".vscode").exists());
    reattached.quit();
    assert_multi_children_reaped(root);
}

#[test]
fn ended_headless_run_retains_logs_then_exits_and_removes_its_endpoint() {
    use sha2::{Digest, Sha256};
    let project = fallback_project();
    let root = project.path();
    std::fs::remove_file(root.join("lib/main.dart")).unwrap();
    assert_eq!(
        no_view(root, &["targets"])["configuration_source"],
        "custom_only"
    );
    let session = no_view(
        root,
        &[
            "start",
            "--device",
            "alpha",
            "--entry",
            "lib/dev.dart",
            "--mode",
            "debug",
            "--flavor",
            "dev",
        ],
    );
    let id = session["id"].as_str().unwrap();
    let key = Sha256::digest(root.canonicalize().unwrap().as_os_str().as_encoded_bytes());
    let stem: String = key[..16].iter().map(|b| format!("{b:02x}")).collect();
    // SAFETY: geteuid has no arguments or memory effects.
    let uid = unsafe { libc::geteuid() };
    let endpoint = std::path::PathBuf::from(format!("/tmp/flimru-{uid}/{stem}"));
    let socket = endpoint.with_extension("sock");
    let lock = endpoint.with_extension("lock");
    assert!(socket.exists() && lock.exists());
    let deadline = Instant::now() + Duration::from_secs(6);
    while !root.join("child.pid.alpha").is_file() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(20));
    }
    no_view(root, &["stop", id]);
    while no_view(root, &["inspect", id])["state"] != "ended" {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(20));
    }
    assert!(succeeded(fixture_cli(root, &["logs", id])).contains("READY:alpha"));
    let deadline = Instant::now() + Duration::from_secs(23);
    while socket.exists() || lock.exists() {
        assert!(
            Instant::now() < deadline,
            "Idle owner still holds the endpoint"
        );
        thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(no_view(root, &["list"])["sessions"], json!([]));
}

#[test]
fn nested_app_check_and_targets_choose_nearest_project_and_respect_explicit_files() {
    let dir = fallback_project();
    let root = dir.path();
    write_verified_file(root);
    let nested = root.join("examples/mobile");
    let lib = nested.join("lib");
    std::fs::create_dir_all(&lib).unwrap();
    for path in ["pubspec.yaml", "lib/main.dart", ".fvmrc"] {
        std::fs::copy(root.join(path), nested.join(path)).unwrap();
    }
    std::os::unix::fs::symlink(root.join(".fvm"), nested.join(".fvm")).unwrap();
    let cwd = lib.canonicalize().unwrap();
    let check = succeeded(flimru().current_dir(&cwd).arg("--check").output().unwrap());
    assert!(
        check.contains("3 launch configurations") && check.contains("Using in-memory options"),
        "{check}"
    );
    assert!(
        check.contains(
            root.join("fake-flutter")
                .canonicalize()
                .unwrap()
                .to_str()
                .unwrap()
        )
    );
    assert_eq!(
        no_view(&nested, &["targets"])["configurations"][0]["name"],
        "Debug"
    );
    assert_eq!(
        no_view(root, &["targets"])["configurations"][0]["name"],
        "Real dev"
    );
    let explicit = shell(root, &["--project", cwd.to_str().unwrap(), "targets"]);
    assert_eq!(
        serde_json::from_str::<Value>(&succeeded(explicit)).unwrap()["workspace"],
        json!(nested.canonicalize().unwrap())
    );
    assert!(
        !flimru()
            .arg(&nested)
            .args(["--launch", ".vscode/launch.json", "--check"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(!nested.join(".vscode").exists());
    assert!(!nested.join("launches").exists());
}

#[test]
fn detached_worktree_catalog_restores_origin_and_does_not_redirect_agent_runs() {
    let dir = fallback_project();
    let origin = dir.path();
    let parent = tempfile::tempdir().unwrap();
    let sibling = parent.path().join("sibling");
    initialize_worktree_fixture(origin, &sibling);
    let mut tui = Terminal::start(origin, &origin.join("state.json"));
    tui.until("Alpha");
    tui.send(b"\r");
    tui.until("Debug");
    open_worktree_launch(&mut tui);
    tui.send(b"\x1b[B\r");
    tui.until("READY:alpha");
    let runs = cli(&mut tui, origin, &["list"]);
    assert_eq!(
        runs["sessions"][0]["workspace"],
        json!(sibling.canonicalize().unwrap())
    );
    assert_eq!(
        no_view(&sibling, &["list"])["sessions"][0]["id"],
        runs["sessions"][0]["id"]
    );
    assert!(!origin.join(".vscode").exists() && !sibling.join(".vscode").exists());
    write_verified_file(&sibling);
    tui.send(b"\x04w");
    tui.until("[Use worktree]");
    tui.send(b"\x1b[B\r");
    tui.until("Choose a device for this worktree.");
    tui.until("Devices (2)");
    tui.send(b"\r");
    tui.until("Real dev");
    tui.send(b"r\x14");
    tui.wait_for_exit(Instant::now() + Duration::from_secs(3));
    let targets = no_view(origin, &["targets"]);
    assert_eq!(targets["configurations"][0]["name"], "Debug");
    let started = no_view(origin, &["start", "--device", "beta", "--config", "Debug"]);
    assert_eq!(started["workspace"], json!(origin.canonicalize().unwrap()));
    let mut attached = Terminal::plain(origin);
    attached.until("READY:beta");
    attached.send(b"\x02");
    attached.until("READY:alpha");
    attached.quit();
    assert_multi_children_reaped(origin);
}

#[test]
fn pre_launch_tasks_share_the_console_and_block_flutter_on_failure() {
    let project = multi_project();
    let root = project.path();
    std::fs::create_dir(root.join("task dir")).unwrap();
    std::fs::write(
        root.join(".vscode/launch.json"),
        r#"{"configurations":[
        {"name":"With setup","preLaunchTask":"${defaultBuildTask}"},
        {"name":"With failure","preLaunchTask":"must fail"}
    ]}"#,
    )
    .unwrap();
    std::fs::write(
        root.join(".vscode/tasks.json"),
        r#"{
        // Comments and trailing commas use the same JSONC parser.
        "version":"2.0.0",
        "tasks":[
            {"label":"prepare","type":"shell","command":"echo","args":["$TASK_VALUE"],
             "options":{"cwd":"${workspaceFolder}/task dir","env":{"TASK_VALUE":"setup output"}}},
            {"label":"left","type":"shell","options":{"cwd":"task dir"},
             "command":"i=0; while [ ! -f marker ]; do i=$((i+1)); [ \"$i\" -le 50 ] || exit 9; sleep 0.02; done"},
            {"label":"right","type":"process","command":"/usr/bin/touch","args":["marker"],
             "options":{"cwd":"task dir"}},
            {"label":"parallel","dependsOn":["left","right"]},
            {"label":"verify","type":"process","command":"/bin/sh","args":["-c",
              "test -f marker && printf '%s\\n' \"$1\"","--","argument with spaces"],
             "options":{"cwd":"task dir"}},
            {"label":"build","group":{"kind":"build","isDefault":true},
             "dependsOrder":"sequence","dependsOn":["prepare","parallel","verify","prepare"]},
            {"label":"must fail","type":"shell","command":"echo 'task failed here'; exit 7"},
        ],
    }"#,
    )
    .unwrap();
    let mut tui = Terminal::start(root, &root.join("state.json"));
    tui.until("Alpha");
    let started = cli(
        &mut tui,
        root,
        &["start", "--device", "alpha", "--config", "With setup"],
    );
    let id = started["id"].as_str().unwrap();
    tui.until("argument with spaces");
    let mut mcp = Mcp::connect(root);
    let output = mcp.call(&mut tui, "flimru_logs", json!({"id":id,"cursor":0}));
    let log = output["text"].as_str().unwrap();
    assert_eq!(log.matches("setup output").count(), 1);
    assert!(log.find("setup output").unwrap() < log.find("argument with spaces").unwrap());
    assert!(log.find("argument with spaces").unwrap() < log.find("READY:alpha").unwrap());
    cli(&mut tui, root, &["stop", id]);
    eventually(&mut tui, |tui| {
        cli(tui, root, &["inspect", id])["state"] == "ended"
    });
    let before = std::fs::read(root.join("session.log")).unwrap();
    let failed = mcp.call(
        &mut tui,
        "flimru_start",
        json!({"device":"alpha","config":"With failure"}),
    );
    let failed = failed["id"].as_str().unwrap();
    eventually(&mut tui, |tui| {
        cli(tui, root, &["inspect", failed])["state"] == "ended"
    });
    tui.until("Failed: Error: preLaunchTask");
    let summary = cli(&mut tui, root, &["inspect", failed]);
    let mcp_log = mcp.call(&mut tui, "flimru_logs", json!({"id":failed}));
    assert_eq!(mcp_log["error_summary"], summary["error_summary"]);
    assert!(
        mcp_log["error_summary"]
            .as_str()
            .unwrap()
            .contains("'must fail' failed")
    );
    let output = while_draining(&mut tui, || shell(root, &["logs", failed]));
    assert!(String::from_utf8_lossy(&output.stderr).contains("Run failed: Error: preLaunchTask"));
    let log = succeeded(output);
    assert!(log.contains("task failed here"));
    assert!(log.contains("preLaunchTask 'must fail' failed"));
    assert_eq!(std::fs::read(root.join("session.log")).unwrap(), before);
    tui.quit();
}

#[test]
fn saved_runs_can_be_read_after_quit_from_the_cli_mcp_and_tui() {
    let project = multi_project();
    let root = project.path();
    std::fs::write(
        root.join(".vscode/launch.json"),
        r#"{"configurations":[
        {"name":"Archived debug","preLaunchTask":"setup","env":{"APP_SECRET":"app-secret-value"},
         "toolArgs":["--dart-define=TOKEN=define-secret-value"]}
    ]}"#,
    )
    .unwrap();
    std::fs::write(root.join(".vscode/tasks.json"), r#"{"version":"2.0.0","tasks":[
        {"label":"setup","type":"shell","command":"echo \"$TASK_SECRET\"; echo 'saved console marker'; echo 'define-secret-value app-secret-value'",
         "options":{"env":{"TASK_SECRET":"task-secret-value"}}}
    ]}"#).unwrap();
    let mut tui = Terminal::start(root, &root.join("state.json"));
    tui.until("Alpha");
    cli(
        &mut tui,
        root,
        &["start", "--device", "alpha", "--config", "Archived debug"],
    );
    tui.until("READY:alpha");
    tui.until("task-secret-value");
    tui.quit(); // Quit with Flutter still running.
    let listing = |args: &[&str]| {
        succeeded(
            flimru()
                .current_dir(root)
                .args(["session", "--state"])
                .arg(root.join("state.json"))
                .args(args)
                .output()
                .unwrap(),
        )
    };
    assert_eq!(
        serde_json::from_str::<Value>(&listing(&["list"])).unwrap()["sessions"],
        json!([])
    );
    let runs: Value = serde_json::from_str(&listing(&["history"])).unwrap();
    let id = runs["runs"][0]["id"].as_str().unwrap();
    let text = listing(&["history", id]);
    assert!(text.contains("saved console marker"));
    assert!(text.contains("[redacted]"));
    for secret in [
        "task-secret-value",
        "app-secret-value",
        "define-secret-value",
    ] {
        assert!(!text.contains(secret));
    }
    let mut mcp = Mcp::connect(root);
    let response = mcp.tool("flimru_history", json!({"id": id, "cursor": 0}));
    assert_eq!(response["structuredContent"]["text"], text);
    let mut reopened = Terminal::start(root, &root.join("state.json"));
    reopened.until("Alpha");
    reopened.send(b"H");
    reopened.until("Saved runs");
    reopened.until("Archived debug");
    reopened.send(b"\r");
    reopened.until("saved console marker");
    assert!(
        !reopened
            .screen
            .screen()
            .contents()
            .contains("task-secret-value")
    );
    reopened.quit();
}
