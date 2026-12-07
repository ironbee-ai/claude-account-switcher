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

/// Both windows, in the order Claude Code reports them.
pub fn usage_labels(usage: &Usage) -> Vec<String> {
    let five = usage.five_hour.map(|w| window_label("5h", w));
    let seven = usage.seven_day.map(|w| window_label("7d", w));
    five.into_iter().chain(seven).collect()
}
