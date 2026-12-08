//! Runs Claude as a child process and moves the conversation to another
//! account when a hook asks for it, so a session outlives one account's limit.

use std::collections::HashMap;
use std::io::IsTerminal;
use std::mem::MaybeUninit;
use std::os::unix::process::ExitStatusExt;
use std::process::{Child, ExitStatus};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use cas_core::switch::{self, Reason, Request, MANUAL_ONLY_VAR, RUN_ID_VAR};
use cas_core::{poll, select, Config, Paths, Profile};

use crate::{claude, now, prepare};

/// How often the child and the request file are checked.
const POLL: Duration = Duration::from_millis(250);
/// How long Claude gets to shut down by itself before it is killed. It takes
/// under a second in practice.
const GRACE: Duration = Duration::from_secs(5);
/// An account that returned a rate-limit error is not moved back to for this
/// long. Its recorded usage cannot be trusted to say so: the error is exactly
/// the case where the record was too low.
const RATE_LIMIT_PAUSE: Duration = Duration::from_secs(60 * 60);

enum Outcome {
    Exited(ExitStatus),
    Move { to: Profile, request: Request },
}

/// Start Claude on `first` and keep the conversation running across accounts
/// until Claude exits on its own. Never returns on success: the process ends
/// with Claude's exit code. Without `automatic`, the session moves only when
/// the user asks from inside it.
pub fn run(paths: &Paths, first: Profile, original_args: &[String], automatic: bool) -> Result<()> {
    let run_id = std::process::id().to_string();
    let terminal = Terminal::remember();
    survive_interrupts();

    let mut profile = first;
    let mut args = original_args.to_vec();
    let mut limited: HashMap<String, Instant> = HashMap::new();
    loop {
        prepare(paths, &profile);
        let mut command = claude(&profile);
        command.args(&args).env(RUN_ID_VAR, &run_id);
        if !automatic {
            command.env(MANUAL_ONLY_VAR, "1");
        }
        let mut child = command
            .spawn()
            .context("could not run `claude`; is Claude Code installed and on PATH?")?;

        match watch(paths, &run_id, &mut child, &profile, &limited)? {
            Outcome::Exited(status) => {
                // A request left in the same instant Claude exited has nobody to act on it.
                switch::forget_run(paths, &run_id);
                std::process::exit(status.code().unwrap_or_else(|| 128 + status.signal().unwrap_or(0)));
            }
            Outcome::Move { to, request } => {
                stop(&mut child);
                terminal.restore();
                let why = match request.reason {
                    Reason::Threshold => "is nearly full",
                    Reason::RateLimit => {
                        limited.insert(profile.name.clone(), Instant::now());
                        "hit its limit"
                    }
                    Reason::Manual => "left at your request",
                };
                eprintln!("cas: '{}' {why}; continuing this conversation on {}", profile.name, to.who(paths));
                args = switch::resume_args(original_args, &request.session_id, request.reason);
                profile = to;
            }
        }
    }
}

/// Wait until Claude exits or a hook asks for a move that can be made.
fn watch(
    paths: &Paths,
    run_id: &str,
    child: &mut Child,
    profile: &Profile,
    limited: &HashMap<String, Instant>,
) -> Result<Outcome> {
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Outcome::Exited(status));
        }
        if let Some(request) = switch::take(paths, run_id) {
            if let Some(to) = target(paths, profile, &request, limited) {
                return Ok(Outcome::Move { to, request });
            }
        }
        std::thread::sleep(POLL);
    }
}

/// Where to move to, or `None` to leave the session where it is: for a move
/// nobody asked for, auto-switch was turned off meanwhile or no other
/// account has room.
fn target(paths: &Paths, profile: &Profile, request: &Request, limited: &HashMap<String, Instant>) -> Option<Profile> {
    // Read again on every request, so a change made in the menu bar applies
    // to sessions that are already open.
    let config = Config::load(paths).ok()?;
    // Found again by its folder: the account may have been renamed since
    // this session started.
    let profile = &config.by_config_dir(paths, profile.dir.as_deref())?;
    if request.account != profile.name {
        return None;
    }
    if request.reason == Reason::Manual {
        // The user chose where to go; whether it has room is their call.
        let chosen = config.find(request.to.as_deref()?).ok()?;
        return (chosen.name != profile.name).then_some(chosen);
    }
    if !config.auto_switch() {
        return None;
    }
    if config.polls_accounts() {
        // Moving into an account that filled up elsewhere would only bounce
        // the conversation again, so check before choosing.
        poll::refresh_stale(paths, &config, now(), Duration::from_secs(60), Duration::from_secs(5));
    }
    let (all, _) = select::candidates(paths, &config, now());
    let current = all.iter().position(|c| c.name == profile.name)?;
    let recently_limited =
        |name: &str| limited.get(name).is_some_and(|since| since.elapsed() < RATE_LIMIT_PAUSE);
    let index = select::next_with_room(&all, current, config.threshold(), recently_limited)?;
    Some(config.profiles().swap_remove(index))
}

/// Ask Claude to shut down, the way closing its terminal would, and wait for it.
fn stop(child: &mut Child) {
    // SAFETY: plain syscall on a process id we own; the child has not been
    // waited on yet, so the id cannot have been reused.
    unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
    let asked = Instant::now();
    while asked.elapsed() < GRACE {
        if matches!(child.try_wait(), Ok(Some(_))) {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// The terminal's settings as they were before Claude put it in raw mode.
/// Claude restores them itself when it shuts down; this covers the case
/// where it had to be killed.
struct Terminal(Option<libc::termios>);

impl Terminal {
    fn remember() -> Self {
        if !std::io::stdin().is_terminal() {
            return Self(None);
        }
        let mut settings = MaybeUninit::<libc::termios>::uninit();
        // SAFETY: tcgetattr fills the struct it is given and reports failure
        // through its return value; the struct is read only on success.
        let read = unsafe { libc::tcgetattr(libc::STDIN_FILENO, settings.as_mut_ptr()) } == 0;
        // SAFETY: initialised by the successful call above.
        Self(read.then(|| unsafe { settings.assume_init() }))
    }

    fn restore(&self) {
        if let Some(settings) = &self.0 {
            // SAFETY: passes back a struct obtained from tcgetattr on the same descriptor.
            unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, settings) };
        }
    }
}

extern "C" fn nothing(_: libc::c_int) {}

/// Ctrl-C in a terminal goes to every process in the foreground, this one
/// included. Claude decides what it means; the supervisor must not die of it
/// and leave Claude without a parent. A handler is used instead of ignoring
/// the signal because an ignored signal stays ignored in child processes.
fn survive_interrupts() {
    let handler = nothing as extern "C" fn(libc::c_int) as libc::sighandler_t;
    // SAFETY: installs an async-signal-safe handler that does nothing.
    unsafe { libc::signal(libc::SIGINT, handler) };
}
