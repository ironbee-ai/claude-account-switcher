//! What the menu bar shows, worked out from the accounts. Kept free of any
//! UI types so it can be tested and compared between refreshes. The panel
//! receives it as JSON.

use cas_core::fmt;
use cas_core::poll::SignIn;
use cas_core::select::{self, Candidate, Reason};
use cas_core::state::{Usage, Window};
use serde::Serialize;

use crate::icon::{Glyph, State};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Model {
    /// Text in the menu bar itself: where a new session starts and how full it is.
    #[serde(skip)]
    pub title: String,
    /// The glass next to the title, for the same account.
    #[serde(skip)]
    pub icon: Glyph,
    pub accounts: Vec<Row>,
    /// Shown under the accounts when new sessions are not starting on the preferred one.
    pub note: Option<String>,
    pub auto: bool,
    /// Whether `cas run` asks which account to use.
    pub ask: bool,
    /// Whether Anthropic is asked for the limits of idle accounts.
    pub poll: bool,
    pub threshold: f64,
    /// Claude Code is not wired to cas yet; the panel offers to finish that.
    pub setup: bool,
}

impl Model {
    pub fn unfinished(mut self, setup: bool) -> Self {
        self.setup = setup;
        self
    }

    pub fn asking(mut self, ask: bool) -> Self {
        self.ask = ask;
        self
    }

    pub fn polling(mut self, poll: bool) -> Self {
        self.poll = poll;
        self
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Row {
    /// What the account is called in commands and in the settings.
    pub name: String,
    /// The same name as the panel writes it: `Account 2` for `account2`.
    pub label: String,
    /// The address the account is signed in as. With names like `account2`
    /// it is the only thing that says whose account a row is.
    pub email: Option<String>,
    /// Set when another row has the same address: the row shows this instead.
    pub organization: Option<String>,
    pub signed_in: bool,
    /// The account this one repeats the sign-in of, as the panel writes it.
    pub twin: Option<String>,
    /// Its limits are read, but no session can start on it: the Claude
    /// desktop app holds the sign-in of the folder.
    pub limits_only: bool,
    /// Claude Code was signed in here and the sign-in is gone.
    pub signed_out: bool,
    /// Gone because the desktop app holds it: a sign-in apart reads the limits.
    pub desktop: bool,
    pub preferred: bool,
    /// A new session would start on this account.
    pub active: bool,
    /// cas can stop managing it. The account in `~/.claude` always stays.
    pub removable: bool,
    /// The fuller of the two windows, 0–100. `None` until usage is reported.
    pub used: Option<f64>,
    pub five: Option<Meter>,
    pub seven: Option<Meter>,
    /// The weekly limit of a single model, on plans that have one.
    pub scoped: Option<Scope>,
}

/// A weekly limit that counts one model only.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Scope {
    pub model: String,
    pub pct: f64,
    /// Left out when it empties together with the 7-day limit, as it usually does.
    pub resets: Option<String>,
}

impl Scope {
    fn of(usage: &Usage) -> Option<Self> {
        let scoped = usage.scoped.as_ref()?;
        // Worth a line only when it is the tighter of the two weekly limits.
        if usage.seven_day.is_some_and(|week| week.used_percentage >= scoped.window.used_percentage) {
            return None;
        }
        let together = match (scoped.window.resets_at, usage.seven_day.and_then(|week| week.resets_at)) {
            (Some(own), Some(week)) => (own - week).abs() < 60,
            _ => false,
        };
        Some(Self {
            model: scoped.model.clone(),
            pct: scoped.window.used_percentage,
            resets: scoped.window.resets_at.filter(|_| !together).and_then(fmt::clock),
        })
    }
}

/// One rate-limit window as the panel draws it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Meter {
    pub pct: f64,
    /// Local time of the reset, already worded.
    pub resets: Option<String>,
}

impl Meter {
    fn of(window: Window) -> Self {
        Self { pct: window.used_percentage, resets: window.resets_at.and_then(fmt::clock) }
    }
}

pub fn build(all: &[Candidate], preferred: usize, auto: bool, threshold: f64) -> Model {
    let choice = select::choose(all, preferred, threshold);
    let active = if auto { choice.index } else { preferred };

    let accounts = all
        .iter()
        .enumerate()
        .map(|(index, candidate)| Row {
            name: candidate.name.clone(),
            label: fmt::label(&candidate.name),
            email: candidate.email.clone(),
            organization: candidate.organization.clone(),
            signed_in: candidate.signed_in,
            twin: candidate.twin.as_deref().map(fmt::label),
            limits_only: candidate.twin.is_none() && candidate.sign_in == SignIn::LimitsOnly,
            signed_out: candidate.twin.is_none() && candidate.sign_in == SignIn::Gone,
            desktop: candidate.name == cas_core::DEFAULT && candidate.sign_in != SignIn::Usable,
            preferred: index == preferred,
            active: index == active && candidate.signed_in,
            removable: candidate.name != cas_core::DEFAULT,
            used: candidate.usage.as_ref().map(|_| candidate.used()),
            five: candidate.usage.as_ref().and_then(|u| u.five_hour).map(Meter::of),
            seven: candidate.usage.as_ref().and_then(|u| u.seven_day).map(Meter::of),
            scoped: candidate.usage.as_ref().and_then(Scope::of),
        })
        .collect();

    let wanted = &all[preferred];
    let note = match (auto, choice.reason) {
        (true, Reason::SpilledOver) => Some(format!(
            "{} is {}, so new sessions start on {}.",
            fmt::label(&wanted.name),
            if wanted.signed_in {
                format!("at {:.0}%", wanted.used())
            } else if wanted.twin.is_some() {
                "a repeat of another account".into()
            } else if wanted.sign_in == SignIn::Usable {
                "signed out".into()
            } else {
                // "used in the desktop app", or "signed out"
                wanted.missing()
            },
            fmt::label(&all[active].name),
        )),
        (_, Reason::NothingFree) if wanted.signed_in && all.len() > 1 => {
            Some("No account has room right now.".to_owned())
        }
        _ => None,
    };

    Model {
        title: title(&all[active]),
        icon: glyph(&all[active], auto, threshold),
        accounts,
        note,
        auto,
        ask: false,
        poll: false,
        threshold,
        setup: false,
    }
}

fn glyph(active: &Candidate, auto: bool, threshold: f64) -> Glyph {
    let state = if !active.has_room(threshold) {
        State::Alert
    } else if auto {
        State::Auto
    } else {
        State::Manual
    };
    Glyph { used: active.usage.as_ref().map(|_| active.used() / 100.0), state }
}

fn title(active: &Candidate) -> String {
    match &active.usage {
        Some(_) => format!("{} {:.0}%", fmt::label(&active.name), active.used()),
        None => fmt::label(&active.name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cas_core::state::Usage;

    fn account(name: &str, five_hour: Option<f64>) -> Candidate {
        Candidate {
            name: name.into(),
            signed_in: true,
            sign_in: cas_core::poll::SignIn::Usable,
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
    fn title_follows_the_account_new_sessions_start_on() {
        let all = [account("default", Some(93.0)), account("work", Some(12.0))];
        let model = build(&all, 0, true, 90.0);
        assert_eq!(model.title, "work 12%");
        assert_eq!(model.icon, Glyph { used: Some(0.12), state: State::Auto });
        assert_eq!(model.note.as_deref(), Some("Default is at 93%, so new sessions start on work."));
        assert!(model.accounts[0].preferred && !model.accounts[1].preferred);
        assert!(!model.accounts[0].removable && model.accounts[1].removable, "only added accounts can be removed");
        assert!(model.accounts[1].active && !model.accounts[0].active);
    }

    #[test]
    fn with_auto_off_the_preferred_account_is_shown_even_when_full() {
        let all = [account("default", Some(93.0)), account("work", Some(12.0))];
        let model = build(&all, 0, false, 90.0);
        assert_eq!(model.title, "Default 93%");
        assert_eq!(model.icon.state, State::Alert, "the account in use has no room");
        assert_eq!(model.note, None);
        assert!(model.accounts[0].active);

        let roomy = [account("default", Some(30.0)), account("work", None)];
        assert_eq!(build(&roomy, 0, false, 90.0).icon, Glyph { used: Some(0.3), state: State::Manual });
        assert_eq!(build(&roomy, 1, true, 90.0).icon, Glyph { used: None, state: State::Auto });
    }

    #[test]
    fn an_account_held_by_the_desktop_app_shows_its_limits_and_starts_no_session() {
        let desktop = Candidate { signed_in: false, sign_in: SignIn::LimitsOnly, ..account("default", Some(40.0)) };
        let lost = Candidate { signed_in: false, sign_in: SignIn::Gone, ..account("account2", None) };
        let model = build(&[desktop, account("account1", Some(10.0)), lost], 0, true, 90.0);

        let first = &model.accounts[0];
        assert!(first.limits_only && first.desktop && !first.active && !first.signed_out);
        assert_eq!(first.used, Some(40.0), "its limits are still shown");
        assert!(model.accounts[1].active);
        assert_eq!(model.title, "Account 1 10%");
        assert_eq!(model.note.as_deref(), Some("Default is used in the desktop app, so new sessions start on Account 1."));
        assert!(model.accounts[2].signed_out && !model.accounts[2].desktop);
    }

    #[test]
    fn a_weekly_limit_for_one_model_is_shown_and_counts_as_how_full_the_account_is() {
        use cas_core::state::Scoped;
        let week = Window { used_percentage: 42.0, resets_at: Some(4_000_000_000) };
        let fable = |resets_at| Scoped { model: "Fable".into(), window: Window { used_percentage: 95.0, resets_at } };
        let with = |scoped| Candidate {
            usage: Some(Usage { five_hour: None, seven_day: Some(week), scoped: Some(scoped), updated_at: 0 }),
            ..account("default", None)
        };
        let model = build(&[with(fable(Some(4_000_000_020))), account("account1", Some(10.0))], 0, true, 90.0);
        let row = &model.accounts[0];
        assert_eq!(row.scoped, Some(Scope { model: "Fable".into(), pct: 95.0, resets: None }), "empties with the week");
        assert_eq!(row.used, Some(95.0));
        assert!(model.accounts[1].active, "the model's limit is what fills the account up");

        let apart = build(&[with(fable(Some(4_000_100_000)))], 0, true, 90.0);
        assert!(apart.accounts[0].scoped.as_ref().unwrap().resets.is_some());

        let looser = Scoped { model: "Fable".into(), window: Window { used_percentage: 5.0, resets_at: None } };
        assert_eq!(build(&[with(looser)], 0, true, 90.0).accounts[0].scoped, None, "the 7-day glass already says more");
    }

    #[test]
    fn rows_carry_what_is_known_about_each_account() {
        let signed_out = Candidate { signed_in: false, ..account("later", None) };
        let work = Candidate { email: Some("you@work.example".into()), ..account("account2", Some(40.0)) };
        let repeat = Candidate { signed_in: false, twin: Some("account2".into()), ..account("again", None) };
        let model = build(&[work, account("fresh", None), signed_out, repeat], 0, true, 90.0);
        assert_eq!(model.accounts[3].twin.as_deref(), Some("Account 2"));
        assert_eq!(model.accounts[2].twin, None);
        assert!(model.accounts.iter().all(|row| !row.limits_only && !row.signed_out && !row.desktop));

        let first = &model.accounts[0];
        assert_eq!(first.email.as_deref(), Some("you@work.example"));
        assert_eq!(first.used, Some(40.0));
        assert_eq!(first.five, Some(Meter { pct: 40.0, resets: None }));
        assert_eq!(first.seven, None);

        let fresh = &model.accounts[1];
        assert_eq!((fresh.used, &fresh.five, fresh.signed_in), (None, &None, true));
        assert!(!model.accounts[2].signed_in && !model.accounts[2].active);
        assert_eq!(model.title, "Account 2 40%", "the menu bar title itself stays short");
    }

    #[test]
    fn says_so_when_nothing_has_room() {
        let all = [account("default", Some(95.0)), account("work", Some(99.0))];
        let model = build(&all, 0, true, 90.0);
        assert_eq!(model.title, "Default 95%");
        assert_eq!(model.icon, Glyph { used: Some(0.95), state: State::Alert });
        assert_eq!(model.note.as_deref(), Some("No account has room right now."));
    }

    #[test]
    fn panel_receives_the_fields_it_draws_and_nothing_else() {
        let work = Candidate { email: Some("you@work.example".into()), ..account("work", Some(12.0)) };
        let json = serde_json::to_value(build(&[work], 0, true, 90.0).polling(true)).unwrap();
        assert_eq!(json["poll"], true);
        assert_eq!(json["accounts"][0]["email"], "you@work.example");
        assert_eq!(json["accounts"][0]["five"]["pct"], 12.0);
        assert_eq!(json["accounts"][0]["active"], true);
        assert!(json.get("title").is_none() && json.get("icon").is_none());
    }
}
