//! What the menu bar shows, worked out from the accounts. Kept free of any
//! UI types so it can be tested and compared between refreshes.

use cas_core::fmt;
use cas_core::select::{self, Candidate, Reason};

use crate::icon::{Glyph, State};

#[derive(Debug, Clone, PartialEq)]
pub struct Model {
    /// Text in the menu bar itself: where a new session starts and how full it is.
    pub title: String,
    /// The usage ring next to the title, for the same account.
    pub icon: Glyph,
    pub accounts: Vec<Row>,
    /// Line under the accounts when new sessions are not starting on the preferred one.
    pub note: Option<String>,
    pub auto: bool,
    /// Whether `cas run` asks which account to use.
    pub ask: bool,
    /// Whether Anthropic is asked for the limits of idle accounts.
    pub poll: bool,
    pub threshold: f64,
}

impl Model {
    pub fn asking(mut self, ask: bool) -> Self {
        self.ask = ask;
        self
    }

    pub fn polling(mut self, poll: bool) -> Self {
        self.poll = poll;
        self
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub name: String,
    pub label: String,
    pub preferred: bool,
    pub signed_in: bool,
}

pub fn build(all: &[Candidate], preferred: usize, auto: bool, threshold: f64) -> Model {
    let choice = select::choose(all, preferred, threshold);
    let active = if auto { choice.index } else { preferred };

    let accounts = all
        .iter()
        .enumerate()
        .map(|(index, candidate)| Row {
            name: candidate.name.clone(),
            label: row_label(candidate),
            preferred: index == preferred,
            signed_in: candidate.signed_in,
        })
        .collect();

    let wanted = &all[preferred];
    let note = match (auto, choice.reason) {
        (true, Reason::SpilledOver) => Some(format!(
            "New sessions start on {} ({} is {})",
            all[active].name,
            wanted.name,
            if wanted.signed_in { format!("at {:.0}%", wanted.used()) } else { "signed out".into() },
        )),
        (_, Reason::NothingFree) if wanted.signed_in && all.len() > 1 => {
            Some("No account has room right now".to_owned())
        }
        _ => None,
    };

    Model { title: title(&all[active]), icon: glyph(&all[active], auto, threshold), accounts, note, auto, ask: false, poll: false, threshold }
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
        Some(_) => format!("{} {:.0}%", active.name, active.used()),
        None => active.name.clone(),
    }
}

fn row_label(candidate: &Candidate) -> String {
    let detail = if !candidate.signed_in {
        "sign in…".to_owned()
    } else {
        match candidate.usage.as_ref().map(fmt::usage_labels) {
            Some(labels) if !labels.is_empty() => labels.join(" · "),
            _ => "no usage reported yet".to_owned(),
        }
    };
    format!("{}  —  {detail}", candidate.name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cas_core::state::{Usage, Window};

    fn account(name: &str, five_hour: Option<f64>) -> Candidate {
        Candidate {
            name: name.into(),
            signed_in: true,
            usage: five_hour.map(|used_percentage| Usage {
                five_hour: Some(Window { used_percentage, resets_at: None }),
                seven_day: None,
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
        assert_eq!(model.note.as_deref(), Some("New sessions start on work (default is at 93%)"));
        assert!(model.accounts[0].preferred && !model.accounts[1].preferred);
    }

    #[test]
    fn with_auto_off_the_preferred_account_is_shown_even_when_full() {
        let all = [account("default", Some(93.0)), account("work", Some(12.0))];
        let model = build(&all, 0, false, 90.0);
        assert_eq!(model.title, "default 93%");
        assert_eq!(model.icon.state, State::Alert, "the account in use has no room");
        assert_eq!(model.note, None);

        let roomy = [account("default", Some(30.0)), account("work", None)];
        assert_eq!(build(&roomy, 0, false, 90.0).icon, Glyph { used: Some(0.3), state: State::Manual });
        assert_eq!(build(&roomy, 1, true, 90.0).icon, Glyph { used: None, state: State::Auto });
    }

    #[test]
    fn rows_say_what_is_known() {
        let signed_out = Candidate { signed_in: false, ..account("later", None) };
        let all = [account("default", Some(40.0)), account("fresh", None), signed_out];
        let model = build(&all, 0, true, 90.0);
        let labels: Vec<_> = model.accounts.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(labels, [
            "default  —  5h 40%",
            "fresh  —  no usage reported yet",
            "later  —  sign in…",
        ]);
        assert_eq!(model.title, "default 40%");
    }

    #[test]
    fn says_so_when_nothing_has_room() {
        let all = [account("default", Some(95.0)), account("work", Some(99.0))];
        let model = build(&all, 0, true, 90.0);
        assert_eq!(model.title, "default 95%");
        assert_eq!(model.icon, Glyph { used: Some(0.95), state: State::Alert });
        assert_eq!(model.note.as_deref(), Some("No account has room right now"));
    }
}
