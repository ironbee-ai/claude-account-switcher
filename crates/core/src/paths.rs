use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

pub const LAUNCH_AGENT_LABEL: &str = "dev.cas.menubar";

/// Every location `cas` touches, derived from the home directory so tests can
/// point the whole tool at a throwaway folder.
#[derive(Debug, Clone)]
pub struct Paths {
    home: PathBuf,
}

impl Paths {
    pub fn from_env() -> Result<Self> {
        let home = std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .context("HOME is not set")?;
        Ok(Self { home: home.into() })
    }

    pub fn with_home(home: impl Into<PathBuf>) -> Self {
        Self { home: home.into() }
    }

    fn cas_dir(&self) -> PathBuf {
        self.home.join(".config").join("cas")
    }

    pub fn config_file(&self) -> PathBuf {
        self.cas_dir().join("profiles.toml")
    }

    pub fn state_dir(&self) -> PathBuf {
        self.cas_dir().join("state")
    }

    /// A Claude Code config folder holding a second sign-in for the default
    /// account, used only to read its limits. The Claude desktop app runs its
    /// sessions in `~/.claude` and clears the terminal sign-in stored for it.
    pub fn watch_dir(&self) -> PathBuf {
        self.cas_dir().join("watch")
    }

    /// Requests from hooks to the `cas run` supervising their session.
    pub fn run_dir(&self) -> PathBuf {
        self.cas_dir().join("run")
    }

    /// Parent of the per-account `CLAUDE_CONFIG_DIR` folders.
    pub fn accounts_dir(&self) -> PathBuf {
        self.home.join(".claude-accounts")
    }

    /// Claude Code's own config folder; the `default` account and the source
    /// of everything the other accounts share.
    pub fn default_claude_dir(&self) -> PathBuf {
        self.home.join(".claude")
    }

    /// Claude Code's user settings: the status line and the hooks live here.
    pub fn claude_settings(&self) -> PathBuf {
        self.default_claude_dir().join("settings.json")
    }

    /// Exists once the welcome window has been answered.
    pub fn welcome_marker(&self) -> PathBuf {
        self.cas_dir().join("welcomed")
    }

    pub fn default_claude_json(&self) -> PathBuf {
        self.home.join(".claude.json")
    }

    /// Script the menu bar app hands to Terminal for steps that need a
    /// terminal, such as signing in.
    pub fn action_script(&self) -> PathBuf {
        self.cas_dir().join("action.command")
    }

    /// Per-user launchd job that starts the menu bar app at login.
    pub fn launch_agent(&self) -> PathBuf {
        self.home
            .join("Library")
            .join("LaunchAgents")
            .join(format!("{LAUNCH_AGENT_LABEL}.plist"))
    }

    /// Startup file of interactive zsh, the default shell on macOS.
    pub fn zshrc(&self) -> PathBuf {
        self.home.join(".zshrc")
    }
}

/// Write through a sibling temp file so a concurrent reader never sees a
/// half-written file (several Claude sessions refresh their status line at once).
/// A file that already exists keeps its permissions: the rename would
/// otherwise swap an owner-only `settings.json` for a world-readable one.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".tmp.{}", std::process::id()));
    let tmp = PathBuf::from(tmp);

    let replace = || -> io::Result<()> {
        fs::write(&tmp, bytes)?;
        match fs::metadata(path) {
            Ok(existing) => fs::set_permissions(&tmp, existing.permissions())?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        fs::rename(&tmp, path)
    };
    replace().inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn replacing_a_file_keeps_its_permissions() {
        let dir = std::env::temp_dir().join(format!("cas-paths-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("settings.json");
        fs::write(&file, "old").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();

        write_atomic(&file, b"new").unwrap();

        assert_eq!(fs::read_to_string(&file).unwrap(), "new");
        assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "no temp file left behind");
        fs::remove_dir_all(dir).unwrap();
    }
}
