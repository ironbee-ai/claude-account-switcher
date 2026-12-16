use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::paths::{write_atomic, Paths};

/// The account that lives in `~/.claude` and runs without `CLAUDE_CONFIG_DIR`.
pub const DEFAULT: &str = "default";

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Config {
    /// Account that `cas run` launches. Missing means `default`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
    /// Leave a nearly full account for the next one when starting Claude. Missing means on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto: Option<bool>,
    /// Ask which account to use when Claude is started from a terminal. Missing means on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<bool>,
    /// Ask Anthropic for the usage of accounts no session here is reporting
    /// on. Reads the stored sign-in. Missing means on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll: Option<bool>,
    /// Percentage at which an account counts as nearly full. Missing means 90.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threshold: Option<f64>,
    #[serde(default, rename = "profile", skip_serializing_if = "Vec::is_empty")]
    entries: Vec<Entry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Entry {
    name: String,
    dir: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    /// `None` for the default account, which uses `~/.claude`.
    pub dir: Option<PathBuf>,
}

/// What Claude Code recorded about the signed-in user. Not a credential.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub email: String,
    pub plan: Option<String>,
    /// The user, and the organization the sign-in is for. One address can
    /// hold a personal plan and a seat in an organization, each with a limit
    /// of its own, so the address alone does not say which account this is.
    pub user: Option<String>,
    pub organization: Option<String>,
    pub organization_name: Option<String>,
}

impl Account {
    /// Whether both are the same sign-in, and so share one limit.
    pub fn same_as(&self, other: &Account) -> bool {
        match (&self.user, &other.user) {
            (Some(mine), Some(theirs)) => mine == theirs && self.organization == other.organization,
            // An older Claude Code recorded no ids: the address is all there is.
            _ => self.email == other.email,
        }
    }
}

impl Config {
    pub fn load(paths: &Paths) -> Result<Self> {
        let file = paths.config_file();
        match fs::read_to_string(&file) {
            Ok(text) => toml::from_str(&text).with_context(|| format!("invalid {}", file.display())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("cannot read {}", file.display())),
        }
    }

    pub fn save(&self, paths: &Paths) -> Result<()> {
        let file = paths.config_file();
        let text = toml::to_string_pretty(self)?;
        write_atomic(&file, text.as_bytes())
            .with_context(|| format!("cannot write {}", file.display()))
    }

    pub fn auto_switch(&self) -> bool {
        self.auto.unwrap_or(true)
    }

    pub fn ask_at_start(&self) -> bool {
        self.ask.unwrap_or(true)
    }

    pub fn polls_accounts(&self) -> bool {
        self.poll.unwrap_or(true)
    }

    pub fn threshold(&self) -> f64 {
        self.threshold
            .filter(|t| (1.0..=100.0).contains(t))
            .unwrap_or(crate::select::DEFAULT_THRESHOLD)
    }

    /// A name for the next account that is not taken yet: account1, account2, …
    pub fn free_name(&self) -> String {
        let taken = self.profiles();
        (1..)
            .map(|n| format!("account{n}"))
            .find(|name| taken.iter().all(|p| p.name != *name))
            .expect("unbounded range")
    }

    /// All accounts, `default` first, then in the order they were added.
    pub fn profiles(&self) -> Vec<Profile> {
        let mut all = vec![Profile { name: DEFAULT.into(), dir: None }];
        all.extend(self.entries.iter().map(|e| Profile {
            name: e.name.clone(),
            dir: Some(e.dir.clone()),
        }));
        all
    }

    pub fn find(&self, name: &str) -> Result<Profile> {
        self.profiles()
            .into_iter()
            .find(|p| p.name == name)
            .with_context(|| format!("no account named '{name}' (see `cas list`)"))
    }

    /// The account `cas run` launches; falls back to `default` if the saved
    /// one was removed by hand.
    pub fn current_profile(&self) -> Profile {
        self.current
            .as_deref()
            .and_then(|name| self.find(name).ok())
            .unwrap_or(Profile { name: DEFAULT.into(), dir: None })
    }

    pub fn add(&mut self, paths: &Paths, name: &str) -> Result<Profile> {
        validate_name(name)?;
        if self.entries.iter().any(|e| e.name == name) {
            bail!("account '{name}' already exists");
        }
        let dir = paths.accounts_dir().join(name);
        self.entries.push(Entry { name: name.into(), dir: dir.clone() });
        Ok(Profile { name: name.into(), dir: Some(dir) })
    }

    pub fn remove(&mut self, name: &str) -> Result<Profile> {
        if name == DEFAULT {
            bail!("the default account (~/.claude) cannot be removed");
        }
        let index = self
            .entries
            .iter()
            .position(|e| e.name == name)
            .with_context(|| format!("no account named '{name}'"))?;
        let entry = self.entries.remove(index);
        if self.current.as_deref() == Some(name) {
            self.current = None;
        }
        Ok(Profile { name: entry.name, dir: Some(entry.dir) })
    }

    /// Give an account another name. Its folder, and so its sign-in, stay
    /// where they are.
    pub fn rename(&mut self, old: &str, new: &str) -> Result<()> {
        if old == DEFAULT {
            bail!("the default account (~/.claude) cannot be renamed");
        }
        validate_name(new)?;
        if self.entries.iter().any(|e| e.name == new) {
            bail!("account '{new}' already exists");
        }
        let entry = self
            .entries
            .iter_mut()
            .find(|e| e.name == old)
            .with_context(|| format!("no account named '{old}'"))?;
        entry.name = new.to_owned();
        if self.current.as_deref() == Some(old) {
            self.current = Some(new.to_owned());
        }
        Ok(())
    }

    /// Map the `CLAUDE_CONFIG_DIR` a Claude session runs with back to an account.
    pub fn by_config_dir(&self, paths: &Paths, config_dir: Option<&Path>) -> Option<Profile> {
        let Some(wanted) = config_dir else {
            return self.find(DEFAULT).ok();
        };
        let wanted = canonical(wanted);
        self.profiles()
            .into_iter()
            .find(|p| canonical(&p.config_dir(paths)) == wanted)
    }
}

impl Profile {
    pub fn is_default(&self) -> bool {
        self.dir.is_none()
    }

    pub fn config_dir(&self, paths: &Paths) -> PathBuf {
        self.dir.clone().unwrap_or_else(|| paths.default_claude_dir())
    }

    /// Claude Code keeps `.claude.json` in the home folder for the default
    /// account and inside the config folder for every other one.
    pub fn claude_json(&self, paths: &Paths) -> PathBuf {
        match &self.dir {
            None => paths.default_claude_json(),
            Some(dir) => dir.join(".claude.json"),
        }
    }

    /// The account's name with the address it is signed in as.
    pub fn who(&self, paths: &Paths) -> String {
        let account = self.account(paths);
        crate::fmt::who(&self.name, account.as_ref().map(|a| a.email.as_str()))
    }

    /// Who is signed in, or `None` when nobody has logged in to this account yet.
    pub fn account(&self, paths: &Paths) -> Option<Account> {
        Account::recorded_in(&self.claude_json(paths))
    }

    /// The folder of the sign-in kept apart for reading this account's
    /// limits. Only the default account has one.
    pub fn watch_dir(&self, paths: &Paths) -> Option<PathBuf> {
        self.is_default().then(|| paths.watch_dir())
    }

    /// Who that sign-in is for, when there is one.
    pub fn watcher(&self, paths: &Paths) -> Option<Account> {
        Account::recorded_in(&self.watch_dir(paths)?.join(".claude.json"))
    }
}

impl Account {
    /// What a Claude Code `.claude.json` says about who is signed in.
    fn recorded_in(file: &Path) -> Option<Self> {
        let text = fs::read_to_string(file).ok()?;
        let json: serde_json::Value = serde_json::from_str(&text).ok()?;
        let oauth = json.get("oauthAccount")?;
        let field = |key: &str| oauth.get(key).and_then(|v| v.as_str()).map(str::to_owned);
        Some(Account {
            email: field("emailAddress")?,
            plan: field("planDisplayName").or_else(|| field("organizationRateLimitTier")),
            user: field("accountUuid"),
            organization: field("organizationUuid"),
            organization_name: field("organizationName"),
        })
    }
}

fn validate_name(name: &str) -> Result<()> {
    let ok = !name.is_empty()
        && name.len() <= 32
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        && !name.starts_with('-');
    if !ok {
        bail!("account names use letters, digits, '-' and '_' (max 32 characters)");
    }
    if name == DEFAULT {
        bail!("'default' is reserved for the account in ~/.claude");
    }
    Ok(())
}

fn canonical(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_bad_names() {
        for bad in ["", "default", "a b", "../x", "-x", "a/b", &"x".repeat(33)] {
            assert!(validate_name(bad).is_err(), "{bad:?} should be rejected");
        }
        for good in ["work", "hesap-2", "ali_max"] {
            assert!(validate_name(good).is_ok(), "{good:?} should be accepted");
        }
    }

    #[test]
    fn add_remove_and_current() {
        let paths = Paths::with_home("/home/u");
        let mut config = Config::default();
        assert_eq!(config.current_profile().name, DEFAULT);

        let added = config.add(&paths, "work").unwrap();
        assert_eq!(added.dir.as_deref(), Some(Path::new("/home/u/.claude-accounts/work")));
        assert!(config.add(&paths, "work").is_err());

        config.current = Some("work".into());
        assert_eq!(config.current_profile().name, "work");

        config.remove("work").unwrap();
        assert_eq!(config.current, None);
        assert!(config.remove(DEFAULT).is_err());
    }

    #[test]
    fn free_name_skips_taken_ones() {
        let paths = Paths::with_home("/home/u");
        let mut config = Config::default();
        assert_eq!(config.free_name(), "account1");
        config.add(&paths, "account1").unwrap();
        config.add(&paths, "work").unwrap();
        assert_eq!(config.free_name(), "account2");
    }

    #[test]
    fn renaming_keeps_the_folder_and_the_preference() {
        let paths = Paths::with_home("/home/u");
        let mut config = Config::default();
        config.add(&paths, "account2").unwrap();
        config.add(&paths, "work").unwrap();
        config.current = Some("account2".into());

        config.rename("account2", "account1").unwrap();
        let renamed = config.find("account1").unwrap();
        assert_eq!(renamed.dir.as_deref(), Some(Path::new("/home/u/.claude-accounts/account2")));
        assert_eq!(config.current.as_deref(), Some("account1"));
        assert!(config.find("account2").is_err());

        assert!(config.rename("account1", "work").is_err(), "the name is taken");
        assert!(config.rename("default", "main").is_err());
        assert!(config.rename("work", "default").is_err());
        assert!(config.rename("nobody", "somebody").is_err());
    }

    #[test]
    fn the_same_sign_in_is_the_same_user_in_the_same_organization() {
        let sign_in = |email: &str, user: Option<&str>, organization: Option<&str>| Account {
            email: email.into(),
            plan: None,
            user: user.map(str::to_owned),
            organization: organization.map(str::to_owned),
            organization_name: None,
        };
        let personal = sign_in("me@example.com", Some("u1"), Some("own"));
        assert!(personal.same_as(&sign_in("me@example.com", Some("u1"), Some("own"))));
        assert!(!personal.same_as(&sign_in("me@example.com", Some("u1"), Some("team"))), "a seat in an organization");
        assert!(!personal.same_as(&sign_in("me@example.com", Some("u2"), Some("own"))));
        // Without ids the address decides.
        assert!(personal.same_as(&sign_in("me@example.com", None, None)));
        assert!(!personal.same_as(&sign_in("you@example.com", None, None)));
    }

    #[test]
    fn auto_and_threshold_defaults() {
        let mut config = Config::default();
        assert!(config.auto_switch());
        assert!(config.ask_at_start());
        assert!(config.polls_accounts());
        assert_eq!(config.threshold(), 90.0);
        config.threshold = Some(250.0);
        assert_eq!(config.threshold(), 90.0, "out-of-range values are ignored");
        config.threshold = Some(80.0);
        config.auto = Some(false);
        config.ask = Some(false);
        let back: Config = toml::from_str(&toml::to_string_pretty(&config).unwrap()).unwrap();
        assert!(!back.auto_switch());
        assert!(!back.ask_at_start());
        assert_eq!(back.threshold(), 80.0);
    }

    #[test]
    fn config_round_trips_through_toml() {
        let paths = Paths::with_home("/home/u");
        let mut config = Config::default();
        config.add(&paths, "a").unwrap();
        config.add(&paths, "b").unwrap();
        config.current = Some("b".into());
        let back: Config = toml::from_str(&toml::to_string_pretty(&config).unwrap()).unwrap();
        let names: Vec<_> = back.profiles().into_iter().map(|p| p.name).collect();
        assert_eq!(names, ["default", "a", "b"]);
        assert_eq!(back.current_profile().name, "b");
    }

    #[test]
    fn maps_config_dir_to_profile() {
        let paths = Paths::with_home("/home/u");
        let mut config = Config::default();
        config.add(&paths, "work").unwrap();
        let by = |dir: Option<&str>| {
            config.by_config_dir(&paths, dir.map(Path::new)).map(|p| p.name)
        };
        assert_eq!(by(None).as_deref(), Some(DEFAULT));
        assert_eq!(by(Some("/home/u/.claude")).as_deref(), Some(DEFAULT));
        assert_eq!(by(Some("/home/u/.claude-accounts/work")).as_deref(), Some("work"));
        assert_eq!(by(Some("/somewhere/else")), None);
    }
}
