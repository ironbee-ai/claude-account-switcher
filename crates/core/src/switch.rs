//! Moving an open session to another account without the user doing anything.
//!
//! A running Claude Code process cannot change account, so the move is a
//! restart: at the end of a turn a hook (`cas hook`) leaves a request, and
//! the `cas run` that started the session closes Claude and reopens the same
//! conversation on the next account with `--resume`.

use std::fs;
use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::paths::{write_atomic, Paths};

/// Environment variable through which `cas run` tells the hooks of the
/// session it started where to leave their requests.
pub const RUN_ID_VAR: &str = "CAS_RUN_ID";

/// Set for a session started on an account the user named: its hooks then
/// leave it where it is, and only a request made by hand moves it.
pub const MANUAL_ONLY_VAR: &str = "CAS_MANUAL_ONLY";

/// Sent as the next message after a move caused by a limit error, because
/// that turn ended without an answer.
pub const CONTINUE_PROMPT: &str = "Continue from where you left off.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// The turn finished normally and the account is at or over the threshold.
    Threshold,
    /// The turn ended in a rate-limit error.
    RateLimit,
    /// The user asked for it from inside the session (`!cas next`).
    Manual,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    /// Conversation to reopen.
    pub session_id: String,
    /// Account the session was running on when the request was made.
    pub account: String,
    pub reason: Reason,
    /// Account to move to, when the user chose one. Automatic moves leave
    /// the choice to the supervisor, which knows which accounts to avoid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
}

/// What a Stop or StopFailure hook event calls for, given how full the
/// session's account is (`used`, 0–100).
pub fn request(event: &Value, account: &str, used: f64, threshold: f64) -> Option<Request> {
    let text = |key: &str| event.get(key).and_then(Value::as_str);
    let reason = match text("hook_event_name")? {
        "StopFailure" if text("error") == Some("rate_limit") => Reason::RateLimit,
        "Stop" => {
            // Restarting would kill work Claude left running in the background.
            let busy = event
                .get("background_tasks")
                .and_then(Value::as_array)
                .is_some_and(|tasks| !tasks.is_empty());
            if busy || used < threshold {
                return None;
            }
            Reason::Threshold
        }
        _ => return None,
    };
    Some(Request {
        session_id: text("session_id")?.to_owned(),
        account: account.to_owned(),
        reason,
        to: None,
    })
}

/// A run id names files, and reaches the hook through the environment: only
/// the digits of a process id are accepted.
fn run_file(paths: &Paths, run_id: &str, extension: &str) -> Option<PathBuf> {
    let valid = !run_id.is_empty() && run_id.len() <= 10 && run_id.bytes().all(|b| b.is_ascii_digit());
    valid.then(|| paths.run_dir().join(format!("{run_id}.{extension}")))
}

fn file(paths: &Paths, run_id: &str) -> Option<PathBuf> {
    run_file(paths, run_id, "json")
}

/// Remember which conversation a supervised session is showing. The status
/// line reports it on every refresh; a request made by hand needs it, because
/// unlike a hook it is not told.
pub fn note_session(paths: &Paths, run_id: &str, session_id: &str) -> io::Result<()> {
    let Some(file) = run_file(paths, run_id, "session") else {
        return Ok(());
    };
    // The status line refreshes several times a second; write only on change.
    if fs::read_to_string(&file).is_ok_and(|known| known == session_id) {
        return Ok(());
    }
    write_atomic(&file, session_id.as_bytes())
}

pub fn session_of(paths: &Paths, run_id: &str) -> Option<String> {
    let id = fs::read_to_string(run_file(paths, run_id, "session")?).ok()?;
    (!id.trim().is_empty()).then(|| id.trim().to_owned())
}

/// Remove everything a finished `cas run` left behind.
pub fn forget_run(paths: &Paths, run_id: &str) {
    for extension in ["json", "session"] {
        if let Some(file) = run_file(paths, run_id, extension) {
            let _ = fs::remove_file(file);
        }
    }
}

/// Leave a request for the `cas run` with this id. Silently does nothing for
/// an id that is not one of ours.
pub fn leave(paths: &Paths, run_id: &str, request: &Request) -> io::Result<()> {
    match file(paths, run_id) {
        Some(file) => write_atomic(&file, &serde_json::to_vec(request)?),
        None => Ok(()),
    }
}

/// Pick up and remove the pending request, if any.
pub fn take(paths: &Paths, run_id: &str) -> Option<Request> {
    let file = file(paths, run_id)?;
    let text = fs::read_to_string(&file).ok()?;
    let _ = fs::remove_file(&file);
    serde_json::from_str(&text).ok()
}

/// Flags that shape how Claude runs and so should survive the restart.
/// Everything else is dropped: flags that choose a session (`--continue`,
/// `--resume`), the first prompt, and anything this list does not know.
const KEPT_FLAGS: &[&str] = &[
    "--dangerously-skip-permissions",
    "--allow-dangerously-skip-permissions",
    "--verbose",
    "--chrome",
    "--no-chrome",
    "--ide",
    "--brief",
    "--strict-mcp-config",
    "--disable-slash-commands",
    "--safe-mode",
];
const KEPT_FLAGS_WITH_VALUE: &[&str] = &[
    "--model",
    "--permission-mode",
    "--settings",
    "--agent",
    "--append-system-prompt",
    "--system-prompt",
    "--effort",
    "--fallback-model",
    "--plugin-dir",
];

/// Arguments for reopening `session_id`, carrying over what can safely be
/// carried from the arguments the session was first started with.
pub fn resume_args(original: &[String], session_id: &str, reason: Reason) -> Vec<String> {
    let mut args = Vec::new();
    let mut rest = original.iter();
    while let Some(arg) = rest.next() {
        let name = arg.split('=').next().unwrap_or(arg);
        if KEPT_FLAGS.contains(&arg.as_str()) {
            args.push(arg.clone());
        } else if KEPT_FLAGS_WITH_VALUE.contains(&name) {
            args.push(arg.clone());
            // `--flag value` carries its value along; `--flag=value` already has it.
            if !arg.contains('=') {
                args.extend(rest.next().cloned());
            }
        }
    }
    args.extend(["--resume".to_owned(), session_id.to_owned()]);
    if reason == Reason::RateLimit {
        args.push(CONTINUE_PROMPT.to_owned());
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_finished_turn_asks_to_move_only_over_the_threshold() {
        let stop = json!({"hook_event_name": "Stop", "session_id": "s1", "background_tasks": []});
        assert_eq!(request(&stop, "a", 89.0, 90.0), None);
        assert_eq!(
            request(&stop, "a", 90.0, 90.0),
            Some(Request { session_id: "s1".into(), account: "a".into(), reason: Reason::Threshold, to: None })
        );
    }

    #[test]
    fn background_work_is_never_interrupted() {
        let busy = json!({"hook_event_name": "Stop", "session_id": "s1", "background_tasks": [{"id": "t"}]});
        assert_eq!(request(&busy, "a", 99.0, 90.0), None);
    }

    #[test]
    fn a_rate_limit_error_asks_to_move_whatever_the_recorded_usage() {
        let failed = json!({"hook_event_name": "StopFailure", "session_id": "s1", "error": "rate_limit"});
        assert_eq!(request(&failed, "a", 10.0, 90.0).map(|r| r.reason), Some(Reason::RateLimit));
        let other = json!({"hook_event_name": "StopFailure", "session_id": "s1", "error": "server_error"});
        assert_eq!(request(&other, "a", 99.0, 90.0), None);
    }

    #[test]
    fn other_events_and_events_without_a_session_are_ignored() {
        assert_eq!(request(&json!({"hook_event_name": "SessionEnd", "session_id": "s1"}), "a", 99.0, 90.0), None);
        assert_eq!(request(&json!({"hook_event_name": "Stop"}), "a", 99.0, 90.0), None);
        assert_eq!(request(&json!(null), "a", 99.0, 90.0), None);
    }

    #[test]
    fn request_is_left_once_and_taken_once() {
        let home = std::env::temp_dir().join(format!("cas-switch-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let paths = Paths::with_home(&home);
        let wanted = Request { session_id: "s1".into(), account: "a".into(), reason: Reason::RateLimit, to: None };

        assert_eq!(take(&paths, "123"), None);
        leave(&paths, "123", &wanted).unwrap();
        assert_eq!(take(&paths, "456"), None, "another run's request is not ours");
        assert_eq!(take(&paths, "123"), Some(wanted.clone()));
        assert_eq!(take(&paths, "123"), None);

        // An id that is not a process id never becomes a path.
        leave(&paths, "../../x", &wanted).unwrap();
        assert!(!home.join(".config").join("x.json").exists());
        assert_eq!(take(&paths, "../../x"), None);
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn session_shown_by_a_run_is_remembered_until_the_run_ends() {
        let home = std::env::temp_dir().join(format!("cas-session-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let paths = Paths::with_home(&home);

        assert_eq!(session_of(&paths, "42"), None);
        note_session(&paths, "42", "first").unwrap();
        note_session(&paths, "42", "second").unwrap();
        assert_eq!(session_of(&paths, "42").as_deref(), Some("second"), "/clear starts a new conversation");
        assert_eq!(session_of(&paths, "43"), None);

        let by_hand = Request { session_id: "second".into(), account: "a".into(), reason: Reason::Manual, to: Some("b".into()) };
        leave(&paths, "42", &by_hand).unwrap();
        forget_run(&paths, "42");
        assert_eq!(session_of(&paths, "42"), None);
        assert_eq!(take(&paths, "42"), None);
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn a_move_made_by_hand_does_not_speak_for_the_user() {
        assert_eq!(resume_args(&[], "s1", Reason::Manual), strings(&["--resume", "s1"]));
    }

    #[test]
    fn resume_keeps_how_claude_runs_and_drops_what_picks_a_session() {
        let original = strings(&[
            "--continue", "--model", "opus", "--dangerously-skip-permissions",
            "--permission-mode=plan", "--resume", "old-id", "fix the bug", "--unknown-flag",
        ]);
        assert_eq!(
            resume_args(&original, "s1", Reason::Threshold),
            strings(&["--model", "opus", "--dangerously-skip-permissions", "--permission-mode=plan", "--resume", "s1"])
        );
    }

    #[test]
    fn after_a_limit_error_the_unanswered_turn_is_picked_up() {
        assert_eq!(
            resume_args(&[], "s1", Reason::RateLimit),
            strings(&["--resume", "s1", CONTINUE_PROMPT])
        );
    }
}
