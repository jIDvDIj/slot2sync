//! Keeps the three lists of app commands in step (handler, build manifest and
//! capabilities) and the webview locked down.

use std::collections::BTreeSet;

use serde_json::Value;

const LIB: &str = include_str!("../src/lib.rs");
const BUILD: &str = include_str!("../build.rs");
const CONFIG: &str = include_str!("../tauri.conf.json");
const DESKTOP: &str = include_str!("../capabilities/default.json");
const MOBILE: &str = include_str!("../capabilities/mobile.json");

/// Registered only under `cfg(desktop)`.
const DESKTOP_ONLY: [&str; 4] = [
    "connect_local_folder",
    "open_backup_folder",
    "export_diagnostics",
    "reveal_backup_path",
];

fn between<'a>(source: &'a str, start: &str, end: &str) -> &'a str {
    let from = source.find(start).expect(start) + start.len();
    &source[from..from + source[from..].find(end).expect(end)]
}

fn handler_commands() -> BTreeSet<String> {
    between(LIB, "generate_handler![", "])")
        .lines()
        .filter_map(|line| line.trim().strip_prefix("commands::"))
        .map(|name| name.trim_end_matches(',').to_string())
        .collect()
}

fn granted(capability: &str) -> BTreeSet<String> {
    let json: Value = serde_json::from_str(capability).unwrap();
    json["permissions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p.as_str()?.strip_prefix("allow-"))
        .map(|name| name.replace('-', "_"))
        .collect()
}

#[test]
fn every_registered_command_is_in_the_build_manifest() {
    let manifest: BTreeSet<String> = between(BUILD, "const APP_COMMANDS: &[&str] = &[", "];")
        .split(',')
        .map(|name| name.trim().trim_matches('"').to_string())
        .filter(|name| !name.is_empty())
        .collect();

    assert_eq!(manifest, handler_commands());
}

#[test]
fn each_platform_is_granted_exactly_its_commands() {
    let all = handler_commands();
    let mobile: BTreeSet<String> = all
        .iter()
        .filter(|name| !DESKTOP_ONLY.contains(&name.as_str()))
        .cloned()
        .collect();

    assert_eq!(granted(DESKTOP), all);
    assert_eq!(granted(MOBILE), mobile);
}

#[test]
fn the_webview_has_a_policy_and_no_global_api() {
    let config: Value = serde_json::from_str(CONFIG).unwrap();

    assert_eq!(config["app"]["withGlobalTauri"], Value::Bool(false));
    let csp = config["app"]["security"]["csp"].as_str().expect("no CSP");
    assert!(csp.starts_with("default-src 'self'"), "{csp}");
    assert!(!csp.contains("unsafe-eval"), "{csp}");
}
