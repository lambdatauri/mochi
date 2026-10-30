//! Every command the shell registers must be declared in `build.rs` and
//! allowed in the main capability; otherwise the frontend's call is refused
//! with "not allowed by ACL" at run time.

use std::collections::BTreeSet;

fn registered_commands() -> BTreeSet<String> {
    let shell = include_str!("../src/shell.rs");
    let start = shell
        .find("tauri::generate_handler![")
        .expect("the shell registers commands");
    let list = &shell[start + "tauri::generate_handler![".len()..];
    let list = &list[..list.find(']').expect("the command list ends")];
    list.split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(|entry| entry.rsplit("::").next().unwrap_or(entry).to_owned())
        .collect()
}

fn quoted(text: &str) -> BTreeSet<String> {
    text.split('"')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect()
}

#[test]
fn every_registered_command_is_declared_and_allowed() {
    let commands = registered_commands();
    assert!(commands.len() > 50, "{commands:?}");
    let declared = quoted(include_str!("../build.rs"));
    let allowed = quoted(include_str!("../capabilities/main.json"));
    for command in &commands {
        assert!(
            declared.contains(command),
            "{command} is missing from build.rs"
        );
        let permission = format!("allow-{}", command.replace('_', "-"));
        assert!(
            allowed.contains(&permission),
            "{permission} is missing from capabilities/main.json"
        );
    }
}
