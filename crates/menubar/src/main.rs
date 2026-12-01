//! Menu bar companion to `cas`: shows every account's limits, lets you pick
//! the preferred one, and starts the sign-in for a new one.
//!
//! It only reads what `cas statusline` recorded and edits the same
//! `profiles.toml` the CLI uses, so the two never disagree.

mod icon;
mod model;

use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use cas_core::select::{self, Candidate};
use cas_core::{Config, Paths};
use tao::event::{Event, StartCause};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use model::Model;

/// How often the recorded usage is re-read. The status line writes it while
/// a session is active, so this is how stale the menu bar can be.
const REFRESH: Duration = Duration::from_secs(5);

fn main() -> Result<()> {
    let paths = Paths::from_env()?;
    let mut event_loop = EventLoopBuilder::<MenuEvent>::with_user_event().build();
    // A menu bar item only: no Dock icon, no app menu.
    event_loop.set_activation_policy(ActivationPolicy::Accessory);

    // Menu clicks arrive on a channel of their own; forwarding them wakes the loop.
    let proxy = event_loop.create_proxy();
    MenuEvent::set_event_handler(Some(Arc::new(move |event| {
        let _ = proxy.send_event(event);
    })));

    keep_accounts_current(paths.clone());
    let mut app = App { paths, tray: None, shown: None, full: None };
    event_loop.run(move |event, _, control_flow| {
        match event {
            // The tray item must be created once the loop is running.
            Event::NewEvents(StartCause::Init) => {
                match TrayIconBuilder::new().build() {
                    Ok(tray) => app.tray = Some(tray),
                    Err(error) => {
                        eprintln!("cas-menubar: cannot create the menu bar item: {error}");
                        std::process::exit(1);
                    }
                }
                app.refresh();
            }
            Event::NewEvents(StartCause::ResumeTimeReached { .. }) => app.refresh(),
            Event::UserEvent(click) => {
                if click.id.0 == "quit" {
                    *control_flow = ControlFlow::Exit;
                    return;
                }
                if let Err(error) = app.handle(&click.id.0) {
                    notify(&format!("cas: {error:#}"));
                }
                app.refresh();
            }
            _ => return,
        }
        *control_flow = ControlFlow::WaitUntil(Instant::now() + REFRESH);
    })
}

/// How often idle accounts are asked about, and how often the setting is
/// looked at so that turning it on takes effect without a wait.
const POLL_EVERY: Duration = Duration::from_secs(5 * 60);
const POLL_CHECK: Duration = Duration::from_secs(15);

/// In the background, ask Anthropic for the usage of accounts whose recorded
/// numbers have gone stale, while the user has that turned on. The results
/// land in the same files the status line writes, and the menu picks them up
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
                cas_core::poll::refresh_stale(&paths, &config, now(), POLL_EVERY - POLL_CHECK, Duration::from_secs(10));
                last = Some(Instant::now());
            }
            std::thread::sleep(POLL_CHECK);
        }
    });
}

struct App {
    paths: Paths,
    tray: Option<TrayIcon>,
    /// What the menu currently shows; it is rebuilt only when this changes,
    /// so an open menu is not replaced under the cursor every few seconds.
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
        let model = model::build(&all, preferred, config.auto_switch(), threshold).asking(config.ask_at_start())
            .polling(config.polls_accounts());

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
            if let Ok(menu) = menu(&model) {
                tray.set_menu(Some(Box::new(menu)));
            }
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
                        format!("Sessions continue on {}.", all[next].name)
                    }
                    _ => "No other account has room.".to_owned(),
                };
                notify(&format!("{} is at {:.0}% of its limit. {advice}", account.name, account.used()));
            }
        }
        self.full = Some(full);
    }

    fn handle(&mut self, id: &str) -> Result<()> {
        let mut config = Config::load(&self.paths)?;
        if let Some(name) = id.strip_prefix("use:") {
            let profile = config.find(name)?;
            config.current = (!profile.is_default()).then(|| name.to_owned());
            config.save(&self.paths)
        } else if let Some(name) = id.strip_prefix("login:") {
            self.in_terminal(&["login", name])
        } else if id == "add" {
            self.in_terminal(&["add"])
        } else if id == "auto" {
            config.auto = config.auto_switch().then_some(false);
            config.save(&self.paths)
        } else if id == "poll" {
            config.poll = (!config.polls_accounts()).then_some(true);
            config.save(&self.paths)
        } else if id == "ask" {
            config.ask = (!config.ask_at_start()).then_some(true);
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

fn menu(model: &Model) -> Result<Menu> {
    let menu = Menu::new();
    for row in &model.accounts {
        if row.signed_in {
            let id = format!("use:{}", row.name);
            menu.append(&CheckMenuItem::with_id(id, &row.label, true, row.preferred, None))?;
        } else {
            menu.append(&MenuItem::with_id(format!("login:{}", row.name), &row.label, true, None))?;
        }
    }
    if let Some(note) = &model.note {
        menu.append(&PredefinedMenuItem::separator())?;
        menu.append(&MenuItem::with_id("note", note, false, None))?;
    }
    menu.append(&PredefinedMenuItem::separator())?;
    let auto = format!("Leave an account at {:.0}% automatically", model.threshold);
    menu.append(&CheckMenuItem::with_id("auto", auto, true, model.auto, None))?;
    let ask = "Ask which account when Claude starts";
    menu.append(&CheckMenuItem::with_id("ask", ask, true, model.ask, None))?;
    let poll = "Keep limits current when accounts are used elsewhere";
    menu.append(&CheckMenuItem::with_id("poll", poll, true, model.poll, None))?;
    menu.append(&MenuItem::with_id("add", "Add account…", true, None))?;
    menu.append(&PredefinedMenuItem::separator())?;
    menu.append(&MenuItem::with_id("quit", "Quit", true, None))?;
    Ok(menu)
}

/// `cas` installed next to this binary, else whatever PATH finds.
fn cas_binary() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.join("cas")))
        .filter(|sibling| sibling.is_file())
        .unwrap_or_else(|| PathBuf::from("cas"))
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
