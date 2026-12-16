//! How usage is worded, shared by the status line, `cas list` and the menu bar.

use chrono::{Local, TimeZone};

use crate::state::{Usage, Window};

pub fn percent(window: Window) -> String {
    format!("{:.0}%", window.used_percentage)
}

/// Local wall-clock time of a reset; the weekday is added when it is not today.
pub fn clock(unix_seconds: i64) -> Option<String> {
    let time = Local.timestamp_opt(unix_seconds, 0).single()?;
    let format = if time.date_naive() == Local::now().date_naive() { "%H:%M" } else { "%a %H:%M" };
    Some(time.format(format).to_string())
}

/// `5h 42% → 16:30`, or `5h 42%` when no reset time is known.
pub fn window_label(label: &str, window: Window) -> String {
    match window.resets_at.and_then(clock) {
        Some(reset) => format!("{label} {} → {reset}", percent(window)),
        None => format!("{label} {}", percent(window)),
    }
}

/// How an account is named where the user has to tell accounts apart:
/// `'work' (you@example.com)`, or just `'work'` when nobody is signed in.
/// Names like `account2` say nothing about whose account it is.
pub fn who(name: &str, email: Option<&str>) -> String {
    match email {
        Some(email) => format!("'{name}' ({email})"),
        None => format!("'{name}'"),
    }
}

/// How an account's name is written where it is read rather than typed:
/// `default` is `Default`, `account2` is `Account 2`. A name the user chose
/// is shown as they wrote it.
pub fn label(name: &str) -> String {
    if name == crate::DEFAULT {
        return "Default".to_owned();
    }
    match name.strip_prefix("account") {
        Some(number) if !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()) => format!("Account {number}"),
        _ => name.to_owned(),
    }
}

/// Both windows, in the order Claude Code reports them, then the weekly
/// limit of a single model where the plan has one.
pub fn usage_labels(usage: &Usage) -> Vec<String> {
    let five = usage.five_hour.map(|w| window_label("5h", w));
    let seven = usage.seven_day.map(|w| window_label("7d", w));
    let scoped = usage.scoped.as_ref().map(|scoped| window_label(&format!("7d {}", scoped.model), scoped.window));
    five.into_iter().chain(seven).chain(scoped).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbered_accounts_are_spelled_out_and_chosen_names_are_kept() {
        assert_eq!(label("default"), "Default");
        assert_eq!(label("account1"), "Account 1");
        assert_eq!(label("account12"), "Account 12");
        assert_eq!(label("account"), "account");
        assert_eq!(label("accounting"), "accounting");
        assert_eq!(label("work"), "work");
    }
}
