//! The one-time wiring between cas and Claude Code: where limits are read
//! from, what moves an open session, and the `claude` alias. `cas setup` and
//! the welcome window both go through here.

use std::fs;
use std::path::Path;

use anyhow::{Context, Result};

use crate::paths::{write_atomic, Paths, LAUNCH_AGENT_LABEL};
use crate::settings::{self, Alias, Hooks, StatusLine};

/// What each step found and did.
#[derive(Debug, PartialEq, Eq)]
pub struct Outcome {
    pub status_line: StatusLine,
    pub hooks: Hooks,
    pub alias: Alias,
}

/// Make the three changes, leaving alone whatever the user already set up.
/// `cas` is the program the status line and the hooks will run.
pub fn run(paths: &Paths, cas: &Path) -> Result<Outcome> {
    let file = paths.claude_settings();
    let program = shell_quote(&cas.to_string_lossy());
    Ok(Outcome {
        status_line: settings::install_status_line(&file, &format!("{program} statusline"))?,
        hooks: settings::install_hooks(&file, &format!("{program} hook"))?,
        alias: settings::install_alias(&paths.zshrc())?,
    })
}

/// Whether any of the three is still missing. A status line or a `claude`
/// alias of the user's own counts as theirs to keep, not as missing.
pub fn pending(paths: &Paths) -> bool {
    let file = paths.claude_settings();
    !(settings::has_status_line(&file) && settings::has_hooks(&file) && settings::has_alias(&paths.zshrc()))
}

/// The welcome window has been answered once; it does not open by itself again.
pub fn welcomed(paths: &Paths) -> bool {
    paths.welcome_marker().exists()
}

pub fn mark_welcomed(paths: &Paths) {
    let marker = paths.welcome_marker();
    if let Some(parent) = marker.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(marker, "");
}

/// Register `program` to start at every login, through a per-user launchd job.
pub fn start_at_login(paths: &Paths, program: &Path) -> Result<()> {
    let plist = paths.launch_agent();
    let escaped = program.to_string_lossy().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let text = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{LAUNCH_AGENT_LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{escaped}</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>ProcessType</key>
    <string>Interactive</string>
</dict>
</plist>
"#
    );
    write_atomic(&plist, text.as_bytes()).with_context(|| format!("cannot write {}", plist.display()))
}

/// Quote `text` for a shell command line, only when it needs it.
pub fn shell_quote(text: &str) -> String {
    let plain = !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || "/._-+".contains(c));
    if plain {
        text.to_owned()
    } else {
        format!("'{}'", text.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_home(tag: &str) -> Paths {
        let home = std::env::temp_dir().join(format!("cas-setup-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(home.join(".claude")).unwrap();
        Paths::with_home(home)
    }

    #[test]
    fn a_fresh_home_is_pending_until_setup_has_run() {
        let paths = scratch_home("fresh");
        assert!(pending(&paths));

        let outcome = run(&paths, Path::new("/opt/homebrew/bin/cas")).unwrap();
        assert_eq!(outcome, Outcome { status_line: StatusLine::Installed, hooks: Hooks::Installed, alias: Alias::Installed });
        assert!(!pending(&paths));

        let again = run(&paths, Path::new("/opt/homebrew/bin/cas")).unwrap();
        assert_eq!(
            again,
            Outcome { status_line: StatusLine::AlreadyInstalled, hooks: Hooks::AlreadyInstalled, alias: Alias::AlreadyInstalled }
        );
    }

    #[test]
    fn what_the_user_set_up_themselves_is_not_pending() {
        let paths = scratch_home("own");
        fs::write(paths.claude_settings(), r#"{"statusLine": {"type": "command", "command": "my-line"}}"#).unwrap();
        fs::write(paths.zshrc(), "alias claude='claude --verbose'\n").unwrap();
        assert!(pending(&paths), "the hooks are still missing");

        let outcome = run(&paths, Path::new("/bin/cas")).unwrap();
        assert_eq!(outcome.status_line, StatusLine::OtherCommand("my-line".into()));
        assert_eq!(outcome.alias, Alias::OtherAlias("alias claude='claude --verbose'".into()));
        assert!(!pending(&paths));
    }

    #[test]
    fn hooks_from_an_install_in_another_place_count() {
        let paths = scratch_home("moved");
        run(&paths, Path::new("/Users/me/.cargo/bin/cas")).unwrap();
        assert!(!pending(&paths), "a cas elsewhere on the disk is still cas");
    }

    #[test]
    fn the_welcome_is_remembered() {
        let paths = scratch_home("welcome");
        assert!(!welcomed(&paths));
        mark_welcomed(&paths);
        assert!(welcomed(&paths));
    }

    #[test]
    fn quoting_only_when_needed() {
        assert_eq!(shell_quote("/opt/homebrew/bin/cas"), "/opt/homebrew/bin/cas");
        assert_eq!(shell_quote("/Users/a b/cas"), "'/Users/a b/cas'");
    }
}
