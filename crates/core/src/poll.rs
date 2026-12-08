//! Asking Anthropic how full an account is, for accounts no session on this
//! machine is reporting on.
//!
//! The status line only ever reports the account a session is running on.
//! When an account is also used elsewhere, the last number seen here goes
//! stale, and a stale number is what sends a new session to a full account.
//!
//! This is the one place cas reads a credential. It is on unless the user
//! turns it off (`cas poll off`). The access token Claude Code stored in the
//! Keychain is read, sent to api.anthropic.com and nowhere else, and never
//! written, logged or refreshed: refreshing would replace the token under
//! Claude Code and sign the account out.

use std::fmt;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use chrono::DateTime;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::paths::Paths;
use crate::profile::{Config, Profile};
use crate::state::{self, Usage, Window};

/// The endpoint Claude Code's own usage view reads. It is not documented, so
/// everything about the answer is treated as optional.
const USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// Nobody is signed in to the account on this machine.
    NoLogin,
    /// The stored access token has run out. Claude Code renews it the next
    /// time a session runs on the account.
    Expired,
    /// The endpoint answered with this HTTP status.
    Refused(u16),
    /// No usable answer: offline, timed out, or a reply in an unknown shape.
    Unreachable,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failure::NoLogin => write!(f, "not signed in"),
            Failure::Expired => write!(f, "sign-in needs renewing: start a session on it once"),
            Failure::Refused(status) => write!(f, "Anthropic answered {status}"),
            Failure::Unreachable => write!(f, "no answer from Anthropic"),
        }
    }
}

/// Name of the Keychain entry Claude Code keeps an account's login in: a
/// fixed name for `~/.claude`, and the same name with the first eight hex
/// digits of the SHA-256 of the folder path for any other config folder.
pub fn keychain_service(config_dir: Option<&Path>) -> String {
    const BASE: &str = "Claude Code-credentials";
    match config_dir {
        None => BASE.to_owned(),
        Some(dir) => {
            let digest = Sha256::digest(dir.to_string_lossy().as_bytes());
            let hex: String = digest.iter().take(4).map(|byte| format!("{byte:02x}")).collect();
            format!("{BASE}-{hex}")
        }
    }
}

/// The access token out of a Keychain entry's JSON, if it is still valid at `now`.
fn access_token(entry: &str, now: i64) -> Result<String, Failure> {
    let json: Value = serde_json::from_str(entry).map_err(|_| Failure::NoLogin)?;
    let oauth = json.get("claudeAiOauth").ok_or(Failure::NoLogin)?;
    let token = oauth.get("accessToken").and_then(Value::as_str).ok_or(Failure::NoLogin)?;
    // Milliseconds since the epoch. A missing expiry is left to the server to judge.
    let expires = oauth.get("expiresAt").and_then(Value::as_f64).map(|ms| (ms / 1000.0) as i64);
    match expires {
        Some(at) if at <= now => Err(Failure::Expired),
        _ => Ok(token.to_owned()),
    }
}

fn read_keychain(service: &str) -> Result<String, Failure> {
    // The same tool Claude Code stores the entry with, so macOS does not ask
    // the user to approve the read.
    let output = Command::new("/usr/bin/security")
        .args(["find-generic-password", "-s", service, "-w"])
        .stderr(Stdio::null())
        .output()
        .map_err(|_| Failure::NoLogin)?;
    if !output.status.success() {
        return Err(Failure::NoLogin);
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn fetch(token: &str, timeout: Duration) -> Result<String, Failure> {
    // The system curl, so there is no TLS stack to ship. Headers go in on
    // stdin: the token must not appear in the process list.
    let mut curl = Command::new("/usr/bin/curl")
        .args(["--silent", "--max-time", &timeout.as_secs().max(1).to_string()])
        .args(["--header", "@-", "--write-out", "\n%{http_code}", USAGE_URL])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| Failure::Unreachable)?;
    let headers = format!("Authorization: Bearer {token}\nanthropic-beta: oauth-2025-04-20\nUser-Agent: cas\n");
    curl.stdin
        .take()
        .ok_or(Failure::Unreachable)?
        .write_all(headers.as_bytes())
        .map_err(|_| Failure::Unreachable)?;
    let output = curl.wait_with_output().map_err(|_| Failure::Unreachable)?;

    let text = String::from_utf8_lossy(&output.stdout);
    let (body, status) = text.rsplit_once('\n').ok_or(Failure::Unreachable)?;
    match status.trim().parse::<u16>() {
        Ok(200) => Ok(body.to_owned()),
        Ok(401) => Err(Failure::Expired),
        // curl reports 000 when it never got a response.
        Ok(0) | Err(_) => Err(Failure::Unreachable),
        Ok(other) => Err(Failure::Refused(other)),
    }
}

/// The two windows out of the endpoint's answer. A window the answer leaves
/// out or sets to null is not running: nothing has been used in it.
fn parse_usage(body: &str, now: i64) -> Option<Usage> {
    let json: Value = serde_json::from_str(body).ok()?;
    let window = |key: &str| {
        let window = json.get(key)?;
        Some(Window {
            used_percentage: window.get("utilization")?.as_f64()?,
            resets_at: window
                .get("resets_at")
                .and_then(Value::as_str)
                .and_then(|text| DateTime::parse_from_rfc3339(text).ok())
                .map(|time| time.timestamp()),
        })
    };
    // An answer with neither key at all is not the shape this code knows.
    if json.get("five_hour").is_none() && json.get("seven_day").is_none() {
        return None;
    }
    Some(Usage { five_hour: window("five_hour"), seven_day: window("seven_day"), updated_at: now })
}

/// Ask Anthropic for one account's usage and record it.
pub fn refresh(paths: &Paths, profile: &Profile, now: i64, timeout: Duration) -> Result<Usage, Failure> {
    let entry = read_keychain(&keychain_service(profile.dir.as_deref()))?;
    let token = access_token(&entry, now)?;
    let usage = parse_usage(&fetch(&token, timeout)?, now).ok_or(Failure::Unreachable)?;
    state::store(paths, &profile.name, &usage).map_err(|_| Failure::Unreachable)?;
    Ok(usage)
}

/// Refresh every signed-in account whose recorded usage is older than
/// `max_age`, all at once. Returns the accounts that could not be refreshed.
/// An account a session is running on is fresh already and is not asked about.
pub fn refresh_stale(
    paths: &Paths,
    config: &Config,
    now: i64,
    max_age: Duration,
    timeout: Duration,
) -> Vec<(String, Failure)> {
    let stale: Vec<Profile> = config
        .profiles()
        .into_iter()
        .filter(|profile| profile.account(paths).is_some())
        .filter(|profile| {
            state::load(paths, &profile.name)
                .is_none_or(|usage| now - usage.updated_at > max_age.as_secs() as i64)
        })
        .collect();

    std::thread::scope(|scope| {
        let asked: Vec<_> = stale
            .iter()
            .map(|profile| (profile, scope.spawn(|| refresh(paths, profile, now, timeout))))
            .collect();
        asked
            .into_iter()
            .filter_map(|(profile, answer)| match answer.join() {
                Ok(Ok(_)) => None,
                Ok(Err(failure)) => Some((profile.name.clone(), failure)),
                Err(_) => Some((profile.name.clone(), Failure::Unreachable)),
            })
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keychain_entry_is_named_after_the_config_folder() {
        assert_eq!(keychain_service(None), "Claude Code-credentials");
        assert_eq!(
            keychain_service(Some(Path::new("/home/u/.claude-accounts/work"))),
            "Claude Code-credentials-3ef37951"
        );
    }

    #[test]
    fn token_is_used_only_while_it_is_valid() {
        let entry = |expires_ms: i64| {
            format!(r#"{{"claudeAiOauth":{{"accessToken":"tok","refreshToken":"r","expiresAt":{expires_ms}}}}}"#)
        };
        assert_eq!(access_token(&entry(2_000_000), 1_000).as_deref(), Ok("tok"));
        assert_eq!(access_token(&entry(1_000_000), 1_000), Err(Failure::Expired));
        assert_eq!(access_token(&entry(999_000), 1_000), Err(Failure::Expired));
        assert_eq!(access_token(r#"{"claudeAiOauth":{"accessToken":"tok"}}"#, 1_000).as_deref(), Ok("tok"));
    }

    #[test]
    fn an_entry_without_a_login_is_not_a_login() {
        for entry in ["", "not json", "{}", r#"{"mcpOAuth":{}}"#, r#"{"claudeAiOauth":{}}"#] {
            assert_eq!(access_token(entry, 0), Err(Failure::NoLogin), "{entry:?}");
        }
    }

    #[test]
    fn usage_answer_is_read_into_both_windows() {
        let body = r#"{
            "five_hour": {"utilization": 12.5, "resets_at": "2026-12-01T19:00:00.258523+00:00", "limit_dollars": null},
            "seven_day": {"utilization": 48.0, "resets_at": "2026-12-04T22:00:00.717673+00:00"},
            "seven_day_opus": null, "extra_usage": {"is_enabled": false}
        }"#;
        let usage = parse_usage(body, 77).unwrap();
        assert_eq!(usage.five_hour, Some(Window { used_percentage: 12.5, resets_at: Some(1_796_151_600) }));
        assert_eq!(usage.seven_day, Some(Window { used_percentage: 48.0, resets_at: Some(1_796_421_600) }));
        assert_eq!(usage.updated_at, 77);
    }

    #[test]
    fn a_window_that_is_not_running_is_absent_not_an_error() {
        let usage = parse_usage(r#"{"five_hour": null, "seven_day": {"utilization": 48.0, "resets_at": null}}"#, 1).unwrap();
        assert_eq!(usage.five_hour, None);
        assert_eq!(usage.seven_day, Some(Window { used_percentage: 48.0, resets_at: None }));
    }

    #[test]
    fn an_answer_in_an_unknown_shape_is_not_recorded() {
        for body in ["", "<html>", "{}", r#"{"error": {"type": "rate_limit_error"}}"#] {
            assert_eq!(parse_usage(body, 1), None, "{body:?}");
        }
    }
}
