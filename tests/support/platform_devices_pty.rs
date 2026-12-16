//! Real TUI, CLI and MCP coverage for project-platform device filtering.

use super::shared_sessions_pty::*;
use super::*;
use serde_json::{Value, json};
use std::fs;

fn platform_fixture() -> tempfile::TempDir {
    let project = fallback_project();
    let root = project.path();
    fs::create_dir_all(root.join("web")).unwrap();
    fs::write(
        root.join("web/index.html"),
        "<!doctype html><title>Fixture</title>",
    )
    .unwrap();

    let tool = root.join("fake-flutter");
    let script = fs::read_to_string(&tool).unwrap().replace(
        r#"[{"id":"alpha","name":"Alpha","targetPlatform":"ios","isSupported":true},{"id":"beta","name":"Beta","targetPlatform":"android","isSupported":true}]"#,
        r#"[{"id":"alpha","name":"Alpha","targetPlatform":"ios","isSupported":true},{"id":"beta","name":"Beta","targetPlatform":"android","isSupported":true},{"id":"chrome","name":"Chrome","targetPlatform":"web-javascript","isSupported":true}]"#,
    );
    fs::write(tool, script).unwrap();
    project
}

fn device<'a>(value: &'a Value, id: &str) -> &'a Value {
    value["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|device| device["id"] == id)
        .unwrap_or_else(|| panic!("missing {id} in {value}"))
}

#[test]
fn web_project_hides_incompatible_devices_until_the_picker_toggle() {
    let project = platform_fixture();
    let root = project.path();
    let mut tui = Terminal::start(root, &root.join("state.json"));

    tui.until("Devices (1)");
    let screen = tui.screen.screen().contents();
    assert!(screen.contains("Chrome"), "{screen}");
    assert!(!screen.contains("Alpha"), "{screen}");
    assert!(!screen.contains("Beta"), "{screen}");

    tui.send(b"u");
    tui.until("Devices (3)");
    let screen = tui.screen.screen().contents();
    assert!(
        screen.contains("Alpha") && screen.contains("Beta"),
        "{screen}"
    );
    assert!(
        screen.to_ascii_lowercase().contains("incompatible"),
        "Showing all devices must explain why the additional targets cannot run: {screen}"
    );

    tui.send(b"\x1b[H\r");
    tui.until("does not support iOS");
    assert!(!root.join("launches").exists());
    tui.send(b"u");
    tui.until("Devices (1)");
    let screen = tui.screen.screen().contents();
    assert!(screen.contains("Chrome"), "{screen}");
    assert!(
        !screen.contains("Alpha") && !screen.contains("Beta"),
        "{screen}"
    );

    // The compatible default remains launchable after both filter transitions.
    tui.send(b"\r");
    tui.until("Debug");
    tui.send(b"\r");
    tui.until("READY:chrome");
    tui.quit();
}

#[test]
fn cli_and_mcp_report_platform_compatibility_and_keep_worktree_targets_isolated() {
    let project = platform_fixture();
    let root = project.path();
    initialize_git_fixture(root);

    let default_targets = no_view(root, &["targets"]);
    assert_eq!(default_targets["devices"].as_array().unwrap().len(), 1);
    assert_eq!(
        device(&default_targets, "chrome")["platform_compatible"],
        true
    );

    let all_targets = no_view(root, &["targets", "--show-incompatible"]);
    assert_eq!(all_targets["devices"].as_array().unwrap().len(), 3);
    assert_eq!(device(&all_targets, "chrome")["platform_compatible"], true);
    assert_eq!(device(&all_targets, "alpha")["platform_compatible"], false);
    assert_eq!(device(&all_targets, "beta")["platform_compatible"], false);

    let incompatible = fixture_cli(root, &["start", "--device", "alpha"]);
    assert!(!incompatible.status.success());
    assert!(
        String::from_utf8_lossy(&incompatible.stderr)
            .to_ascii_lowercase()
            .contains("compatible")
    );
    assert!(!root.join("launches").exists());

    let parent = tempfile::tempdir().unwrap();
    let sibling = parent.path().join("android-only");
    link_worktree_fixture(root, &sibling);
    fs::remove_dir_all(sibling.join("web")).unwrap();
    fs::create_dir_all(sibling.join("android/app/src/main")).unwrap();
    fs::write(
        sibling.join("android/app/src/main/AndroidManifest.xml"),
        "<manifest package=\"example.fixture\" />",
    )
    .unwrap();

    let mut mcp = Mcp::connect(root);
    let main = result_value(
        &mcp.tool("flimru_targets", json!({"show_incompatible": true})),
        true,
    );
    assert_eq!(device(&main, "chrome")["platform_compatible"], true);
    assert_eq!(device(&main, "alpha")["platform_compatible"], false);

    let worktree = main["worktrees"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["name"] == "feature/sibling")
        .unwrap()["selector"]
        .as_str()
        .unwrap();
    let android = result_value(
        &mcp.tool(
            "flimru_targets",
            json!({"worktree": worktree, "show_incompatible": true}),
        ),
        true,
    );
    assert_eq!(android["workspace"], json!(sibling.canonicalize().unwrap()));
    assert_eq!(device(&android, "beta")["platform_compatible"], true);
    assert_eq!(device(&android, "alpha")["platform_compatible"], false);
    assert_eq!(device(&android, "chrome")["platform_compatible"], false);

    let hidden = result_value(
        &mcp.tool("flimru_targets", json!({"worktree": worktree})),
        true,
    );
    assert_eq!(hidden["devices"].as_array().unwrap().len(), 1);
    assert_eq!(hidden["devices"][0]["id"], "beta");

    let rejected = mcp.tool(
        "flimru_start",
        json!({"worktree": worktree, "device": "chrome"}),
    );
    assert_eq!(rejected["isError"], true, "{rejected}");
    assert!(
        rejected["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_ascii_lowercase()
            .contains("compatible"),
        "{rejected}"
    );
    assert!(!sibling.join("launches").exists());
    let mut tui = Terminal::start(root, &root.join("agent-state.json"));
    tui.until("Devices (1)");
    tui.until("Chrome");
    // The device is chosen before the destination. The destination must
    // recheck compatibility, even for an identically named built-in.
    tui.send(b"\r");
    tui.until("3 ready / 0 blocked");
    tui.send(b"\r");
    tui.until("Run in worktree");
    tui.until("feature/sibling");
    tui.send(b"\x1b[B\r");
    tui.until("Incompatible device");
    assert!(!root.join("launches").exists() && !sibling.join("launches").exists());
    tui.send(b"\x1b");
    tui.until("3 ready / 0 blocked");
    tui.send(b"w");
    tui.until("[Use worktree]");
    tui.send(b"\x1b[B\r");
    tui.until("Choose a device for this worktree.");
    tui.until("Beta");
    tui.until("Devices (1)");
    assert!(!tui.screen.screen().contents().contains("Chrome"));
    tui.quit();
}

#[test]
fn cached_phones_and_pins_follow_platform_changes_without_losing_favorites() {
    let project = platform_fixture();
    let root = project.path();
    let state = root.join("state.json");
    fs::write(
        &state,
        json!({"favorites": [
            {"id":"offline", "name":"Saved iPhone", "platform":"ios"}
        ]})
        .to_string(),
    )
    .unwrap();
    fs::create_dir(root.join(".vscode")).unwrap();
    fs::write(
        root.join(".vscode/launch.json"),
        r#"{"configurations":[{"name":"Web"},{"name":"Desktop","deviceId":"macos"}]}"#,
    )
    .unwrap();
    let mut tui = Terminal::start(root, &state);
    tui.until("Devices (1)");
    tui.until("Chrome");
    let mut mcp = Mcp::connect(root);
    let hidden = mcp.call(&mut tui, "flimru_targets", json!({}));
    assert_eq!(hidden["incompatible_device_count"], 4);
    assert_eq!(hidden["devices"].as_array().unwrap().len(), 1);
    tui.menu_click("Show incompatible devices");
    tui.until("Saved iPhone");
    tui.until("macOS · incompatible");
    let all = mcp.call(
        &mut tui,
        "flimru_targets",
        json!({"show_incompatible":true}),
    );
    assert_eq!(device(&all, "offline")["platform_compatible"], false);
    assert_eq!(device(&all, "macos")["platform_compatible"], false);
    let hidden = mcp.call(&mut tui, "flimru_targets", json!({}));
    assert_eq!(hidden["devices"].as_array().unwrap().len(), 1);
    tui.until("Devices (5)");
    tui.send(b"u");
    tui.until("Devices (1)");
    fs::create_dir(root.join("ios")).unwrap();
    let refreshed = mcp.call(&mut tui, "flimru_targets", json!({}));
    assert_eq!(refreshed["devices"].as_array().unwrap().len(), 3);
    assert_eq!(device(&refreshed, "offline")["platform_compatible"], true);
    tui.until("Devices (3)");
    tui.until("Saved iPhone");
    fs::remove_dir(root.join("ios")).unwrap();
    tui.send(b"r");
    tui.until("Devices (1)");
    tui.quit();
    assert!(fs::read_to_string(state).unwrap().contains("Saved iPhone"));
}

#[test]
fn mixed_app_catalog_lists_the_union_but_blocks_incompatible_configurations() {
    let project = platform_fixture();
    let root = project.path();
    fs::create_dir_all(root.join("phone/ios")).unwrap();
    fs::create_dir(root.join(".vscode")).unwrap();
    fs::write(root.join(".vscode/launch.json"),
        r#"{"configurations":[{"name":"Site"},{"name":"Phone","cwd":"phone"},{"name":"Unit","program":"test"}]}"#).unwrap();
    let mut mcp = Mcp::connect(root);
    let targets = result_value(&mcp.tool("flimru_targets", json!({})), true);
    let devices = targets["devices"].as_array().unwrap();
    assert_eq!(devices.len(), 3, "{targets}");
    for (index, denied, allowed) in [(0, "alpha", "chrome"), (1, "chrome", "alpha")] {
        let blocked = targets["configurations"][index]["unavailable_devices"]
            .as_array()
            .unwrap();
        assert!(blocked.contains(&json!(denied)));
        assert!(!blocked.contains(&json!(allowed)));
    }
    assert_eq!(
        device(&targets, "flutter-tester")["platform_compatible"],
        true
    );
    let mut tui = Terminal::start(root, &root.join("agent-state.json"));
    tui.until("Devices (3)");
    for args in [
        json!({"device":"alpha", "config":"Site"}),
        json!({"device":"chrome", "config":"Phone"}),
        json!({"device":"alpha", "entry":"lib/dev.dart"}),
    ] {
        let reply = while_draining(&mut tui, || mcp.tool("flimru_start", args));
        assert_eq!(reply["isError"], true, "{reply}");
        assert!(
            reply["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("Incompatible device"),
            "{reply}"
        );
    }
    assert!(!root.join("launches").exists() && !root.join("phone/launches").exists());
    tui.quit();
}

#[test]
fn no_matching_device_explains_the_filter_and_diagnostic_rows_cannot_join_a_batch() {
    let project = platform_fixture();
    let root = project.path();
    fs::remove_dir_all(root.join("web")).unwrap();
    fs::create_dir(root.join("linux")).unwrap();
    let mut tui = Terminal::start_with_options(root, &root.join("state.json"), true);
    tui.until("No compatible devices.");
    tui.until("u · show incompatible devices");
    tui.send(b"u");
    tui.until("iOS · incompatible");
    tui.send(b" ");
    tui.until("does not support iOS");
    tui.send(b"\r");
    tui.until("Check at least one device");
    assert!(!root.join("launches").exists());
    tui.quit();
}
