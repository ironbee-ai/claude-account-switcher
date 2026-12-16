use std::fs;
use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::paths::{write_atomic, Paths};

/// One rate-limit window as Claude Code reports it to status line commands.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Window {
    /// 0–100.
    pub used_percentage: f64,
    /// Unix seconds. Absent when Claude Code did not send one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<i64>,
}

/// A weekly limit that counts the use of one model only, next to the one for
/// all of them. Claude Code does not report these to status line commands;
/// they come from asking Anthropic.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Scoped {
    /// The model as Anthropic names it, e.g. `Fable`.
    pub model: String,
    #[serde(flatten)]
    pub window: Window,
}

/// The last usage an account reported. One file per account, so sessions on
/// different accounts never overwrite each other.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub five_hour: Option<Window>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seven_day: Option<Window>,
    /// The fullest weekly limit for a single model, when the plan has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scoped: Option<Scoped>,
    /// Unix seconds of the report this came from.
    pub updated_at: i64,
}

/// How long "nothing used, no window running" is believed without a newer reading.
const IDLE_TRUSTED_FOR: i64 = 60 * 60;

impl Window {
    fn parse(value: &Value) -> Option<Self> {
        Some(Self {
            used_percentage: value.get("used_percentage")?.as_f64()?,
            resets_at: value.get("resets_at").and_then(Value::as_f64).map(|t| t as i64),
        })
    }

    /// A window whose reset time has passed says nothing any more: it was
    /// emptied then, and what has been used since is not known here. Nor
    /// does one that was not running when last seen, once that is a while
    /// ago: it may have started since.
    fn at(self, now: i64, seen: i64) -> Option<Self> {
        match self.resets_at {
            Some(reset) if reset <= now => None,
            None if now - seen > IDLE_TRUSTED_FOR => None,
            _ => Some(self),
        }
    }
}

impl Usage {
    /// The stored numbers as they stand at `now`.
    pub fn at(&self, now: i64) -> Self {
        Self {
            five_hour: self.five_hour.and_then(|w| w.at(now, self.updated_at)),
            seven_day: self.seven_day.and_then(|w| w.at(now, self.updated_at)),
            scoped: self.scoped.clone().filter(|scoped| scoped.window.at(now, self.updated_at).is_some()),
            updated_at: self.updated_at,
        }
    }

    /// Fold a status line report in. Claude Code may omit either window, so a
    /// missing one keeps its previous value instead of being forgotten.
    /// Returns false when the report carries no rate-limit data at all.
    /// Every limit there is a reading for.
    pub fn windows(&self) -> impl Iterator<Item = Window> + '_ {
        [self.five_hour, self.seven_day].into_iter().flatten().chain(self.scoped.iter().map(|scoped| scoped.window))
    }

    fn merge(&mut self, statusline_input: &Value, now: i64) -> bool {
        let Some(limits) = statusline_input.get("rate_limits") else {
            return false;
        };
        let five = limits.get("five_hour").and_then(Window::parse);
        let seven = limits.get("seven_day").and_then(Window::parse);
        if five.is_none() && seven.is_none() {
            return false;
        }
        self.five_hour = five.or(self.five_hour);
        self.seven_day = seven.or(self.seven_day);
        self.updated_at = now;
        true
    }
}

fn file(paths: &Paths, account: &str) -> PathBuf {
    paths.state_dir().join(format!("{account}.json"))
}

pub fn load(paths: &Paths, account: &str) -> Option<Usage> {
    let text = fs::read_to_string(file(paths, account)).ok()?;
    serde_json::from_str(&text).ok()
}

/// Record what a status line report says about `account` and return the
/// account's usage afterwards (unchanged when the report had no limits in it).
pub fn record(paths: &Paths, account: &str, statusline_input: &Value, now: i64) -> io::Result<Option<Usage>> {
    let mut usage = load(paths, account).unwrap_or_default();
    if usage.merge(statusline_input, now) {
        let text = serde_json::to_vec_pretty(&usage)?;
        write_atomic(&file(paths, account), &text)?;
        return Ok(Some(usage));
    }
    Ok(load(paths, account))
}

/// Replace what is recorded for `account` with a complete, fresh reading.
pub fn store(paths: &Paths, account: &str, usage: &Usage) -> io::Result<()> {
    write_atomic(&file(paths, account), &serde_json::to_vec_pretty(usage)?)
}

/// Carry what is known about an account over to its new name.
pub fn rename(paths: &Paths, old: &str, new: &str) {
    let _ = fs::rename(file(paths, old), file(paths, new));
}

pub fn forget(paths: &Paths, account: &str) {
    let _ = fs::remove_file(file(paths, account));
    for mark in ["renew", "asked", "sign-in"] {
        let _ = fs::remove_file(paths.state_dir().join(format!("{account}.{mark}")));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn merge_reads_both_windows() {
        let mut usage = Usage::default();
        let input = json!({"rate_limits": {
            "five_hour": {"used_percentage": 42.5, "resets_at": 2000},
            "seven_day": {"used_percentage": 18, "resets_at": 9000}
        }});
        assert!(usage.merge(&input, 1000));
        assert_eq!(usage.five_hour, Some(Window { used_percentage: 42.5, resets_at: Some(2000) }));
        assert_eq!(usage.seven_day, Some(Window { used_percentage: 18.0, resets_at: Some(9000) }));
        assert_eq!(usage.updated_at, 1000);
    }

    #[test]
    fn missing_window_keeps_the_previous_value() {
        let mut usage = Usage::default();
        usage.merge(&json!({"rate_limits": {"seven_day": {"used_percentage": 30, "resets_at": 9000}}}), 1);
        usage.merge(&json!({"rate_limits": {"five_hour": {"used_percentage": 5, "resets_at": 2000}}}), 2);
        assert_eq!(usage.seven_day.unwrap().used_percentage, 30.0);
        assert_eq!(usage.five_hour.unwrap().used_percentage, 5.0);
    }

    #[test]
    fn report_without_limits_changes_nothing() {
        let mut usage = Usage { updated_at: 7, ..Usage::default() };
        assert!(!usage.merge(&json!({"model": {"display_name": "x"}}), 99));
        assert!(!usage.merge(&json!({"rate_limits": {}}), 99));
        assert_eq!(usage.updated_at, 7);
    }

    #[test]
    fn a_window_says_nothing_once_its_reset_has_passed() {
        let usage = Usage {
            five_hour: Some(Window { used_percentage: 95.0, resets_at: Some(2000) }),
            seven_day: Some(Window { used_percentage: 60.0, resets_at: Some(9000) }),
            scoped: Some(Scoped { model: "Fable".into(), window: Window { used_percentage: 70.0, resets_at: Some(9000) } }),
            updated_at: 1000,
        };
        assert_eq!(usage.at(1999).five_hour.unwrap().used_percentage, 95.0);
        let later = usage.at(2000);
        assert_eq!(later.five_hour, None, "emptied then, and unknown since");
        assert_eq!(later.seven_day.unwrap().used_percentage, 60.0);
        assert_eq!(later.windows().count(), 2, "the week and the one model's week");
        assert_eq!(usage.at(9000).scoped, None);

        let idle = Usage { five_hour: Some(Window { used_percentage: 0.0, resets_at: None }), seven_day: None, scoped: None, updated_at: 1000 };
        assert!(idle.at(1000 + IDLE_TRUSTED_FOR).five_hour.is_some());
        assert_eq!(idle.at(1001 + IDLE_TRUSTED_FOR).five_hour, None, "it may have started since");
    }

    #[test]
    fn record_persists_per_account() {
        let home = std::env::temp_dir().join(format!("cas-state-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let paths = Paths::with_home(&home);
        let input = json!({"rate_limits": {"five_hour": {"used_percentage": 10, "resets_at": 500}}});

        assert_eq!(record(&paths, "a", &json!({}), 1).unwrap(), None);
        let saved = record(&paths, "a", &input, 2).unwrap().unwrap();
        assert_eq!(load(&paths, "a"), Some(saved));
        assert_eq!(load(&paths, "b"), None);

        forget(&paths, "a");
        assert_eq!(load(&paths, "a"), None);
        fs::remove_dir_all(home).unwrap();
    }
}
