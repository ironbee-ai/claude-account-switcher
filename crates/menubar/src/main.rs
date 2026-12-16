//! Menu bar companion to `cas`: shows every account's limits, lets you pick
//! the preferred one, and starts the sign-in for a new one.
//!
//! It only reads what `cas statusline` recorded and edits the same
//! `profiles.toml` the CLI uses, so the two never disagree.

mod icon;
mod model;
mod panel;
mod welcome;

use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use cas_core::select::{self, Candidate};
use cas_core::{fmt, setup, Config, Paths};
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy, EventLoopWindowTarget};
use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use model::Model;
use panel::Panel;
use welcome::Welcome;

/// How often the recorded usage is re-read. The status line writes it while
/// a session is active, so this is how stale the menu bar can be.
const REFRESH: Duration = Duration::from_secs(5);

/// Everything that wakes the event loop from outside it.
pub enum UserEvent {
    /// A click on the menu bar icon.
    Tray(TrayIconEvent),
    /// A choice in the icon's right-click menu.
    Menu(MenuEvent),
    /// A message from the panel's page: what was clicked, or its height.
    Page(String),
    /// A message from the welcome window's page: which button was clicked.
    Welcome(String),
}

fn main() -> Result<()> {
    let paths = Paths::from_env()?;
    // `--show` opens the panel at launch, to check it without clicking.
    let show_at_launch = std::env::args().any(|arg| arg == "--show");

    let mut event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    // A menu bar item only: no Dock icon, no app menu.
    event_loop.set_activation_policy(ActivationPolicy::Accessory);

    // Tray and menu clicks arrive on channels of their own; forwarding them wakes the loop.
    let proxy = event_loop.create_proxy();
    TrayIconEvent::set_event_handler(Some(move |event| {
        let _ = proxy.send_event(UserEvent::Tray(event));
    }));
    let proxy = event_loop.create_proxy();
    MenuEvent::set_event_handler(Some(Arc::new(move |event| {
        let _ = proxy.send_event(UserEvent::Menu(event));
    })));
    let page_proxy = event_loop.create_proxy();

    keep_accounts_current(paths.clone());
    let mut app = App { paths, tray: None, panel: None, welcome: None, shown: None, full: None };
    let mut open_soon = show_at_launch;
    // When the recorded usage is read next. Kept apart from the events
    // below, which would otherwise push it back every time one arrives.
    let mut next_tick = Instant::now() + REFRESH;
    let mut program = Program::running();
    if program.took_over_a_process() {
        if let Some(path) = &program.path {
            start_afresh(path);
        }
    }
    event_loop.run(move |event, target, control_flow| {
        match event {
            // The tray item and the panel must be created once the loop is running.
            Event::NewEvents(StartCause::Init) => {
                match tray() {
                    Ok(tray) => app.tray = Some(tray),
                    Err(error) => {
                        eprintln!("cas-menubar: cannot create the menu bar item: {error}");
                        std::process::exit(1);
                    }
                }
                match Panel::new(target, page_proxy.clone()) {
                    Ok(panel) => app.panel = Some(panel),
                    // The icon and title still work without it.
                    Err(error) => eprintln!("cas-menubar: cannot create the panel: {error:#}"),
                }
                // A new install: nothing is wired to Claude Code yet, and the
                // user has not been asked.
                if setup::pending(&app.paths) && !setup::welcomed(&app.paths) {
                    app.open_welcome(target, page_proxy.clone());
                }
                app.refresh();
                if open_soon {
                    // Give the page a moment to load first.
                    next_tick = Instant::now() + Duration::from_millis(800);
                }
            }
            Event::NewEvents(StartCause::ResumeTimeReached { .. }) => {
                if std::mem::take(&mut open_soon) {
                    if let Some(panel) = &mut app.panel {
                        panel.open();
                    }
                }
                // After an upgrade, carry on as the new version.
                program.restart_if_replaced();
                app.refresh();
                next_tick = Instant::now() + REFRESH;
            }
            Event::UserEvent(UserEvent::Tray(TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            })) => {
                if let Some(panel) = &mut app.panel {
                    panel.toggle();
                }
                return;
            }
            Event::UserEvent(UserEvent::Menu(choice)) if choice.id.0 == "quit" => {
                *control_flow = ControlFlow::Exit;
                return;
            }
            Event::UserEvent(UserEvent::Page(message)) if message == "welcome" => {
                if let Some(panel) = &mut app.panel {
                    panel.close();
                }
                app.open_welcome(target, page_proxy.clone());
            }
            Event::UserEvent(UserEvent::Welcome(message)) => {
                if let Err(error) = app.welcome(&message) {
                    notify(&format!("cas: {error:#}"));
                }
                app.refresh();
            }
            // Closing the welcome window is an answer too: not now.
            Event::WindowEvent { window_id, event: WindowEvent::CloseRequested, .. }
                if app.welcome.as_ref().is_some_and(|welcome| welcome.id() == window_id) =>
            {
                setup::mark_welcomed(&app.paths);
                app.welcome = None;
            }
            Event::UserEvent(UserEvent::Page(message)) => {
                if message == "quit" {
                    *control_flow = ControlFlow::Exit;
                    return;
                }
                if let Err(error) = app.page(&message) {
                    notify(&format!("cas: {error:#}"));
                }
                app.refresh();
            }
            // A click anywhere else closes the panel, as with any menu.
            Event::WindowEvent { window_id, event: WindowEvent::Focused(false), .. } => {
                if let Some(panel) = app.panel.as_mut().filter(|panel| panel.id() == window_id) {
                    panel.close();
                }
                return;
            }
            _ => return,
        }
        *control_flow = ControlFlow::WaitUntil(next_tick);
    })
}

/// The menu bar item. A left click opens the panel; the right-click menu is
/// a way out that does not depend on the panel working.
fn tray() -> Result<TrayIcon> {
    let menu = Menu::new();
    menu.append(&MenuItem::with_id("quit", "Quit", true, None))?;
    Ok(TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .build()?)
}

/// How often idle accounts are asked about, and how often the setting is
/// looked at so that turning it on takes effect without a wait.
const POLL_EVERY: Duration = Duration::from_secs(5 * 60);
const POLL_CHECK: Duration = Duration::from_secs(15);

/// In the background, ask Anthropic for the usage of accounts whose recorded
/// numbers have gone stale, while the user has that turned on. The results
/// land in the same files the status line writes, and the panel picks them up
/// on its next refresh.
fn keep_accounts_current(paths: Paths) {
    std::thread::spawn(move || {
        let mut last: Option<Instant> = None;
        loop {
            let config = Config::load(&paths).unwrap_or_default();
            if !config.polls_accounts() {
                // Forget the schedule, so the next time it is turned on it runs at once.
                last = None;
            } else if last.is_none_or(|at| at.elapsed() >= POLL_EVERY) {
                // Accounts a session reported on within the interval are current already.
                let failed = cas_core::poll::refresh_stale(&paths, &config, now(), POLL_EVERY - POLL_CHECK, Duration::from_secs(10));
                // An account nobody opened a session on for hours: Claude Code renews its sign-in.
                cas_core::poll::renew_expired(&paths, &config, failed, Duration::from_secs(10));
                last = Some(Instant::now());
            }
            std::thread::sleep(POLL_CHECK);
        }
    });
}

struct App {
    paths: Paths,
    tray: Option<TrayIcon>,
    panel: Option<Panel>,
    /// Open only while a new install is being set up.
    welcome: Option<Welcome>,
    /// What is currently shown; the icon and the panel are redrawn only when
    /// this changes, so an open panel does not flicker every few seconds.
    shown: Option<Model>,
    /// Accounts that were over the threshold at the last refresh. `None`
    /// until the first refresh, so starting the app does not notify.
    full: Option<HashSet<String>>,
}

impl App {
    fn refresh(&mut self) {
        let config = Config::load(&self.paths).unwrap_or_default();
        let threshold = config.threshold();
        let (all, preferred) = select::candidates(&self.paths, &config, now());
        let model = model::build(&all, preferred, config.auto_switch(), threshold)
            .asking(config.ask_at_start())
            .polling(config.polls_accounts())
            .unfinished(setup::pending(&self.paths));

        self.notify_newly_full(&all, threshold);
        if self.shown.as_ref() == Some(&model) {
            return;
        }
        if let Some(tray) = &self.tray {
            tray.set_title(Some(&model.title));
            // A template image: macOS tints it for the light or dark menu bar.
            let pixels = icon::render(model.icon);
            if let Ok(icon) = Icon::from_rgba_with_scale(pixels, icon::PIXELS, icon::PIXELS, icon::SCALE) {
                let _ = tray.set_icon_templated(Some(icon));
            }
        }
        if let (Some(panel), Ok(json)) = (&mut self.panel, serde_json::to_string(&model)) {
            panel.show(json);
        }
        self.shown = Some(model);
    }

    /// Tell the user once when an account crosses the threshold, with what to do next.
    fn notify_newly_full(&mut self, all: &[Candidate], threshold: f64) {
        let full: HashSet<String> = all
            .iter()
            .filter(|c| c.signed_in && c.used() >= threshold)
            .map(|c| c.name.clone())
            .collect();
        if let Some(before) = &self.full {
            for (index, account) in all.iter().enumerate().filter(|(_, c)| full.contains(&c.name)) {
                if before.contains(&account.name) {
                    continue;
                }
                let advice = match select::next_after(all, index, threshold) {
                    Some(next) if all[next].has_room(threshold) => {
                        format!("Sessions continue on {}.", fmt::label(&all[next].name))
                    }
                    _ => "No other account has room.".to_owned(),
                };
                notify(&format!("{} is at {:.0}% of its limit. {advice}", fmt::label(&account.name), account.used()));
            }
        }
        self.full = Some(full);
    }

    /// Open the welcome window, or bring it forward if it is open.
    fn open_welcome(&mut self, target: &EventLoopWindowTarget<UserEvent>, proxy: EventLoopProxy<UserEvent>) {
        match &self.welcome {
            Some(welcome) => welcome.show(),
            // It shows itself once its page says it has loaded.
            None => match Welcome::new(target, proxy) {
                Ok(welcome) => self.welcome = Some(welcome),
                Err(error) => eprintln!("cas-menubar: cannot create the welcome window: {error:#}"),
            },
        }
    }

    /// Act on a button in the welcome window.
    fn welcome(&mut self, message: &str) -> Result<()> {
        let Some(welcome) = &self.welcome else {
            return Ok(());
        };
        match message {
            "ready" => welcome.show(),
            "setup" => match self.set_up() {
                Ok(outcome) => welcome.finished(&outcome),
                Err(error) => welcome.failed(&format!("{error:#}")),
            },
            "later" => {
                setup::mark_welcomed(&self.paths);
                self.welcome = None;
            }
            "done" => self.welcome = None,
            "add" => {
                self.welcome = None;
                return self.in_terminal(&["add"]);
            }
            _ => {}
        }
        Ok(())
    }

    /// What `cas setup` does, from the welcome window's button.
    fn set_up(&self) -> Result<setup::Outcome> {
        let cas = cas_binary();
        if !cas.is_absolute() {
            anyhow::bail!("cas is not installed next to the menu bar app; install cas again to get both");
        }
        let outcome = setup::run(&self.paths, &cas)?;
        // Started by hand rather than by launchd: come back at the next login too.
        if !self.paths.launch_agent().exists() {
            let program = std::env::current_exe().context("cannot find the menu bar app's own path")?;
            setup::start_at_login(&self.paths, &program)?;
        }
        setup::mark_welcomed(&self.paths);
        Ok(outcome)
    }

    /// Act on a message from the panel's page.
    fn page(&mut self, message: &str) -> Result<()> {
        let Some(panel) = &mut self.panel else {
            return Ok(());
        };
        match message {
            "ready" => panel.page_ready(),
            "close" => panel.close(),
            _ => {
                if let Some(height) = message.strip_prefix("height:") {
                    panel.fit(height.parse().unwrap_or(0.0));
                    return Ok(());
                }
                if let Some(command) = message.strip_prefix("copy:") {
                    return copy(command);
                }
                if message == "add" || message.starts_with("login:") {
                    // Signing in continues in Terminal and the browser.
                    panel.close();
                }
                return self.act(message);
            }
        }
        Ok(())
    }

    /// Carry out a click: change a setting, or start a sign-in.
    fn act(&mut self, id: &str) -> Result<()> {
        let mut config = Config::load(&self.paths)?;
        if let Some(name) = id.strip_prefix("use:") {
            let profile = config.find(name)?;
            config.current = (!profile.is_default()).then(|| name.to_owned());
            config.save(&self.paths)
        } else if let Some(name) = id.strip_prefix("login:") {
            // The name comes from the page; make sure it is one of ours.
            let profile = config.find(name)?;
            self.in_terminal(&["login", &profile.name])
        } else if let Some(name) = id.strip_prefix("remove:") {
            // The same as `cas remove`: the account leaves the list, its
            // folder and sign-in stay where they are.
            config.remove(name)?;
            config.save(&self.paths)?;
            cas_core::state::forget(&self.paths, name);
            Ok(())
        } else if id == "add" {
            self.in_terminal(&["add"])
        } else if id == "auto" {
            config.auto = config.auto_switch().then_some(false);
            config.save(&self.paths)
        } else if id == "poll" {
            config.poll = config.polls_accounts().then_some(false);
            config.save(&self.paths)
        } else if id == "ask" {
            config.ask = config.ask_at_start().then_some(false);
            config.save(&self.paths)
        } else {
            Ok(())
        }
    }

    /// Run a `cas` command in a Terminal window: signing in prints
    /// instructions and may ask for a key press.
    fn in_terminal(&self, cas_args: &[&str]) -> Result<()> {
        let script = self.paths.action_script();
        let command: Vec<String> = std::iter::once(cas_binary().to_string_lossy().into_owned())
            .chain(cas_args.iter().map(|arg| arg.to_string()))
            .map(|word| format!("'{}'", word.replace('\'', r"'\''")))
            .collect();
        // An interactive login shell, so PATH is the one the user's terminal has.
        let text = format!("#!/bin/zsh -il\n{}\n", command.join(" "));
        if let Some(parent) = script.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&script, text)?;
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700))?;
        Command::new("/usr/bin/open")
            .arg(&script)
            .status()
            .context("could not open Terminal")?;
        Ok(())
    }
}

/// `cas` installed next to this binary, else whatever PATH finds.
fn cas_binary() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.join("cas")))
        .filter(|sibling| sibling.is_file())
        .unwrap_or_else(|| PathBuf::from("cas"))
}

/// The file this app was started from, watched so that an upgrade takes
/// effect without anyone restarting the app.
struct Program {
    path: Option<PathBuf>,
    started_as: Option<Stamp>,
    last_seen: Option<Stamp>,
}

/// Enough to tell one installed copy from the next. Homebrew swaps what the
/// path links to; `cargo install` writes a new file in place.
#[derive(Clone, PartialEq)]
struct Stamp {
    target: PathBuf,
    inode: u64,
    modified: SystemTime,
    size: u64,
}

impl Stamp {
    fn of(path: &PathBuf) -> Option<Self> {
        let target = fs::canonicalize(path).ok()?;
        let file = fs::metadata(&target).ok()?;
        Some(Self { target, inode: file.ino(), modified: file.modified().ok()?, size: file.len() })
    }
}

impl Program {
    fn running() -> Self {
        let path = std::env::current_exe().ok();
        let started_as = path.as_ref().and_then(Stamp::of);
        Self { path, last_seen: started_as.clone(), started_as }
    }

    /// Whether this process is older than the program it runs: an earlier
    /// version replaced itself with this one in place. Versions up to 0.1.7
    /// restarted that way, and the menu bar item of such a process is blank.
    fn took_over_a_process(&self) -> bool {
        // When the file was put in place, not when it was built: an archive
        // restores the build's own dates, and only the change time escapes that.
        let installed = self.started_as.as_ref().and_then(|stamp| {
            let placed = fs::metadata(&stamp.target).ok()?.ctime();
            Some(UNIX_EPOCH + Duration::from_secs(u64::try_from(placed).ok()?))
        });
        let age = Command::new("/bin/ps")
            .args(["-o", "etime=", "-p", &std::process::id().to_string()])
            .output()
            .ok()
            .and_then(|ps| elapsed(String::from_utf8_lossy(&ps.stdout).trim()));
        match (installed.and_then(|at| at.elapsed().ok()), age) {
            // A minute to spare: the two clocks are read at different moments.
            (Some(since_install), Some(age)) => age > since_install + Duration::from_secs(60),
            _ => false,
        }
    }

    /// Start the newly installed program in place of this one. Waits until
    /// the file looks the same twice in a row, so a copy that is still
    /// being written is never started.
    fn restart_if_replaced(&mut self) {
        let Some(path) = &self.path else { return };
        let now = Stamp::of(path);
        let settled = now.is_some() && now == self.last_seen;
        self.last_seen = now.clone();
        if settled && now != self.started_as {
            // Do not try again on every tick if it does not work.
            self.started_as = now;
            start_afresh(path);
        }
    }
}

/// Hand over to a new process running `program`. It has to be a new one:
/// macOS ties a menu bar item to the process that made it, and a program
/// that replaces itself in place (`exec`) keeps its slot in the menu bar
/// but is never drawn in it again.
fn start_afresh(program: &PathBuf) {
    use cas_core::paths::LAUNCH_AGENT_LABEL;
    // Started by launchd, which then also restarts it. launchd names the job
    // in the environment of what it starts.
    if std::env::var_os("XPC_SERVICE_NAME").is_some_and(|job| job == LAUNCH_AGENT_LABEL) {
        let uid = Command::new("/usr/bin/id").arg("-u").output();
        if let Ok(uid) = uid {
            let job = format!("gui/{}/{LAUNCH_AGENT_LABEL}", String::from_utf8_lossy(&uid.stdout).trim());
            // Ends this process as part of restarting the job.
            let _ = Command::new("/bin/launchctl").args(["kickstart", "-k", &job]).stderr(Stdio::null()).status();
        }
        eprintln!("cas-menubar: launchd did not restart the app; staying on the old version");
        return;
    }
    // Started by hand: leave a new one behind and go.
    match Command::new(program).stdin(Stdio::null()).spawn() {
        Ok(_) => std::process::exit(0),
        Err(error) => eprintln!("cas-menubar: could not start the new version: {error}"),
    }
}

/// `ps`'s elapsed time, `[[days-]hours:]minutes:seconds`.
fn elapsed(text: &str) -> Option<Duration> {
    let (days, clock) = match text.split_once('-') {
        Some((days, clock)) => (days.parse::<u64>().ok()?, clock),
        None => (0, text),
    };
    let mut seconds = 0;
    for part in clock.split(':') {
        seconds = seconds * 60 + part.parse::<u64>().ok()?;
    }
    Some(Duration::from_secs(days * 86_400 + seconds))
}

/// Put a command from the panel's list on the clipboard.
fn copy(text: &str) -> Result<()> {
    let mut pbcopy = Command::new("/usr/bin/pbcopy")
        .stdin(Stdio::piped())
        .spawn()
        .context("could not run pbcopy")?;
    if let Some(mut stdin) = pbcopy.stdin.take() {
        stdin.write_all(text.as_bytes())?;
    }
    pbcopy.wait()?;
    Ok(())
}

fn notify(message: &str) {
    // AppleScript string: backslash and double quote are the only escapes.
    let text = message.replace('\\', r"\\").replace('"', r#"\""#);
    let script = format!(r#"display notification "{text}" with title "Claude accounts""#);
    let _ = Command::new("/usr/bin/osascript").args(["-e", &script]).spawn();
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
    fn elapsed_time_is_read_as_ps_writes_it() {
        assert_eq!(elapsed("00:07"), Some(Duration::from_secs(7)));
        assert_eq!(elapsed("48:12"), Some(Duration::from_secs(48 * 60 + 12)));
        assert_eq!(elapsed("01:02:03"), Some(Duration::from_secs(3_723)));
        assert_eq!(elapsed("06-00:48:12"), Some(Duration::from_secs(6 * 86_400 + 48 * 60 + 12)));
        assert_eq!(elapsed(""), None);
        assert_eq!(elapsed("soon"), None);
    }
}
