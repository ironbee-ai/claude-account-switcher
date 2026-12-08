use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

use anyhow::{bail, Context, Result};
use serde_json::{json, Map, Value};

use crate::paths::write_atomic;

#[derive(Debug, PartialEq, Eq)]
pub enum StatusLine {
    Installed,
    AlreadyInstalled,
    /// Another status line command is configured; it is left as it is.
    OtherCommand(String),
}

/// Register `command` as Claude Code's status line in `settings.json`,
/// keeping every other setting and never replacing a status line the user
/// already chose.
pub fn install_status_line(settings_file: &Path, command: &str) -> Result<StatusLine> {
    let mut settings: Map<String, Value> = match fs::read_to_string(settings_file) {
        Ok(text) if text.trim().is_empty() => Map::new(),
        Ok(text) => serde_json::from_str(&text)
            .with_context(|| format!("{} is not a JSON object", settings_file.display()))?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => Map::new(),
        Err(e) => return Err(e).with_context(|| format!("cannot read {}", settings_file.display())),
    };

    if let Some(existing) = settings.get("statusLine") {
        let existing_command = existing.get("command").and_then(Value::as_str);
        return match existing_command {
            Some(found) if found == command => Ok(StatusLine::AlreadyInstalled),
            Some(found) => Ok(StatusLine::OtherCommand(found.to_owned())),
            None => bail!("unrecognised statusLine setting in {}", settings_file.display()),
        };
    }

    settings.insert("statusLine".into(), json!({ "type": "command", "command": command }));
    let mut text = serde_json::to_string_pretty(&settings)?;
    text.push('\n');
    write_atomic(settings_file, text.as_bytes())
        .with_context(|| format!("cannot write {}", settings_file.display()))?;
    Ok(StatusLine::Installed)
}

#[derive(Debug, PartialEq, Eq)]
pub enum Hooks {
    Installed,
    AlreadyInstalled,
}

/// Register `command` for the two events an open session is moved on: a turn
/// that finished (`Stop`) and a turn that ended in a rate-limit error
/// (`StopFailure`). Hooks the user already has are kept.
pub fn install_hooks(settings_file: &Path, command: &str) -> Result<Hooks> {
    let mut settings: Map<String, Value> = match fs::read_to_string(settings_file) {
        Ok(text) if text.trim().is_empty() => Map::new(),
        Ok(text) => serde_json::from_str(&text)
            .with_context(|| format!("{} is not a JSON object", settings_file.display()))?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => Map::new(),
        Err(e) => return Err(e).with_context(|| format!("cannot read {}", settings_file.display())),
    };
    let hooks = settings
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .with_context(|| format!("unrecognised hooks setting in {}", settings_file.display()))?;

    let mut changed = false;
    for (event, matcher) in [("Stop", None), ("StopFailure", Some("rate_limit"))] {
        let groups = hooks
            .entry(event)
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .with_context(|| format!("unrecognised {event} hooks in {}", settings_file.display()))?;
        let present = groups
            .iter()
            .filter_map(|group| group.get("hooks")?.as_array())
            .flatten()
            .any(|hook| hook.get("command").and_then(Value::as_str) == Some(command));
        if present {
            continue;
        }
        let mut group = Map::new();
        if let Some(matcher) = matcher {
            group.insert("matcher".into(), json!(matcher));
        }
        group.insert("hooks".into(), json!([{ "type": "command", "command": command }]));
        groups.push(Value::Object(group));
        changed = true;
    }
    if !changed {
        return Ok(Hooks::AlreadyInstalled);
    }

    let mut text = serde_json::to_string_pretty(&settings)?;
    text.push('\n');
    write_atomic(settings_file, text.as_bytes())
        .with_context(|| format!("cannot write {}", settings_file.display()))?;
    Ok(Hooks::Installed)
}

/// The line that makes a plain `claude` in an interactive shell go through
/// cas. Aliases do not apply to scripts or to other apps starting Claude Code.
pub const ALIAS: &str = "alias claude='cas run --'";

#[derive(Debug, PartialEq, Eq)]
pub enum Alias {
    Installed,
    AlreadyInstalled,
    /// The shell file already defines `claude` as something else; left as it is.
    OtherAlias(String),
}

/// Append the alias to a shell startup file such as `~/.zshrc`.
pub fn install_alias(shell_file: &Path) -> Result<Alias> {
    let existing = match fs::read_to_string(shell_file) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("cannot read {}", shell_file.display())),
    };
    let defined = existing
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with("alias claude=") || line.starts_with("claude()"))
        .next_back();
    match defined {
        Some(line) if line == ALIAS => return Ok(Alias::AlreadyInstalled),
        Some(line) => return Ok(Alias::OtherAlias(line.to_owned())),
        None => {}
    }

    let separator = if existing.is_empty() || existing.ends_with("\n\n") {
        ""
    } else if existing.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    let block = format!("{separator}# cas: start Claude Code on the account that has room\n{ALIAS}\n");
    OpenOptions::new()
        .append(true)
        .create(true)
        .open(shell_file)
        .and_then(|mut file| file.write_all(block.as_bytes()))
        .with_context(|| format!("cannot write {}", shell_file.display()))?;
    Ok(Alias::Installed)
}

fn read_settings(settings_file: &Path) -> Option<Map<String, Value>> {
    serde_json::from_str(&fs::read_to_string(settings_file).ok()?).ok()
}

/// A status line is configured, whether it is cas or one the user chose.
pub fn has_status_line(settings_file: &Path) -> bool {
    read_settings(settings_file).is_some_and(|settings| settings.contains_key("statusLine"))
}

/// A `cas hook` is registered for the end of a turn, wherever cas is installed.
pub fn has_hooks(settings_file: &Path) -> bool {
    let Some(settings) = read_settings(settings_file) else { return false };
    let commands = |event: &str| -> Vec<String> {
        settings
            .get("hooks")
            .and_then(|hooks| hooks.get(event)?.as_array())
            .into_iter()
            .flatten()
            .filter_map(|group| group.get("hooks")?.as_array())
            .flatten()
            .filter_map(|hook| hook.get("command")?.as_str())
            .map(str::to_owned)
            .collect()
    };
    let is_cas = |command: &String| {
        let command = command.trim_end();
        command == "cas hook" || command.ends_with("/cas hook") || command.ends_with("/cas' hook")
    };
    commands("Stop").iter().any(is_cas) && commands("StopFailure").iter().any(is_cas)
}

/// `claude` is defined in the shell file, as the cas alias or as anything else.
pub fn has_alias(shell_file: &Path) -> bool {
    fs::read_to_string(shell_file).is_ok_and(|text| {
        text.lines().map(str::trim).any(|line| line.starts_with("alias claude=") || line.starts_with("claude()"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_file(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("cas-settings-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir.join("settings.json")
    }

    #[test]
    fn adds_status_line_and_keeps_other_settings_in_order() {
        let file = scratch_file("add");
        fs::write(&file, r#"{"model": "opus", "theme": "dark"}"#).unwrap();

        assert_eq!(install_status_line(&file, "/bin/cas statusline").unwrap(), StatusLine::Installed);
        let text = fs::read_to_string(&file).unwrap();
        let json: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(json["model"], "opus");
        assert_eq!(json["statusLine"]["command"], "/bin/cas statusline");
        assert!(text.find("model").unwrap() < text.find("theme").unwrap());

        assert_eq!(install_status_line(&file, "/bin/cas statusline").unwrap(), StatusLine::AlreadyInstalled);
    }

    #[test]
    fn leaves_an_existing_status_line_alone() {
        let file = scratch_file("keep");
        let original = r#"{"statusLine": {"type": "command", "command": "my-line"}}"#;
        fs::write(&file, original).unwrap();
        assert_eq!(
            install_status_line(&file, "cas statusline").unwrap(),
            StatusLine::OtherCommand("my-line".into())
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), original);
    }

    #[test]
    fn hooks_are_added_once_next_to_the_users_own() {
        let file = scratch_file("hooks");
        fs::write(&file, r#"{"model": "opus", "hooks": {"Stop": [{"hooks": [{"type": "command", "command": "mine"}]}]}}"#).unwrap();

        assert_eq!(install_hooks(&file, "cas hook").unwrap(), Hooks::Installed);
        let json: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        let stop = json["hooks"]["Stop"].as_array().unwrap();
        assert_eq!(stop.len(), 2, "the user's Stop hook is still there");
        assert_eq!(stop[0]["hooks"][0]["command"], "mine");
        assert_eq!(stop[1]["hooks"][0]["command"], "cas hook");
        assert!(stop[1].get("matcher").is_none());
        let failure = &json["hooks"]["StopFailure"][0];
        assert_eq!(failure["matcher"], "rate_limit");
        assert_eq!(failure["hooks"][0], json!({"type": "command", "command": "cas hook"}));
        assert_eq!(json["model"], "opus");

        let before = fs::read_to_string(&file).unwrap();
        assert_eq!(install_hooks(&file, "cas hook").unwrap(), Hooks::AlreadyInstalled);
        assert_eq!(fs::read_to_string(&file).unwrap(), before);
    }

    #[test]
    fn hooks_setting_of_an_unexpected_shape_is_not_touched() {
        let file = scratch_file("hooks-odd");
        fs::write(&file, r#"{"hooks": "off"}"#).unwrap();
        assert!(install_hooks(&file, "cas hook").is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), r#"{"hooks": "off"}"#);
    }

    #[test]
    fn alias_is_appended_once_and_the_rest_is_kept() {
        let file = scratch_file("alias").with_file_name("zshrc");
        fs::write(&file, "export PATH=x").unwrap();
        assert_eq!(install_alias(&file).unwrap(), Alias::Installed);
        assert_eq!(install_alias(&file).unwrap(), Alias::AlreadyInstalled);
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.starts_with("export PATH=x\n\n# cas:"));
        assert_eq!(text.matches(ALIAS).count(), 1);
    }

    #[test]
    fn a_different_claude_alias_is_left_alone() {
        let file = scratch_file("alias-other").with_file_name("zshrc");
        fs::write(&file, "alias claude='claude --verbose'\n").unwrap();
        assert_eq!(
            install_alias(&file).unwrap(),
            Alias::OtherAlias("alias claude='claude --verbose'".into())
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), "alias claude='claude --verbose'\n");
    }

    #[test]
    fn creates_the_file_when_missing() {
        let file = scratch_file("new");
        assert_eq!(install_status_line(&file, "cas statusline").unwrap(), StatusLine::Installed);
        assert!(fs::read_to_string(&file).unwrap().contains("statusLine"));
    }
}
