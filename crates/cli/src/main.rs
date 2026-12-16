mod supervise;

use std::io::{BufRead, IsTerminal, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use cas_core::select::{self, Candidate, Reason};
use cas_core::settings::{Alias, Hooks, StatusLine};
use cas_core::setup::shell_quote;
use cas_core::switch;
use cas_core::state::{self, Usage, Window};
use cas_core::fmt::{self, percent};
use cas_core::paths::LAUNCH_AGENT_LABEL;
use cas_core::poll::{self, Failure, SignIn};
use cas_core::profile::Account;
use cas_core::{links, trust, Config, Paths, Profile};
use clap::{Parser, Subcommand};
use serde_json::Value;

#[derive(Parser)]
#[command(name = "cas", version, about = "Run Claude Code with several accounts and switch between them")]
struct Cli {
    /// Without a command, cas shows the accounts.
    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Create an account and sign in to it with `claude auth login`
    Add {
        /// Name for the account; picked for you (account1, account2, …) when left out
        name: Option<String>,
        /// Only create the folder; sign in later with `cas login`
        #[arg(long)]
        no_login: bool,
        /// Fill in this email address on the sign-in page
        #[arg(long)]
        email: Option<String>,
    },
    /// Sign in again to an existing account
    Login {
        name: String,
        /// Fill in this email address on the sign-in page
        #[arg(long)]
        email: Option<String>,
    },
    /// Show the accounts and the last usage each one reported
    #[command(alias = "ls")]
    List {
        /// Also ask Claude Code whether each sign-in is still valid (slower)
        #[arg(long)]
        check: bool,
    },
    /// Choose the preferred account: `cas run` starts it while it has room
    Use { name: String },
    /// Print the preferred account
    Current,
    /// Turn leaving a nearly full account on or off
    Auto {
        #[arg(value_parser = ["on", "off"])]
        state: String,
    },
    /// Ask which account to use every time Claude starts in a terminal, or stop asking
    Ask {
        #[arg(value_parser = ["on", "off"])]
        state: String,
    },
    /// Ask Anthropic for the limits of accounts no session here is using (reads the stored sign-in), or stop
    Poll {
        #[arg(value_parser = ["on", "off"])]
        state: String,
    },
    /// Move to another account and continue there. Typed inside a session as `!cas next`, it moves that open conversation
    Next {
        /// Account to move to instead of the next one in the list
        #[arg(long, value_name = "NAME")]
        to: Option<String>,
        /// Passed to claude instead of `--continue`
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, value_name = "CLAUDE_ARGS")]
        args: Vec<String>,
    },
    /// Start Claude Code; everything after `--` goes to claude
    Run {
        /// Use this account for this run only
        #[arg(long, value_name = "NAME")]
        account: Option<String>,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, value_name = "CLAUDE_ARGS")]
        args: Vec<String>,
    },
    /// Give an account another name; it stays signed in
    Rename { name: String, new_name: String },
    /// Stop managing an account; its folder and sign-in are left in place
    Remove { name: String },
    /// One-time setup: limit tracking, the `claude` alias in ~/.zshrc, and the menu bar app
    Setup,
    /// Show the accounts in the macOS menu bar, now and at every login (or stop doing so)
    Menubar {
        #[arg(value_parser = ["on", "off"])]
        state: String,
    },
    /// Status line command: records the session's rate limits and prints them
    Statusline,
    /// Hook command: asks the supervising `cas run` to move a session whose account is full
    Hook,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    // Claude Code shows whatever the status line command prints, so it must
    // stay silent on failure instead of putting an error into the UI.
    let command = cli.command.unwrap_or(Cmd::List { check: false });
    let quiet = matches!(command, Cmd::Statusline | Cmd::Hook);
    match run(command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) if quiet => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("cas: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(command: Cmd) -> Result<()> {
    let paths = Paths::from_env()?;
    match command {
        Cmd::Add { name, no_login, email } => add(&paths, name, no_login, email.as_deref()),
        Cmd::Login { name, email } => login(&paths, &Config::load(&paths)?.find(&name)?, email.as_deref()),
        Cmd::List { check } => {
            list(&paths, check)?;
            offer_setup(&paths)
        }
        Cmd::Use { name } => use_account(&paths, &name),
        Cmd::Current => {
            println!("{}", Config::load(&paths)?.current_profile().name);
            Ok(())
        }
        Cmd::Auto { state } => set_auto(&paths, state == "on"),
        Cmd::Ask { state } => set_ask(&paths, state == "on"),
        Cmd::Poll { state } => set_poll(&paths, state == "on"),
        Cmd::Next { to, args } => next(&paths, to.as_deref(), args),
        Cmd::Run { account, args } => launch(&paths, account.as_deref(), &args),
        Cmd::Rename { name, new_name } => rename(&paths, &name, &new_name),
        Cmd::Remove { name } => remove(&paths, &name),
        Cmd::Setup => setup(&paths),
        Cmd::Menubar { state } => menubar(&paths, state == "on"),
        Cmd::Statusline => statusline(&paths),
        Cmd::Hook => hook(&paths),
    }
}

/// `claude`, pointed at the account's config folder. The account's sign-in is
/// whatever Claude Code stored for that folder; cas never handles the token.
fn claude(profile: &Profile) -> Command {
    let mut command = Command::new("claude");
    match &profile.dir {
        Some(dir) => command.env("CLAUDE_CONFIG_DIR", dir),
        None => command.env_remove("CLAUDE_CONFIG_DIR"),
    };
    command
}

fn add(paths: &Paths, name: Option<String>, no_login: bool, email: Option<&str>) -> Result<()> {
    let mut config = Config::load(paths)?;
    let name = &name.unwrap_or_else(|| config.free_name());
    let profile = config.add(paths, name)?;
    let dir = profile.config_dir(paths);
    let outcome = links::link_shared(&paths.default_claude_dir(), &dir)
        .with_context(|| format!("cannot set up {}", dir.display()))?;
    config.save(paths)?;

    println!("Created account '{name}' in {}", dir.display());
    warn_conflicts(name, &outcome.conflicts);
    if no_login {
        println!("Sign in with: cas login {name}");
        return Ok(());
    }
    login(paths, &profile, email)
}

/// Run Claude Code's own sign-in for the account, and keep at it until the
/// account ends up on a sign-in no other account already has: the browser
/// silently reuses whoever is logged in to claude.ai, which is the usual way
/// to end up with two accounts sharing one limit. The same address in
/// another organization is a different sign-in with a limit of its own.
fn login(paths: &Paths, profile: &Profile, email: Option<&str>) -> Result<()> {
    let name = &profile.name;
    if let Some(folder) = profile.watch_dir(paths).filter(|_| poll::sign_in_is_cleared(profile)) {
        return login_for_limits(paths, profile, &folder, email);
    }
    loop {
        println!("Opening the Claude sign-in page for '{name}'…");
        let mut command = claude(profile);
        command.args(["auth", "login"]);
        if let Some(email) = email {
            command.args(["--email", email]);
        }
        let status = command
            .status()
            .context("could not run `claude`; is Claude Code installed and on PATH?")?;
        if !status.success() {
            bail!("sign-in did not finish; retry with `cas login {name}`");
        }

        let Some(account) = profile.account(paths) else {
            return Ok(());
        };
        let config = Config::load(paths)?;
        let others: Vec<(Profile, Account)> = config
            .profiles()
            .into_iter()
            .filter(|other| other.name != *name)
            .filter_map(|other| other.account(paths).map(|account| (other, account)))
            .collect();
        let Some((twin, _)) = others.iter().find(|(_, other)| other.same_as(&account)) else {
            // The same address again, in another organization: say which.
            let organization = account
                .organization_name
                .as_ref()
                .filter(|_| others.iter().any(|(_, other)| other.email == account.email))
                .map(|organization| format!(" ({organization})"))
                .unwrap_or_default();
            println!("'{name}' is signed in as {}{organization}.", account.email);
            if config.polls_accounts() {
                // So that the new account shows its limits straight away.
                let _ = poll::refresh(paths, profile, now(), LIST_PATIENCE);
            }
            return Ok(());
        };

        println!();
        println!("'{name}' ended up signed in as {}, the same account as '{}'.", account.email, twin.name);
        println!("They would share one limit, so '{name}' is not used until it is signed in as another account.");
        println!("The browser reused the claude.ai login it already had. For a second organization on the");
        println!("same address, choose that organization on the sign-in page.");
        if !std::io::stdin().is_terminal() {
            println!("Log out of claude.ai in the browser, then run: cas login {name}");
            return Ok(());
        }
        println!("Log out of claude.ai in the browser, then press Enter to sign in again.");
        let mut line = String::new();
        if std::io::stdin().lock().read_line(&mut line)? == 0 {
            return Ok(());
        }
    }
}

/// Sign the default account in a second time, in a folder of its own, for
/// reading its limits. The Claude desktop app runs its sessions in
/// `~/.claude` and holds that sign-in itself: the copy a terminal would use
/// is cleared from the Keychain, so signing in there again does not last.
fn login_for_limits(paths: &Paths, profile: &Profile, folder: &std::path::Path, email: Option<&str>) -> Result<()> {
    let name = &profile.name;
    let wanted = profile.account(paths);
    std::fs::create_dir_all(folder).with_context(|| format!("cannot create {}", folder.display()))?;

    println!("The Claude desktop app holds the sign-in of '{name}' and clears the copy the terminal would use.");
    println!("So this sign-in is kept apart from it and used only to read the account's limits;");
    println!("sessions in the terminal start on your other accounts.");
    if let Some(wanted) = &wanted {
        println!("Sign in as {}, the account the desktop app is on.", wanted.email);
    }
    let email = email.map(str::to_owned).or_else(|| wanted.as_ref().map(|account| account.email.clone()));
    loop {
        println!("Opening the Claude sign-in page…");
        let mut command = Command::new("claude");
        command.env("CLAUDE_CONFIG_DIR", folder).args(["auth", "login"]);
        if let Some(email) = &email {
            command.args(["--email", email]);
        }
        let status = command
            .status()
            .context("could not run `claude`; is Claude Code installed and on PATH?")?;
        if !status.success() {
            bail!("sign-in did not finish; retry with `cas login {name}`");
        }
        let Some(signed_in) = profile.watcher(paths) else {
            bail!("sign-in did not finish; retry with `cas login {name}`");
        };
        if wanted.as_ref().is_none_or(|wanted| wanted.same_as(&signed_in)) {
            match poll::refresh(paths, profile, now(), LIST_PATIENCE) {
                Ok(_) => println!("The limits of '{name}' ({}) are read from now on.", signed_in.email),
                Err(failure) => println!("Signed in as {}. Its limits could not be read yet: {failure}", signed_in.email),
            }
            return Ok(());
        }
        println!();
        println!("That signed in as {}, which is not the account '{name}' is on.", signed_in.email);
        if !std::io::stdin().is_terminal() {
            println!("Log out of claude.ai in the browser, then run: cas login {name}");
            return Ok(());
        }
        println!("Log out of claude.ai in the browser, then press Enter to sign in again.");
        let mut line = String::new();
        if std::io::stdin().lock().read_line(&mut line)? == 0 {
            return Ok(());
        }
    }
}

fn use_account(paths: &Paths, name: &str) -> Result<()> {
    let mut config = Config::load(paths)?;
    let profile = config.find(name)?;
    config.current = (!profile.is_default()).then(|| name.to_owned());
    config.save(paths)?;
    match profile.account(paths) {
        Some(account) => println!("Preferred account is now '{name}' ({})", account.email),
        None => println!("Preferred account is now '{name}'. It is not signed in yet: cas login {name}"),
    }
    Ok(())
}

fn set_auto(paths: &Paths, on: bool) -> Result<()> {
    let mut config = Config::load(paths)?;
    config.auto = (!on).then_some(false);
    config.save(paths)?;
    if on {
        println!("Auto-switch is on: a new session leaves an account at {:.0}% or more.", config.threshold());
    } else {
        println!("Auto-switch is off: `cas run` always starts '{}'.", config.current_profile().name);
    }
    Ok(())
}

fn set_poll(paths: &Paths, on: bool) -> Result<()> {
    let mut config = Config::load(paths)?;
    config.poll = (!on).then_some(false);
    config.save(paths)?;
    if !on {
        println!("cas no longer asks Anthropic about accounts; limits come from your own sessions only.");
        return Ok(());
    }
    println!("cas now asks Anthropic for each account's limits, so numbers stay right when an");
    println!("account is also used elsewhere. It reads the sign-in Claude Code stored in the");
    println!("Keychain and sends it to api.anthropic.com only.");
    report_failures(&freshen(paths, &config, Duration::ZERO, LIST_PATIENCE));
    Ok(())
}

/// How long to wait for Anthropic before going on with the numbers at hand:
/// short where a launch is waiting, longer where the user asked to see them.
const LAUNCH_PATIENCE: Duration = Duration::from_secs(3);
const LIST_PATIENCE: Duration = Duration::from_secs(8);

/// With polling on, bring recorded usage older than `max_age` up to date.
/// Returns the accounts that could not be asked about.
fn freshen(paths: &Paths, config: &Config, max_age: Duration, patience: Duration) -> Vec<(String, Failure)> {
    if !config.polls_accounts() {
        return Vec::new();
    }
    poll::refresh_stale(paths, config, now(), max_age, patience)
}

fn report_failures(failures: &[(String, Failure)]) {
    for (account, failure) in failures {
        match failure {
            // Claude Code remembers who was signed in, but the sign-in itself is gone.
            Failure::NoLogin if account == cas_core::DEFAULT => {
                println!("{account}: the Claude desktop app holds its sign-in. To read its limits: cas login {account}")
            }
            Failure::NoLogin => println!("{account}: its sign-in is gone from the Keychain. Sign in again with: cas login {account}"),
            _ => println!("{account}: {failure}"),
        }
    }
}

fn set_ask(paths: &Paths, on: bool) -> Result<()> {
    let mut config = Config::load(paths)?;
    config.ask = (!on).then_some(false);
    config.save(paths)?;
    if on {
        println!("`cas run` now asks which account to use. Enter takes the suggested one.");
        println!("It does not ask with a single account, with --account, or for `claude -p`.");
    } else {
        println!("`cas run` no longer asks; it picks the account itself.");
    }
    Ok(())
}

/// The account a new session should start on. With `announce`, a line on
/// stderr says so when it is not the preferred one.
fn auto_pick(paths: &Paths, config: &Config, announce: bool) -> Profile {
    if !config.auto_switch() {
        return config.current_profile();
    }
    let threshold = config.threshold();
    let (all, preferred) = select::candidates(paths, config, now());
    let choice = select::choose(&all, preferred, threshold);
    let wanted = &all[preferred];
    let notice = match choice.reason {
        Reason::Preferred => None,
        Reason::SpilledOver => Some(format!(
            "'{}' is {}; using {}",
            wanted.name,
            shortfall(wanted),
            all[choice.index].who()
        )),
        Reason::NothingFree if wanted.signed_in => {
            let frees = wanted.frees_at(threshold).map(|t| format!(" (frees up {})", clock(t)));
            Some(format!(
                "no account has room; staying on '{}' at {:.0}%{}",
                wanted.name,
                wanted.used(),
                frees.unwrap_or_default()
            ))
        }
        Reason::NothingFree => None,
    };
    if let Some(notice) = notice.filter(|_| announce) {
        if std::io::stderr().is_terminal() {
            eprintln!("cas: {notice}");
        }
    }
    config.profiles().swap_remove(choice.index)
}

fn shortfall(candidate: &Candidate) -> String {
    if candidate.signed_in {
        format!("at {:.0}%", candidate.used())
    } else {
        candidate.missing()
    }
}

fn next(paths: &Paths, to: Option<&str>, args: Vec<String>) -> Result<()> {
    let mut config = Config::load(paths)?;
    let threshold = config.threshold();
    freshen(paths, &config, Duration::from_secs(120), LAUNCH_PATIENCE);
    let (all, preferred) = select::candidates(paths, &config, now());

    // Inside a session that a `cas run` is watching (typed as `!cas next`),
    // the conversation on screen is the one to move, and it stays open.
    let run_id = std::env::var(switch::RUN_ID_VAR).ok();
    let from = match &run_id {
        Some(_) => {
            let dir = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|v| !v.is_empty()).map(PathBuf::from);
            let here = config.by_config_dir(paths, dir.as_deref()).context("this session runs on an account cas does not manage")?;
            all.iter().position(|c| c.name == here.name).context("this session's account is no longer in the list")?
        }
        // From a plain terminal, "next" is relative to the account a session
        // would have started on, which is not the preferred one once that
        // has spilled over.
        None if config.auto_switch() => select::choose(&all, preferred, threshold).index,
        None => preferred,
    };
    let target = match to {
        Some(name) => {
            let index = all.iter().position(|c| c.name == name).with_context(|| format!("no account named '{name}' (see `cas list`)"))?;
            if !all[index].signed_in {
                bail!("'{name}' is {}; run `cas login {name}` first", all[index].missing());
            }
            if index == from {
                bail!("already on '{name}'");
            }
            index
        }
        None => select::next_after(&all, from, threshold)
            .context("no other signed-in account to move to; add one with `cas add`")?,
    };
    let profile = config.profiles().swap_remove(target);
    // New sessions follow: the user has just said where they want to be.
    config.current = (!profile.is_default()).then(|| profile.name.clone());
    config.save(paths)?;

    if let Some(run_id) = run_id {
        let session_id = switch::session_of(paths, &run_id)
            .context("this session has not shown its conversation yet; send a message first")?;
        let request = switch::Request {
            session_id,
            account: all[from].name.clone(),
            reason: switch::Reason::Manual,
            to: Some(profile.name.clone()),
        };
        switch::leave(paths, &run_id, &request)?;
        println!("Moving this conversation from '{}' to {}…", all[from].name, all[target].who());
        return Ok(());
    }
    if std::env::var_os("CLAUDECODE").is_some() {
        bail!(
            "this Claude session was not started through cas, so it cannot be moved while open. \
             Quit it and run `cas next` in the terminal; '{}' is now the preferred account.",
            profile.name
        );
    }

    eprintln!("cas: moving from '{}' to {}", all[from].name, all[target].who());
    let args = if args.is_empty() { vec!["--continue".to_owned()] } else { args };
    if supervised(&config, &args) {
        supervise::run(paths, profile, &args, true)
    } else {
        start(paths, &profile, &args)
    }
}

fn launch(paths: &Paths, account: Option<&str>, args: &[String]) -> Result<()> {
    let config = Config::load(paths)?;
    if account.is_none() && config.profiles().len() > 1 {
        // Choose on current numbers, but never hold a launch up for them.
        freshen(paths, &config, Duration::from_secs(120), LAUNCH_PATIENCE);
    }
    let asking = account.is_none() && config.ask_at_start() && config.profiles().len() > 1 && attended(args);
    let profile = match account {
        Some(name) => config.find(name)?,
        None if asking => ask_which(paths, &config, &auto_pick(paths, &config, false))?,
        None => auto_pick(paths, &config, true),
    };
    if supervised(&config, args) {
        // An account named on the command line is a decision to stay on it:
        // such a session moves only when asked to.
        supervise::run(paths, profile, args, account.is_none())
    } else {
        start(paths, &profile, args)
    }
}

/// Whether to stay behind as the session's parent so that its conversation
/// can be moved to another account while it is open: only with somewhere to
/// move to and a person at the terminal.
fn supervised(config: &Config, claude_args: &[String]) -> bool {
    config.profiles().len() > 1 && attended(claude_args)
}

/// Whether someone is there to answer a question: a real terminal on both
/// ends and not a one-shot `claude -p` run, whose output may be piped on.
fn attended(claude_args: &[String]) -> bool {
    std::io::stdin().is_terminal()
        && std::io::stderr().is_terminal()
        && !claude_args.iter().any(|arg| arg == "-p" || arg == "--print")
}

/// List the accounts and let the user pick one; Enter takes `suggested`.
fn ask_which(paths: &Paths, config: &Config, suggested: &Profile) -> Result<Profile> {
    let (all, _) = select::candidates(paths, config, now());
    let default = all.iter().position(|c| c.name == suggested.name).unwrap_or(0);
    let mut screen = std::io::stderr();
    for line in picker_lines(&all, default) {
        writeln!(screen, "{line}")?;
    }
    let index = loop {
        write!(screen, "Account [{}]: ", default + 1)?;
        screen.flush()?;
        let mut answer = String::new();
        if std::io::stdin().lock().read_line(&mut answer)? == 0 {
            // End of input: go with the suggestion rather than fail the launch.
            writeln!(screen)?;
            break default;
        }
        match parse_choice(&answer, &all, default) {
            Some(index) => break index,
            None => writeln!(screen, "Type a number from 1 to {}, or an account name.", all.len())?,
        }
    };
    Ok(config.profiles().swap_remove(index))
}

/// One line per account: number, name, what is known about its usage. The
/// suggested one is marked.
fn picker_lines(all: &[Candidate], suggested: usize) -> Vec<String> {
    let width = all.iter().map(|c| c.name.chars().count()).max().unwrap_or(0);
    let email = |c: &Candidate| c.signed_in_as().unwrap_or_default();
    let email_width = all.iter().map(|c| email(c).chars().count()).max().unwrap_or(0);
    all.iter()
        .enumerate()
        .map(|(index, account)| {
            let detail = if !account.signed_in {
                account.missing()
            } else {
                match account.usage.as_ref().map(fmt::usage_labels) {
                    Some(labels) if !labels.is_empty() => labels.join(" · "),
                    _ => "no usage reported yet".to_owned(),
                }
            };
            let mark = if index == suggested { '>' } else { ' ' };
            // Name, then who it is signed in as, then how full it is.
            let line = format!("{mark} {}  {:<width$}  {:<email_width$}  {detail}", index + 1, account.name, email(account));
            // With no address anywhere the column is empty: close the gap it leaves.
            if email_width == 0 { line.replacen("    ", "  ", 1) } else { line }
        })
        .collect()
}

/// An empty answer takes the suggestion; otherwise a list number or a name.
fn parse_choice(answer: &str, all: &[Candidate], suggested: usize) -> Option<usize> {
    let answer = answer.trim();
    if answer.is_empty() {
        return Some(suggested);
    }
    match answer.parse::<usize>() {
        Ok(number) => (1..=all.len()).contains(&number).then(|| number - 1),
        Err(_) => all.iter().position(|c| c.name == answer),
    }
}

/// Replace this process with `claude` on the given account.
fn start(paths: &Paths, profile: &Profile, args: &[String]) -> Result<()> {
    prepare(paths, profile);
    let error = claude(profile).args(args).exec();
    Err(error).context("could not run `claude`; is Claude Code installed and on PATH?")
}

/// Get an account ready for a launch. None of this is worth failing a launch over.
fn prepare(paths: &Paths, profile: &Profile) {
    // Files that appeared in ~/.claude since the account was created are shared too.
    if let Some(dir) = &profile.dir {
        match links::link_shared(&paths.default_claude_dir(), dir) {
            Ok(outcome) => warn_conflicts(&profile.name, &outcome.conflicts),
            Err(error) => eprintln!("cas: could not refresh shared links for '{}': {error}", profile.name),
        }
    }
    // A folder trusted under another account is not asked about again under this one.
    let (Ok(config), Ok(folder)) = (Config::load(paths), std::env::current_dir()) else {
        return;
    };
    let others: Vec<PathBuf> = config
        .profiles()
        .iter()
        .filter(|other| other.name != profile.name)
        .map(|other| other.claude_json(paths))
        .collect();
    if profile.account(paths).is_some() {
        let _ = trust::carry(&others, &profile.claude_json(paths), &folder);
    }
}

fn rename(paths: &Paths, name: &str, new_name: &str) -> Result<()> {
    let mut config = Config::load(paths)?;
    config.rename(name, new_name)?;
    config.save(paths)?;
    state::rename(paths, name, new_name);
    println!("'{name}' is now '{new_name}'. Its folder and sign-in are untouched.");
    Ok(())
}

fn remove(paths: &Paths, name: &str) -> Result<()> {
    let mut config = Config::load(paths)?;
    let profile = config.remove(name)?;
    config.save(paths)?;
    state::forget(paths, name);

    let dir = profile.config_dir(paths);
    println!("'{name}' is no longer managed by cas.");
    println!("Its folder and sign-in are untouched: {}", dir.display());
    println!("To sign it out: CLAUDE_CONFIG_DIR={} claude auth logout", shell_quote(&dir.to_string_lossy()));
    Ok(())
}

fn setup(paths: &Paths) -> Result<()> {
    let exe = std::env::current_exe().context("cannot find the cas binary's own path")?;
    let outcome = cas_core::setup::run(paths, &exe)?;
    let file = paths.claude_settings();
    match outcome.status_line {
        StatusLine::Installed => println!("Status line: added to {}", file.display()),
        StatusLine::AlreadyInstalled => println!("Status line: already set up"),
        StatusLine::OtherCommand(existing) => println!(
            "Status line: {} already uses `{existing}`; left as it is. cas cannot read limits from it.",
            file.display()
        ),
    }
    match outcome.hooks {
        Hooks::Installed => println!("Hooks: added to {} (open sessions can now move to another account)", file.display()),
        Hooks::AlreadyInstalled => println!("Hooks: already set up"),
    }
    let zshrc = paths.zshrc();
    match outcome.alias {
        Alias::Installed => println!("`claude` alias: added to {} (open a new terminal to use it)", zshrc.display()),
        Alias::AlreadyInstalled => println!("`claude` alias: already set up"),
        Alias::OtherAlias(existing) => println!(
            "`claude` alias: {} already has `{existing}`; left as it is. Use `cas run` to start Claude.",
            zshrc.display()
        ),
    }
    // Setting up in the terminal answers the welcome window as well.
    cas_core::setup::mark_welcomed(paths);

    // The menu bar app comes with cas. A build of cas alone does without it.
    if menubar_program().is_some() {
        menubar(paths, true)?;
    }

    println!();
    println!("From now on `claude` starts on the account that has room.");
    println!("Add your other accounts with: cas add");
    Ok(())
}

/// On a new install, the first plain `cas` leads to the welcome window, where
/// one button wires cas to Claude Code. After that it is only a reminder.
fn offer_setup(paths: &Paths) -> Result<()> {
    if !cas_core::setup::pending(paths) {
        return Ok(());
    }
    println!();
    if cas_core::setup::welcomed(paths) || menubar_program().is_none() {
        println!("Claude Code is not set up for cas yet. Finish with: cas setup");
        return Ok(());
    }
    // The menu bar app opens the window by itself when it starts.
    menubar(paths, true)?;
    println!("Claude Code is not set up for cas yet: a window has opened to finish that.");
    Ok(())
}

/// The menu bar app, when it is installed next to this program.
fn menubar_program() -> Option<PathBuf> {
    let app = std::env::current_exe().ok()?.parent()?.join("cas-menubar");
    app.is_file().then_some(app)
}

/// Start or stop the menu bar app through a per-user launchd job, which also
/// brings it back at login.
fn menubar(paths: &Paths, on: bool) -> Result<()> {
    let plist = paths.launch_agent();
    let uid = Command::new("/usr/bin/id").arg("-u").output().context("cannot run `id -u`")?;
    let domain = format!("gui/{}", String::from_utf8_lossy(&uid.stdout).trim());
    let launchctl = |args: &[&str]| Command::new("/bin/launchctl").args(args).stderr(Stdio::null()).status();

    // Stop a running copy first, whether launchd or a terminal started it, so
    // there is never a second item in the menu bar. Nothing running is fine.
    let _ = launchctl(&["bootout", &format!("{domain}/{LAUNCH_AGENT_LABEL}")]);
    let _ = Command::new("/usr/bin/pkill").args(["-x", "cas-menubar"]).status();
    if !on {
        match std::fs::remove_file(&plist) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(e).with_context(|| format!("cannot remove {}", plist.display()));
            }
            _ => {}
        }
        println!("Menu bar app stopped; it will not start at login.");
        return Ok(());
    }

    let app = menubar_program().context("cas-menubar is not installed next to cas; install cas again to get both")?;
    cas_core::setup::start_at_login(paths, &app)?;
    let started = launchctl(&["bootstrap", &domain, &plist.to_string_lossy()]).context("cannot run launchctl")?;
    if !started.success() {
        bail!("launchd refused to start the menu bar app (job file: {})", plist.display());
    }
    println!("Menu bar app is running and will start at login. Stop it with: cas menubar off");
    Ok(())
}

fn statusline(paths: &Paths) -> Result<()> {
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input)?;
    let input: Value = serde_json::from_str(&input).unwrap_or(Value::Null);

    let config = Config::load(paths)?;
    let config_dir = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|v| !v.is_empty()).map(PathBuf::from);
    // A session on a config folder cas does not manage: nothing to record or show.
    let Some(profile) = config.by_config_dir(paths, config_dir.as_deref()) else {
        return Ok(());
    };

    // Lets `!cas next` find the conversation this session is showing.
    if let (Ok(run_id), Some(session)) = (std::env::var(switch::RUN_ID_VAR), input.get("session_id").and_then(Value::as_str)) {
        let _ = switch::note_session(paths, &run_id, session);
    }

    let now = now();
    let usage = state::record(paths, &profile.name, &input, now)?.map(|u| u.at(now));
    let mut parts = vec![profile.name.clone()];
    if let Some(usage) = usage {
        parts.extend(fmt::usage_labels(&usage));
    }
    parts.extend(near_limit_hint(paths, &config, &profile, now));
    println!("{}", parts.join(" · "));
    Ok(())
}

/// Runs at the end of every turn of every Claude session. Does something only
/// for a session that a `cas run` is supervising: when the session's account
/// is nearly full, or the turn died of a rate limit, it asks that `cas run`
/// to move the conversation.
fn hook(paths: &Paths) -> Result<()> {
    let Ok(run_id) = std::env::var(switch::RUN_ID_VAR) else {
        return Ok(());
    };
    if std::env::var_os(switch::MANUAL_ONLY_VAR).is_some() {
        return Ok(());
    }
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input)?;
    let event: Value = serde_json::from_str(&input).unwrap_or(Value::Null);

    let config = Config::load(paths)?;
    if !config.auto_switch() {
        return Ok(());
    }
    let config_dir = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|v| !v.is_empty()).map(PathBuf::from);
    let Some(profile) = config.by_config_dir(paths, config_dir.as_deref()) else {
        return Ok(());
    };
    let own = Candidate {
        name: profile.name.clone(),
        signed_in: true,
        sign_in: SignIn::Usable,
        email: None,
        organization: None,
        twin: None,
        usage: state::load(paths, &profile.name).map(|u| u.at(now())),
    };
    if let Some(request) = switch::request(&event, &profile.name, own.used(), config.threshold()) {
        switch::leave(paths, &run_id, &request)?;
    }
    Ok(())
}

/// What to do about a session whose account is nearly full. Looks at the
/// other accounts only then: this runs on every status line refresh.
fn near_limit_hint(paths: &Paths, config: &Config, profile: &Profile, now: i64) -> Option<String> {
    let threshold = config.threshold();
    let own = Candidate {
        name: profile.name.clone(),
        signed_in: true,
        sign_in: SignIn::Usable,
        email: None,
        organization: None,
        twin: None,
        usage: state::load(paths, &profile.name).map(|u| u.at(now)),
    };
    if own.used() < threshold {
        return None;
    }
    let (all, _) = select::candidates(paths, config, now);
    let index = all.iter().position(|c| c.name == profile.name)?;
    let choice = select::choose(&all, index, threshold);
    let next = &all[choice.index].name;
    // Set by the `cas run` that started this session, if one is watching it.
    let supervised = std::env::var_os(switch::RUN_ID_VAR).is_some()
        && std::env::var_os(switch::MANUAL_ONLY_VAR).is_none()
        && config.auto_switch();
    Some(match choice.reason {
        Reason::SpilledOver if supervised => format!("near limit: continues on {next} after this turn"),
        Reason::SpilledOver if std::env::var_os(switch::RUN_ID_VAR).is_some() => {
            format!("near limit: `!cas next` continues on {next}")
        }
        Reason::SpilledOver => format!("near limit: quit, then `cas next` continues on {next}"),
        _ => "near limit, no other account has room".into(),
    })
}

fn list(paths: &Paths, check: bool) -> Result<()> {
    let config = Config::load(paths)?;
    let failures = freshen(paths, &config, Duration::from_secs(60), LIST_PATIENCE);
    let current = config.current_profile();
    let now = now();

    let mut header = vec!["", "ACCOUNT", "SIGNED IN AS", "PLAN", "5H", "RESETS", "7D", "RESETS", "7D ONE MODEL", "SEEN"];
    if check {
        header.push("SIGN-IN");
    }
    let mut rows = vec![header.iter().map(|s| s.to_string()).collect::<Vec<_>>()];

    let (all, _) = select::candidates(paths, &config, now);
    for (profile, candidate) in config.profiles().into_iter().zip(all) {
        let account = profile.account(paths);
        let stored = state::load(paths, &profile.name);
        let usage = stored.as_ref().map(|u| u.at(now)).unwrap_or_default();
        let window = |w: Option<Window>| -> [String; 2] {
            [
                w.map(percent).unwrap_or_else(dash),
                w.and_then(|w| w.resets_at).map(clock).unwrap_or_else(dash),
            ]
        };
        let [five, five_reset] = window(usage.five_hour);
        let [seven, seven_reset] = window(usage.seven_day);

        let mut row = vec![
            if profile == current { "*".to_owned() } else { String::new() },
            profile.name.clone(),
            match (candidate.signed_in_as(), candidate.twin, candidate.sign_in) {
                (Some(email), Some(twin), _) => format!("{email} (same sign-in as {twin})"),
                (Some(email), None, SignIn::LimitsOnly) => format!("{email} (desktop app, limits only)"),
                (Some(email), None, SignIn::Gone) if profile.is_default() => format!("{email} (desktop app, limits not read)"),
                (Some(email), None, SignIn::Gone) => format!("{email} (signed out)"),
                (Some(email), None, SignIn::Usable) => email,
                (None, ..) => "(not signed in)".into(),
            },
            account.and_then(|a| a.plan).unwrap_or_else(dash),
            five,
            five_reset,
            seven,
            seven_reset,
            // The weekly limit of a single model, on plans that have one.
            usage.scoped.as_ref().map(|s| format!("{} {}", s.model, percent(s.window))).unwrap_or_else(dash),
            stored.map(|u: Usage| age(now - u.updated_at)).unwrap_or_else(dash),
        ];
        if check {
            row.push(sign_in_state(&profile));
        }
        rows.push(row);
    }

    print_table(&rows);
    println!();
    report_failures(&failures);
    if config.profiles().len() == 1 {
        println!("Only your current login so far. Add the next account with: cas add");
    } else if config.auto_switch() {
        println!("* preferred. A new session moves to the next account once one reaches {:.0}%.", config.threshold());
    } else {
        println!("* preferred. Auto-switch is off (`cas auto on`).");
    }
    Ok(())
}

/// Ask Claude Code itself whether the account's sign-in is still good.
fn sign_in_state(profile: &Profile) -> String {
    let output = claude(profile)
        .args(["auth", "status", "--json"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let Some(status) = output.ok().and_then(|o| serde_json::from_slice::<Value>(&o.stdout).ok()) else {
        return "unknown".into();
    };
    if status.get("loggedIn").and_then(Value::as_bool) != Some(true) {
        return "signed out".into();
    }
    match status.get("loginExpiresAt").and_then(Value::as_str) {
        // ISO timestamp; the date part is enough here.
        Some(expires) => format!("ok until {}", expires.get(..10).unwrap_or(expires)),
        None => "ok".into(),
    }
}

fn warn_conflicts(name: &str, conflicts: &[String]) {
    if !conflicts.is_empty() {
        eprintln!(
            "cas: '{name}' keeps its own copy of: {} (already present in its folder, so not shared)",
            conflicts.join(", ")
        );
    }
}

fn print_table(rows: &[Vec<String>]) {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let width = |column: usize| {
        rows.iter().filter_map(|r| r.get(column)).map(|c| c.chars().count()).max().unwrap_or(0)
    };
    let widths: Vec<usize> = (0..columns).map(width).collect();
    for row in rows {
        let line: Vec<String> = row
            .iter()
            .zip(&widths)
            .map(|(cell, width)| format!("{cell:<width$}"))
            .collect();
        println!("{}", line.join("  ").trim_end());
    }
}

fn dash() -> String {
    "-".into()
}

fn clock(unix_seconds: i64) -> String {
    fmt::clock(unix_seconds).unwrap_or_else(dash)
}

fn age(seconds: i64) -> String {
    match seconds {
        s if s < 60 => "now".into(),
        s if s < 3600 => format!("{}m ago", s / 60),
        s if s < 86_400 => format!("{}h ago", s / 3600),
        s => format!("{}d ago", s / 86_400),
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_only_when_needed() {
        assert_eq!(shell_quote("/usr/local/bin/cas"), "/usr/local/bin/cas");
        assert_eq!(shell_quote("/Users/a b/cas"), "'/Users/a b/cas'");
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
    }

    #[test]
    fn age_buckets() {
        assert_eq!(age(5), "now");
        assert_eq!(age(125), "2m ago");
        assert_eq!(age(7300), "2h ago");
        assert_eq!(age(200_000), "2d ago");
    }

    #[test]
    fn run_passes_claude_flags_through() {
        let cli = Cli::try_parse_from(["cas", "run", "--account", "work", "--", "-p", "hi", "--resume", "x"]).unwrap();
        let Some(Cmd::Run { account, args }) = cli.command else { panic!("expected run") };
        assert_eq!(account.as_deref(), Some("work"));
        assert_eq!(args, ["-p", "hi", "--resume", "x"]);

        let cli = Cli::try_parse_from(["cas", "run", "--", "--continue"]).unwrap();
        let Some(Cmd::Run { account, args }) = cli.command else { panic!("expected run") };
        assert_eq!(account, None);
        assert_eq!(args, ["--continue"]);
    }

    fn account(name: &str, five_hour: Option<f64>, signed_in: bool) -> Candidate {
        Candidate {
            name: name.into(),
            signed_in,
            sign_in: SignIn::Usable,
            email: None,
            organization: None,
            twin: None,
            usage: five_hour.map(|used_percentage| Usage {
                five_hour: Some(Window { used_percentage, resets_at: None }),
                seven_day: None,
                scoped: None,
                updated_at: 0,
            }),
        }
    }

    #[test]
    fn picker_lists_every_account_and_marks_the_suggestion() {
        let all = [account("default", Some(93.0), true), account("work", None, true), account("x", None, false)];
        assert_eq!(picker_lines(&all, 1), [
            "  1  default  5h 93%",
            "> 2  work     no usage reported yet",
            "  3  x        not signed in",
        ]);
    }

    #[test]
    fn picker_shows_who_each_account_is_signed_in_as() {
        let with = |name: &str, email: &str| Candidate { email: Some(email.into()), ..account(name, Some(5.0), true) };
        let all = [with("default", "you@example.com"), with("account2", "a@b.co"), account("account3", None, false)];
        assert_eq!(picker_lines(&all, 0), [
            "> 1  default   you@example.com  5h 5%",
            "  2  account2  a@b.co           5h 5%",
            "  3  account3                   not signed in",
        ]);
    }

    #[test]
    fn choice_is_enter_a_number_or_a_name() {
        let all = [account("default", None, true), account("work", None, true)];
        assert_eq!(parse_choice("\n", &all, 1), Some(1), "Enter takes the suggestion");
        assert_eq!(parse_choice(" 1 \n", &all, 1), Some(0));
        assert_eq!(parse_choice("work\n", &all, 0), Some(1));
        for bad in ["0", "3", "nope", "-1"] {
            assert_eq!(parse_choice(bad, &all, 0), None, "{bad:?}");
        }
    }

    #[test]
    fn bare_cas_and_optional_names_parse() {
        assert!(Cli::try_parse_from(["cas"]).unwrap().command.is_none());
        let cli = Cli::try_parse_from(["cas", "add", "--email", "a@b.c"]).unwrap();
        let Some(Cmd::Add { name, email, .. }) = cli.command else { panic!("expected add") };
        assert_eq!((name, email.as_deref()), (None, Some("a@b.c")));
        assert!(Cli::try_parse_from(["cas", "auto", "maybe"]).is_err());
        let cli = Cli::try_parse_from(["cas", "next", "--to", "work"]).unwrap();
        let Some(Cmd::Next { to, args }) = cli.command else { panic!("expected next") };
        assert_eq!((to.as_deref(), args.len()), (Some("work"), 0));
    }
}
