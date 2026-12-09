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
//!
//! That token lasts about eight hours, and only Claude Code renews it. An
//! account nobody has opened a session on since then cannot be asked about,
//! so for those cas has Claude Code itself do the renewing (`renew_expired`).

use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant, SystemTime};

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
    /// Anthropic allows only so many usage checks per account, and says
    /// when the next one may be made (seconds since the epoch).
    Limited(i64),
    /// The endpoint answered with this HTTP status.
    Refused(u16),
    /// No usable answer: offline, timed out, or a reply in an unknown shape.
    Unreachable,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failure::NoLogin => write!(f, "not signed in"),
            Failure::Expired => write!(f, "sign-in needs renewing: the menu bar app does that within minutes, or start a session on it"),
            Failure::Limited(until) => match crate::fmt::clock(*until) {
                Some(time) => write!(f, "Anthropic limits how often usage can be checked; next try at {time}"),
                None => write!(f, "Anthropic limits how often usage can be checked; trying again later"),
            },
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
    // Claude Code leaves the entry behind with the token blanked when the
    // account is signed out, or signed in through another app.
    let token = oauth.get("accessToken").and_then(Value::as_str).filter(|token| !token.is_empty()).ok_or(Failure::NoLogin)?;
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

/// How long to stay away after a "too many requests" that does not say.
const LIMITED_FOR: i64 = 15 * 60;

fn fetch(token: &str, now: i64, timeout: Duration) -> Result<String, Failure> {
    // The system curl, so there is no TLS stack to ship. Headers go in on
    // stdin: the token must not appear in the process list.
    let mut curl = Command::new("/usr/bin/curl")
        .args(["--silent", "--max-time", &timeout.as_secs().max(1).to_string()])
        .args(["--header", "@-", "--dump-header", "-", "--write-out", "\n%{http_code}", USAGE_URL])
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

    read_answer(&String::from_utf8_lossy(&output.stdout), now)
}

/// curl's output: the response headers, a blank line, the body, and on a
/// line of its own the status.
fn read_answer(text: &str, now: i64) -> Result<String, Failure> {
    let (answer, status) = text.rsplit_once('\n').ok_or(Failure::Unreachable)?;
    let (headers, body) = answer.rsplit_once("\r\n\r\n").unwrap_or(("", answer));
    match status.trim().parse::<u16>() {
        Ok(200) => Ok(body.to_owned()),
        Ok(401) => Err(Failure::Expired),
        Ok(429) => {
            let wait = headers
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(name, _)| name.eq_ignore_ascii_case("retry-after"))
                .and_then(|(_, seconds)| seconds.trim().parse::<i64>().ok())
                .filter(|seconds| *seconds > 0)
                .unwrap_or(LIMITED_FOR);
            Err(Failure::Limited(now + wait))
        }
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
    let asked = Asked::load(paths, &profile.name);
    if now < asked.not_before {
        return Err(Failure::Limited(asked.not_before));
    }
    Asked { at: now, not_before: 0 }.save(paths, &profile.name);
    let answer = fetch(&token, now, timeout);
    if let Err(Failure::Limited(until)) = answer {
        // Asking again before then only pushes that time further out.
        Asked { at: now, not_before: until }.save(paths, &profile.name);
    }
    let usage = parse_usage(&answer?, now).ok_or(Failure::Unreachable)?;
    state::store(paths, &profile.name, &usage).map_err(|_| Failure::Unreachable)?;
    Ok(usage)
}

/// The least time between two checks of one account, whoever asks: the menu
/// bar app, a launch and `cas list` all come through here, and Anthropic
/// shuts an account out for the best part of an hour after a handful of
/// checks in a few minutes.
const ASK_EVERY: i64 = 3 * 60;

/// When an account was last asked about, and until when Anthropic said not
/// to ask again.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Asked {
    at: i64,
    #[serde(default)]
    not_before: i64,
}

impl Asked {
    fn file(paths: &Paths, account: &str) -> PathBuf {
        paths.state_dir().join(format!("{account}.asked"))
    }

    fn load(paths: &Paths, account: &str) -> Self {
        fs::read_to_string(Self::file(paths, account))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn save(self, paths: &Paths, account: &str) {
        if let Ok(text) = serde_json::to_vec(&self) {
            let _ = crate::paths::write_atomic(&Self::file(paths, account), &text);
        }
    }

    /// Whether the account may be asked about at `now`.
    fn free_at(self, now: i64) -> bool {
        now >= self.not_before && now - self.at >= ASK_EVERY
    }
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
        // Asked a moment ago, with or without an answer: once is enough.
        .filter(|profile| {
            let asked = Asked::load(paths, &profile.name);
            asked.free_at(now) || now < asked.not_before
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

/// How long Claude Code gets to renew one sign-in. It starts up in full to
/// do it, which takes a while on a machine with a long history.
const RENEW_PATIENCE: Duration = Duration::from_secs(90);
/// How long to leave an account alone after asking Claude Code to renew it.
const RENEW_EVERY: Duration = Duration::from_secs(30 * 60);

/// For the accounts in `failures` whose sign-in has run out: have Claude
/// Code renew it, then ask Anthropic again. Returns what still fails.
///
/// Slow, a quarter of a minute per account and more, so it is for the
/// background and never for a launch that someone is waiting on.
pub fn renew_expired(
    paths: &Paths,
    config: &Config,
    failures: Vec<(String, Failure)>,
    timeout: Duration,
) -> Vec<(String, Failure)> {
    let expired = failures.iter().any(|(_, failure)| *failure == Failure::Expired);
    let Some(claude) = expired.then(claude_program).flatten() else {
        return failures;
    };
    failures
        .into_iter()
        .filter_map(|(name, failure)| {
            let profile = config.profiles().into_iter().find(|profile| profile.name == name);
            match (profile, &failure) {
                (Some(profile), Failure::Expired) if renewal_is_due(paths, &name, SystemTime::now()) => {
                    renew(&claude, &profile);
                    refresh(paths, &profile, unix_now(), timeout).err().map(|failure| (name, failure))
                }
                _ => Some((name, failure)),
            }
        })
        .collect()
}

/// Whether to ask Claude Code about this account now, noting that it was
/// asked: an account whose sign-in is gone for good would otherwise start
/// Claude Code again every few minutes.
fn renewal_is_due(paths: &Paths, account: &str, at: SystemTime) -> bool {
    let marker = paths.state_dir().join(format!("{account}.renew"));
    let recent = fs::metadata(&marker)
        .and_then(|file| file.modified())
        .is_ok_and(|asked| at.duration_since(asked).is_ok_and(|since| since < RENEW_EVERY));
    if recent {
        return false;
    }
    let _ = fs::create_dir_all(paths.state_dir());
    let _ = fs::write(&marker, b"");
    true
}

/// Start Claude Code on the account for a moment. Its usage view needs a
/// valid sign-in, so Claude Code renews the token and stores it the way it
/// always does; cas neither sees the refresh token used nor writes anything.
/// The command is answered by Claude Code itself: no message goes to Claude.
fn renew(claude: &Path, profile: &Profile) {
    let mut command = Command::new(claude);
    command
        .args(["--print", "/usage", "--no-session-persistence"])
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // Started from inside a Claude session, cas inherits settings meant for
    // that session, some of which replace the account's own sign-in.
    for (key, _) in std::env::vars_os() {
        let key_text = key.to_string_lossy();
        if key_text.starts_with("CLAUDE") || key_text.starts_with("ANTHROPIC_") {
            command.env_remove(&key);
        }
    }
    if let Some(dir) = &profile.dir {
        command.env("CLAUDE_CONFIG_DIR", dir);
    }
    if let Ok(child) = command.spawn() {
        wait(child, RENEW_PATIENCE);
    }
}

/// Where Claude Code is installed. The menu bar app is started by launchd
/// with a bare PATH, so the usual places are tried as well, and then the
/// PATH of the user's own shell.
fn claude_program() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let on_path = std::env::var_os("PATH").map(|path| std::env::split_paths(&path).collect::<Vec<_>>()).unwrap_or_default();
    let usual = [home.join(".local/bin"), home.join(".claude/local"), "/opt/homebrew/bin".into(), "/usr/local/bin".into()];
    on_path
        .into_iter()
        .chain(usual)
        .map(|dir| dir.join("claude"))
        .find(|program| program.is_file())
        .or_else(claude_from_shell)
}

fn claude_from_shell() -> Option<PathBuf> {
    // `whence -p` looks on PATH only: `claude` itself is an alias for cas.
    let mut shell = Command::new("/bin/zsh")
        .args(["-ilc", "whence -p claude"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut answer = shell.stdout.take()?;
    wait(shell, Duration::from_secs(10))?;
    let mut text = String::new();
    std::io::Read::read_to_string(&mut answer, &mut text).ok()?;
    text.lines().rev().map(|line| PathBuf::from(line.trim())).find(|program| program.is_absolute() && program.is_file())
}

/// Wait for `child`, and stop it once `patience` runs out.
fn wait(mut child: Child, patience: Duration) -> Option<ExitStatus> {
    let deadline = Instant::now() + patience;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(200)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

fn unix_now() -> i64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|since| since.as_secs() as i64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_renewal_is_asked_for_once_and_then_left_alone_for_a_while() {
        let home = std::env::temp_dir().join(format!("cas-renew-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let paths = Paths::with_home(&home);
        let now = SystemTime::now();
        assert!(renewal_is_due(&paths, "work", now));
        assert!(!renewal_is_due(&paths, "work", now + Duration::from_secs(60)));
        assert!(renewal_is_due(&paths, "other", now), "each account on its own");
        assert!(renewal_is_due(&paths, "work", now + RENEW_EVERY + Duration::from_secs(60)));
    }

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
        let blanked = r#"{"claudeAiOauth":{"accessToken":"","refreshToken":"","expiresAt":0}}"#;
        for entry in ["", "not json", "{}", r#"{"mcpOAuth":{}}"#, r#"{"claudeAiOauth":{}}"#, blanked] {
            assert_eq!(access_token(entry, 0), Err(Failure::NoLogin), "{entry:?}");
        }
    }

    #[test]
    fn the_answer_is_split_into_headers_body_and_status() {
        let ok = "HTTP/2 200 \r\ncontent-type: application/json\r\n\r\n{\"five_hour\":null}\n200";
        assert_eq!(read_answer(ok, 0).as_deref(), Ok("{\"five_hour\":null}"));
        assert_eq!(read_answer("{}\n200", 0).as_deref(), Ok("{}"), "an old curl that prints no headers");
        assert_eq!(read_answer("HTTP/2 401 \r\n\r\n{}\n401", 0), Err(Failure::Expired));
        assert_eq!(read_answer("HTTP/2 503 \r\n\r\n\n503", 0), Err(Failure::Refused(503)));
        assert_eq!(read_answer("\n000", 0), Err(Failure::Unreachable));
    }

    #[test]
    fn too_many_requests_says_when_to_come_back() {
        let limited = "HTTP/2 429 \r\nRetry-After: 3365\r\ncontent-type: application/json\r\n\r\n{\"error\":{}}\n429";
        assert_eq!(read_answer(limited, 1_000), Err(Failure::Limited(4_365)));
        assert_eq!(read_answer("HTTP/2 429 \r\n\r\n{}\n429", 1_000), Err(Failure::Limited(1_000 + LIMITED_FOR)));
    }

    #[test]
    fn an_account_is_not_asked_about_twice_in_a_row_or_while_shut_out() {
        let home = std::env::temp_dir().join(format!("cas-asked-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let paths = Paths::with_home(&home);
        assert!(Asked::load(&paths, "work").free_at(1_000), "never asked");

        Asked { at: 1_000, not_before: 0 }.save(&paths, "work");
        let asked = Asked::load(&paths, "work");
        assert!(!asked.free_at(1_000 + ASK_EVERY - 1));
        assert!(asked.free_at(1_000 + ASK_EVERY));

        Asked { at: 1_000, not_before: 5_000 }.save(&paths, "work");
        let asked = Asked::load(&paths, "work");
        assert!(!asked.free_at(4_999));
        assert!(asked.free_at(5_000));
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
