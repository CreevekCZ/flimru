//! Exercise the real picker, one-off editor, and Flutter argv through a PTY.
use super::*;
use std::fs;

fn flutter_app(simulator: bool, entry: &str) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("lib")).unwrap();
    fs::write(
        dir.path().join("pubspec.yaml"),
        "name: example\ndependencies:\n  flutter:\n    sdk: flutter\n",
    )
    .unwrap();
    fs::write(dir.path().join(entry), "void main() {}\n").unwrap();
    let tool = dir.path().join("fake-flutter");
    fs::write(
        &tool,
        r#"#!/bin/bash
if [ "$1" = devices ]; then
  printf '[{"id":"test-target","name":"Fixture phone","targetPlatform":"ios","emulator":SIMULATOR,"isSupported":true}]\n'
  exit 0
fi
printf '%s\n' "$@" >> "$FAKE_LOG"
stty raw -echo
printf 'CUSTOM FIXTURE READY\r\n'
while IFS= read -rsn1 -t 10 key; do
  [ "$key" = q ] && exit 0
done
"#
        .replace("SIMULATOR", &simulator.to_string()),
    )
    .unwrap();
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o700)).unwrap();
    dir
}

#[test]
fn no_default_entry_can_launch_a_one_off_configuration_from_the_menu() {
    let dir = flutter_app(false, "lib/staging.dart");
    let project = dir.path();
    let mut tui = Terminal::start(project, &project.join("state.json"));
    tui.until("Fixture phone");
    tui.send(b"\r");
    tui.until("No lib/main.dart");
    tui.menu_click("Custom run");
    tui.until("Custom run · one time");
    tui.send(b"\x15\x1b[200~lib/staging.dart\x1b[201~");
    tui.until("lib/staging.dart");
    tui.send(b"\t\x1b[D");
    tui.until("‹ release ›");
    tui.send(b"\tstaging");
    tui.until("Flavor  staging");
    tui.click_text("Enter run");
    tui.until("CUSTOM FIXTURE READY");
    let args = fs::read_to_string(project.join("session.log")).unwrap();
    let args: Vec<_> = args.lines().collect();
    assert_eq!(
        args,
        [
            "run",
            "--device-id",
            "test-target",
            "--release",
            "--target",
            "lib/staging.dart",
            "--flavor",
            "staging"
        ]
    );
    assert!(!project.join(".vscode").exists());
    tui.quit();
}

#[test]
fn ios_simulator_shows_blocked_modes_and_defaults_to_debug() {
    let dir = flutter_app(true, "lib/main.dart");
    let project = dir.path();
    let mut tui = Terminal::start(project, &project.join("state.json"));
    tui.until("Fixture phone");
    tui.until("No launch.json");
    tui.send(b"\r");
    tui.until("1 ready / 2 blocked");
    tui.until("Debug");
    tui.until("Profile");
    tui.until("Release");
    assert_eq!(
        tui.screen
            .screen()
            .contents()
            .matches("blocked · mode")
            .count(),
        2
    );
    tui.send(b"\x1b[B\r");
    tui.until("Diagnostics");
    tui.until("debug mode only");
    assert!(!project.join("session.log").exists());
    tui.send(b"\r");
    tui.until_control("Why blocked?");
    tui.send(b"\x1b[A");
    tui.until_control("Run");
    tui.send(b"\r");
    tui.until("CUSTOM FIXTURE READY");
    let args = fs::read_to_string(project.join("session.log")).unwrap();
    assert!(
        args.contains("--debug\n--target\nlib/main.dart\n"),
        "{args}"
    );
    assert!(!args.contains("--flavor"));
    assert!(!project.join(".vscode").exists());
    tui.quit();
}
