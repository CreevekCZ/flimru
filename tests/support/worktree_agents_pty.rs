//! Real CLI, MCP and attached terminals sharing one owner across Git checkouts.
use super::shared_sessions_pty::*;
use super::*;
use serde_json::{Value, json};
use std::{fs, os::unix::fs::symlink, sync::Barrier};

fn fake_sdk(workspace: &Path, tool: &Path) {
    let bin = workspace.join(".fvm/flutter_sdk/bin");
    fs::create_dir_all(&bin).unwrap();
    fs::write(workspace.join(".fvmrc"), "{}").unwrap();
    let link = bin.join("flutter");
    if !link.exists() {
        symlink(tool, &link).unwrap();
    }
    assert_eq!(link.canonicalize().unwrap(), tool.canonicalize().unwrap());
}

fn sibling_token(result: &Value) -> &str {
    let rows = result["worktrees"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{result}");
    let row = rows
        .iter()
        .find(|r| r["name"] == "feature/sibling")
        .unwrap();
    assert!(row["unavailable"].is_null(), "{row}");
    row["selector"].as_str().unwrap()
}

#[test]
fn connected_mcp_finds_new_worktrees_and_rejects_replaced_selectors() {
    let project = fallback_project();
    let root = project.path();
    let parent = tempfile::tempdir().unwrap();
    let sibling = parent.path().join("linked checkout");
    initialize_git_fixture(root);
    let mut mcp = Mcp::connect(root);
    let initial = result_value(&mcp.tool("flimru_sessions", json!({})), true);
    assert_eq!(initial["worktrees"].as_array().unwrap().len(), 1);
    link_worktree_fixture(root, &sibling);
    fake_sdk(&sibling, &root.join("fake-flutter"));
    let refreshed = result_value(&mcp.tool("flimru_targets", json!({})), true);
    let old = sibling_token(&refreshed);
    for selector in [
        Value::Null,
        json!(""),
        json!(" "),
        json!(parent.path()),
        json!("unrelated"),
    ] {
        let error = mcp.tool("flimru_targets", json!({"worktree": selector}));
        assert_eq!(error["isError"], true, "{selector} returned {error}");
        let error = mcp.tool(
            "flimru_start",
            json!({"worktree": selector, "device": "alpha"}),
        );
        assert_eq!(error["isError"], true, "{selector} returned {error}");
    }
    assert!(!root.join("launches").exists());
    assert!(!sibling.join("launches").exists());
    let fallback = result_value(&mcp.tool("flimru_targets", json!({"worktree": old})), true);
    assert_eq!(
        fallback["workspace"],
        json!(sibling.canonicalize().unwrap())
    );
    assert_eq!(fallback["worktree"], old);
    assert_eq!(fallback["configuration_source"], "builtin");
    assert_eq!(fallback["launch_file"]["status"], "missing");
    assert_eq!(fallback["configurations"][0]["name"], "Debug");
    assert!(
        fallback["guidance"]
            .as_str()
            .unwrap()
            .contains(".vscode/launch.json")
    );
    assert!(!sibling.join(".vscode").exists());
    // Keep the branch and path identical. Only the Git registration changes.
    let path = sibling.to_str().unwrap();
    git_worktree_fixture(root, &["worktree", "remove", "--force", path]);
    git_worktree_fixture(root, &["worktree", "add", "-q", path, "feature/sibling"]);
    fake_sdk(&sibling, &root.join("fake-flutter"));
    write_verified_file(&sibling);
    let rejected = mcp.tool(
        "flimru_start",
        json!({
            "worktree": old, "config":"Real dev", "device":"alpha"
        }),
    );
    assert_eq!(rejected["isError"], true, "{rejected}");
    assert!(
        !fixture_cli(root, &["targets", "--worktree", old])
            .status
            .success()
    );
    assert!(!sibling.join("launches").exists());
    let current = result_value(&mcp.tool("flimru_sessions", json!({})), true);
    let token = sibling_token(&current);
    assert_ne!(old, token);
    let targets = result_value(&mcp.tool("flimru_targets", json!({"worktree":token})), true);
    assert_eq!(targets["worktree"], token);
    assert_eq!(targets["configuration_source"], "launch_file");
    assert!(targets.get("guidance").is_none());
    assert_eq!(targets["configurations"][0]["name"], "Real dev");
    let cli_targets = no_view(root, &["targets", "--worktree", "feature/sibling"]);
    assert_eq!(cli_targets["worktree"], token);
    assert_eq!(cli_targets["workspace"], targets["workspace"]);
    let started = result_value(
        &mcp.tool(
            "flimru_start",
            json!({
                "worktree":token, "device":"alpha", "config":"Real dev"
            }),
        ),
        true,
    );
    let mut tui = Terminal::plain(root);
    tui.until("READY:alpha");
    assert_eq!(started["workspace"], targets["workspace"]);
    let listing = mcp.call(&mut tui, "flimru_sessions", json!({}));
    assert_eq!(listing["sessions"][0]["id"], started["id"]);
    assert_eq!(listing["sessions"][0]["workspace"], targets["workspace"]);
    // Neither a transient deletion nor a broken file can silently make
    // index 1 refer to the built-in Debug option in this worktree.
    let launch = sibling.join(".vscode/launch.json");
    for malformed in [false, true] {
        if malformed {
            fs::write(&launch, "{broken").unwrap();
        } else {
            fs::remove_file(&launch).unwrap();
        }
        let error = while_draining(&mut tui, || {
            mcp.tool(
                "flimru_start",
                json!({
                    "worktree":token, "device":"beta", "config_index":1
                }),
            )
        });
        assert_eq!(error["isError"], true, "{error}");
        let session = mcp.call(&mut tui, "flimru_sessions", json!({"id":started["id"]}));
        assert_eq!(session["state"], "running");
    }
    write_verified_file(&sibling);
    let restored = mcp.call(&mut tui, "flimru_targets", json!({"worktree":token}));
    assert_eq!(restored["configurations"][0]["name"], "Real dev");
    let launches = fs::read_to_string(sibling.join("launches")).unwrap();
    assert_eq!(launches.lines().count(), 1);
    assert!(launches.contains("lib/dev.dart") && launches.contains("--flavor dev"));
    assert!(!root.join("launches").exists());
    assert_eq!(
        cli(&mut tui, root, &["targets"])["configuration_source"],
        "builtin"
    );
    tui.quit();
}

fn visit_both_tabs(tui: &mut Terminal) {
    eventually(tui, |t| {
        let screen = t.screen.screen().contents();
        screen.contains("READY:alpha") || screen.contains("READY:beta")
    });
    let other = if tui.screen.screen().contents().contains("READY:alpha") {
        "READY:beta"
    } else {
        "READY:alpha"
    };
    tui.send(b"\x06");
    tui.until(other);
}

#[test]
fn main_mcp_and_cli_race_to_run_a_test_and_a_custom_app_in_two_new_worktrees() {
    let project = fallback_project();
    let root = project.path();
    let parent = tempfile::tempdir().unwrap();
    let app = parent.path().join("app");
    let suite = parent.path().join("tests");
    initialize_git_fixture(root);
    let mut mcp = Mcp::configured(root, "2025-11-25", false);
    let initial = result_value(&mcp.tool("flimru_sessions", json!({})), true);
    assert_eq!(initial["worktrees"].as_array().unwrap().len(), 1);
    link_worktree_fixture(root, &app);
    fs::remove_file(app.join("lib/main.dart")).unwrap();
    git_worktree_fixture(
        root,
        &[
            "worktree",
            "add",
            "-qb",
            "feature/tests",
            suite.to_str().unwrap(),
        ],
    );
    fs::create_dir(suite.join("integration_test")).unwrap();
    fs::write(
        suite.join("integration_test/smoke_test.dart"),
        "void main() {}",
    )
    .unwrap();
    fs::create_dir(suite.join(".vscode")).unwrap();
    fs::write(suite.join(".vscode/launch.json"),
        r#"{"configurations":[{"name":"Smoke","type":"dart","request":"launch","program":"integration_test/smoke_test.dart"}]}"#).unwrap();
    let catalog = result_value(&mcp.tool("flimru_sessions", json!({})), true);
    assert_eq!(catalog["worktrees"].as_array().unwrap().len(), 3);
    let test_targets = result_value(
        &mcp.tool("flimru_targets", json!({"worktree":"feature/tests"})),
        true,
    );
    let app_targets = result_value(
        &mcp.tool("flimru_targets", json!({"worktree":"feature/sibling"})),
        true,
    );
    assert_eq!(test_targets["configurations"][0]["name"], "Smoke");
    assert_eq!(app_targets["configuration_source"], "custom_only");
    assert_ne!(test_targets["worktree"], app_targets["worktree"]);
    assert!(app_targets["guidance"].is_string());
    let barrier = Barrier::new(2);
    let (test_reply, app_reply) = thread::scope(|scope| {
        let cli = scope.spawn(|| {
            barrier.wait();
            fixture_cli(
                root,
                &[
                    "start",
                    "--worktree",
                    app_targets["worktree"].as_str().unwrap(),
                    "--device",
                    "beta",
                    "--entry",
                    "lib/dev.dart",
                    "--mode",
                    "profile",
                    "--flavor",
                    "qa",
                ],
            )
        });
        barrier.wait();
        let reply = mcp.tool(
            "flimru_start",
            json!({
                "worktree":test_targets["worktree"], "device":"alpha", "config_index":1
            }),
        );
        (reply, cli.join().unwrap())
    });
    let mut tui = Terminal::plain(root);
    let test_run = result_value(&test_reply, true);
    let app_run: Value = serde_json::from_str(&succeeded(app_reply)).unwrap();
    visit_both_tabs(&mut tui);
    assert_eq!(test_run["workspace"], json!(suite.canonicalize().unwrap()));
    assert_eq!(app_run["workspace"], json!(app.canonicalize().unwrap()));
    assert_ne!(test_run["id"], app_run["id"]);
    let test_args = fs::read_to_string(suite.join("launches")).unwrap();
    assert!(
        test_args.starts_with("test --device-id alpha ")
            && test_args.contains("integration_test/smoke_test.dart"),
        "{test_args}"
    );
    let app_args = fs::read_to_string(app.join("launches")).unwrap();
    assert!(
        app_args.starts_with("run --device-id beta --profile --target lib/dev.dart --flavor qa"),
        "{app_args}"
    );
    assert!(!root.join("launches").exists());
    assert_eq!(
        fs::read(app.join("owner.pid")).unwrap(),
        fs::read(suite.join("owner.pid")).unwrap()
    );
    let listing = mcp.call(&mut tui, "flimru_sessions", json!({}));
    assert_eq!(listing["sessions"].as_array().unwrap().len(), 2);
    assert_eq!(listing["workspace"], json!(root.canonicalize().unwrap()));
    tui.quit();
}

#[test]
fn simultaneous_cli_starts_share_one_owner_and_attach_from_either_checkout() {
    let project = fallback_project();
    let root = project.path();
    let parent = tempfile::tempdir().unwrap();
    let sibling = parent.path().join("sibling");
    initialize_worktree_fixture(root, &sibling);
    fake_sdk(&sibling, &root.join("fake-flutter"));
    let barrier = Barrier::new(2);
    let (a, b) = thread::scope(|scope| {
        let first = scope.spawn(|| {
            barrier.wait();
            fixture_cli(
                &sibling,
                &["start", "--device", "alpha", "--worktree", "main"],
            )
        });
        let second = scope.spawn(|| {
            barrier.wait();
            fixture_cli(
                root,
                &["start", "--device", "beta", "--worktree", "feature/sibling"],
            )
        });
        (first.join().unwrap(), second.join().unwrap())
    });
    let mut main = Terminal::plain(root);
    let alpha: Value = serde_json::from_str(&succeeded(a)).unwrap();
    let beta: Value = serde_json::from_str(&succeeded(b)).unwrap();
    assert_eq!(alpha["workspace"], json!(root.canonicalize().unwrap()));
    assert_eq!(beta["workspace"], json!(sibling.canonicalize().unwrap()));
    assert_ne!(alpha["id"], beta["id"]);
    visit_both_tabs(&mut main);
    let listing = cli(&mut main, root, &["list"]);
    assert_eq!(listing["sessions"].as_array().unwrap().len(), 2);
    let conflict = while_draining(&mut main, || {
        fixture_cli(&sibling, &["start", "--device", "alpha"])
    });
    assert!(!conflict.status.success(), "{conflict:?}");
    assert!(
        String::from_utf8_lossy(&conflict.stderr).contains("in use"),
        "{conflict:?}"
    );
    let pid = |p: &Path| fs::read_to_string(p.join("owner.pid")).unwrap();
    assert_eq!(pid(root), pid(&sibling));
    main.send(b"\x14");
    main.wait_for_exit(Instant::now() + Duration::from_secs(3));
    let mut linked = Terminal::plain(&sibling);
    visit_both_tabs(&mut linked);
    for session in [alpha, beta] {
        let id = session["id"].as_str().unwrap();
        let run = cli(&mut linked, &sibling, &["inspect", id]);
        assert_eq!(run["id"], id);
        assert_eq!(run["state"], "running");
        assert_eq!(run["workspace"], session["workspace"]);
    }
    for cwd in [root, sibling.as_path()] {
        assert_eq!(
            fs::read_to_string(cwd.join("launches"))
                .unwrap()
                .lines()
                .count(),
            1
        );
    }
    linked.quit();
    assert_eq!(no_view(root, &["list"])["sessions"], json!([]));
}

#[test]
fn nested_flutter_projects_in_the_same_git_checkout_keep_separate_sessions() {
    let project = fallback_project();
    let root = project.path();
    let nested = root.join("examples/mobile");
    fs::create_dir_all(nested.join("lib")).unwrap();
    for path in ["pubspec.yaml", "lib/main.dart"] {
        fs::copy(root.join(path), nested.join(path)).unwrap();
    }
    fake_sdk(&nested, &root.join("fake-flutter"));
    initialize_git_fixture(root);
    let outer = no_view(root, &["start", "--device", "alpha"]);
    let mut outer_view = Terminal::plain(root);
    outer_view.until("READY:alpha");
    assert_eq!(
        cli(&mut outer_view, &nested, &["list"])["sessions"],
        json!([])
    );
    let inner = no_view(&nested, &["start", "--device", "alpha"]);
    let mut inner_view = Terminal::plain(&nested);
    inner_view.until("READY:alpha");
    assert_ne!(inner["id"], outer["id"]);
    assert_eq!(inner["workspace"], json!(nested.canonicalize().unwrap()));
    assert_ne!(
        fs::read_to_string(root.join("owner.pid")).unwrap(),
        fs::read_to_string(nested.join("owner.pid")).unwrap()
    );
    fs::remove_file(nested.join("pubspec.yaml")).unwrap();
    // An outer launch file must not steal control of an existing nested run.
    assert_eq!(
        no_view(&nested, &["list"])["sessions"][0]["id"],
        inner["id"]
    );
    inner_view.quit();
    outer_view.send(b"r");
    outer_view.until("shortcut:alpha:r");
    outer_view.quit();
}

#[test]
fn linked_first_uses_checkout_sdks_and_keeps_ui_and_agent_catalogs_independent() {
    let project = fallback_project();
    let root = project.path();
    let parent = tempfile::tempdir().unwrap();
    let sibling = parent.path().join("branch");
    initialize_worktree_fixture(root, &sibling);
    write_verified_file(&sibling);
    let sibling_tool = sibling.join("fake-flutter");
    let script = fs::read_to_string(&sibling_tool).unwrap().replace(
        "printf '%s\\n' \"$*\" >> launches",
        "printf 'linked-sdk ' >> launches\nprintf '%s\\n' \"$*\" >> launches",
    );
    fs::write(&sibling_tool, script).unwrap();
    let link = sibling.join(".fvm/flutter_sdk/bin/flutter");
    fs::remove_file(&link).unwrap();
    symlink(&sibling_tool, &link).unwrap();
    let mut mcp = Mcp::configured(root, "2025-11-25", false);
    let first = no_view(
        &sibling,
        &["start", "--device", "alpha", "--config", "Real dev"],
    );
    let mut tui = Terminal::plain(root);
    tui.until("READY:alpha");
    let sid = first["id"].as_str().unwrap();
    assert_eq!(first["workspace"], json!(sibling.canonicalize().unwrap()));
    assert!(
        fs::read_to_string(sibling.join("launches"))
            .unwrap()
            .starts_with("linked-sdk run")
    );
    let targets = mcp.call(&mut tui, "flimru_targets", json!({}));
    assert_eq!(targets["configuration_source"], "builtin");
    assert_eq!(
        targets["flutter"],
        json!(root.join("fake-flutter").canonicalize().unwrap())
    );
    let token = sibling_token(&targets);
    tui.send(b"\x04");
    tui.until("Devices (2)");
    tui.send(b"\r");
    tui.until("3 ready / 0 blocked");
    let other = mcp.call(&mut tui, "flimru_targets", json!({"worktree":token}));
    assert_eq!(
        other["flutter"],
        json!(sibling_tool.canonicalize().unwrap())
    );
    assert_eq!(other["configurations"][0]["name"], "Real dev");
    tui.until("3 ready / 0 blocked");
    let second = mcp.call(
        &mut tui,
        "flimru_start",
        json!({"device":"beta","config":"Debug"}),
    );
    tui.until("READY:beta");
    assert_eq!(second["workspace"], json!(root.canonicalize().unwrap()));
    assert_eq!(
        fs::read_to_string(root.join("owner.pid")).unwrap(),
        fs::read_to_string(sibling.join("owner.pid")).unwrap()
    );
    assert!(
        fs::read_to_string(root.join("launches"))
            .unwrap()
            .starts_with("run --device-id beta --debug")
    );
    mcp.call(
        &mut tui,
        "flimru_control",
        json!({"id":sid,"control":"reload"}),
    );
    tui.send(b"\x02");
    tui.until("shortcut:alpha:r");
    assert!(succeeded(shell(root, &["logs", sid])).contains("shortcut:alpha:r"));
    let response = mcp.call(
        &mut tui,
        "flimru_control",
        json!({"id":sid,"control":"stop"}),
    );
    assert_eq!(response["message"], "Stop requested");
    eventually(&mut tui, |t| {
        cli(t, root, &["inspect", sid])["state"] == "ended"
    });
    assert_eq!(
        cli(
            &mut tui,
            &sibling,
            &["inspect", second["id"].as_str().unwrap()]
        )["state"],
        "running"
    );
    tui.quit();
}
