//! Which account a new Claude session should start on.
//!
//! The rule is "stay on the preferred account until it is nearly full, then
//! spill over to the next one in list order". Picking the least-used account
//! instead would send every teammate to the same account at once.

use crate::paths::Paths;
use crate::poll::SignIn;
use crate::profile::{Account, Config};
use crate::state::{self, Usage};

/// Percentage at which an account counts as full enough to leave.
pub const DEFAULT_THRESHOLD: f64 = 90.0;

#[derive(Debug, Clone)]
pub struct Candidate {
    pub name: String,
    /// Sessions can start on it: signed in, with the sign-in still there,
    /// and not as a sign-in an earlier account already has.
    pub signed_in: bool,
    /// Why not, for an account Claude Code was signed in to.
    pub sign_in: SignIn,
    /// The address the account is signed in as, when it is signed in.
    pub email: Option<String>,
    /// The organization the sign-in is for, when another account has the
    /// same address: it is then what tells the two apart.
    pub organization: Option<String>,
    /// The earlier account this one repeats the sign-in of. The two would
    /// share one limit, so this one is not used until it is signed in again.
    pub twin: Option<String>,
    /// Usage as it stands now (expired windows already emptied), if any was reported.
    pub usage: Option<Usage>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// The preferred account has room.
    Preferred,
    /// The preferred account is full or signed out; another one has room.
    SpilledOver,
    /// Nothing has room; the preferred account is used anyway.
    NothingFree,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Choice {
    pub index: usize,
    pub reason: Reason,
}

impl Candidate {
    /// The account's name with the address it is signed in as.
    pub fn who(&self) -> String {
        crate::fmt::who(&self.name, self.signed_in_as().as_deref())
    }

    /// The address, followed by the organization where that is needed.
    pub fn signed_in_as(&self) -> Option<String> {
        let email = self.email.as_ref()?;
        Some(match &self.organization {
            Some(organization) => format!("{email} · {organization}"),
            None => email.clone(),
        })
    }

    /// The fuller of the two windows. An account that never reported is
    /// treated as empty: trying it is the only way to find out.
    pub fn used(&self) -> f64 {
        let Some(usage) = &self.usage else { return 0.0 };
        [usage.five_hour, usage.seven_day]
            .into_iter()
            .flatten()
            .map(|w| w.used_percentage)
            .fold(0.0, f64::max)
    }

    /// Why the account cannot be used, for one that is not signed in.
    pub fn missing(&self) -> String {
        match (&self.twin, self.sign_in) {
            (Some(twin), _) => format!("on the same sign-in as {twin}"),
            (None, SignIn::LimitsOnly) => "used in the desktop app".to_owned(),
            // The desktop app runs on the default account and holds its sign-in.
            (None, SignIn::Gone) if self.name == crate::DEFAULT => "used in the desktop app".to_owned(),
            (None, SignIn::Gone) => "signed out".to_owned(),
            (None, SignIn::Usable) => "not signed in".to_owned(),
        }
    }

    pub fn has_room(&self, threshold: f64) -> bool {
        self.signed_in && self.used() < threshold
    }

    /// When the earliest window that is over the threshold empties again.
    pub fn frees_at(&self, threshold: f64) -> Option<i64> {
        let usage = self.usage.as_ref()?;
        [usage.five_hour, usage.seven_day]
            .into_iter()
            .flatten()
            .filter(|w| w.used_percentage >= threshold)
            .filter_map(|w| w.resets_at)
            // Both windows must empty before the account has room again.
            .max()
    }
}

/// Every account with its sign-in state and usage as of `now`, in list
/// order, plus the index of the preferred account.
pub fn candidates(paths: &Paths, config: &Config, now: i64) -> (Vec<Candidate>, usize) {
    let preferred = config.current_profile();
    let profiles = config.profiles();
    let index = profiles.iter().position(|p| *p == preferred).unwrap_or(0);
    let accounts: Vec<Option<Account>> = profiles.iter().map(|profile| profile.account(paths)).collect();
    let all = profiles
        .iter()
        .enumerate()
        .map(|(at, profile)| {
            let twin = twin(&accounts, at).map(|earlier| profiles[earlier].name.clone());
            // Known only from the look at the Keychain that asking for limits takes.
            let sign_in = match &accounts[at] {
                Some(_) if config.polls_accounts() => SignIn::of(paths, &profile.name),
                _ => SignIn::Usable,
            };
            Candidate {
                name: profile.name.clone(),
                signed_in: accounts[at].is_some() && twin.is_none() && sign_in == SignIn::Usable,
                sign_in,
                email: accounts[at].as_ref().map(|account| account.email.clone()),
                organization: organization(&accounts, at),
                twin,
                // A record with both windows run out says nothing about the account.
                usage: state::load(paths, &profile.name)
                    .map(|u| u.at(now))
                    .filter(|u| u.five_hour.is_some() || u.seven_day.is_some()),
            }
        })
        .collect();
    (all, index)
}

/// The first earlier account with the same sign-in as the one at `at`.
fn twin(accounts: &[Option<Account>], at: usize) -> Option<usize> {
    let account = accounts[at].as_ref()?;
    accounts[..at].iter().position(|earlier| earlier.as_ref().is_some_and(|earlier| earlier.same_as(account)))
}

/// The organization of the account at `at`, when another account that is
/// not the same sign-in has its address too.
fn organization(accounts: &[Option<Account>], at: usize) -> Option<String> {
    let account = accounts[at].as_ref()?;
    let shared = accounts.iter().enumerate().any(|(other, earlier)| {
        other != at && earlier.as_ref().is_some_and(|earlier| earlier.email == account.email && !earlier.same_as(account))
    });
    account.organization_name.clone().filter(|_| shared)
}

/// Indices after `start`, wrapping around, ending just before `start`.
fn after(start: usize, len: usize) -> impl Iterator<Item = usize> + Clone {
    (1..len).map(move |step| (start + step) % len)
}

pub fn choose(candidates: &[Candidate], preferred: usize, threshold: f64) -> Choice {
    if candidates[preferred].has_room(threshold) {
        return Choice { index: preferred, reason: Reason::Preferred };
    }
    match after(preferred, candidates.len()).find(|&i| candidates[i].has_room(threshold)) {
        Some(index) => Choice { index, reason: Reason::SpilledOver },
        None => Choice { index: preferred, reason: Reason::NothingFree },
    }
}

/// The account to move to when the user says "this one is done": the next
/// one with room, or failing that the next signed-in one, since the recorded
/// numbers may be stale. `None` when there is no other signed-in account.
pub fn next_after(candidates: &[Candidate], current: usize, threshold: f64) -> Option<usize> {
    let mut others = after(current, candidates.len());
    others
        .clone()
        .find(|&i| candidates[i].has_room(threshold))
        .or_else(|| others.find(|&i| candidates[i].signed_in))
}

/// The account an open session should move to: the next one after `current`
/// that has room and that `skip` does not rule out.
pub fn next_with_room(
    candidates: &[Candidate],
    current: usize,
    threshold: f64,
    skip: impl Fn(&str) -> bool,
) -> Option<usize> {
    after(current, candidates.len())
        .find(|&i| candidates[i].has_room(threshold) && !skip(&candidates[i].name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Window;

    fn candidate(name: &str, five: Option<f64>, seven: Option<f64>) -> Candidate {
        let window = |p: f64| Window { used_percentage: p, resets_at: Some(p as i64 * 100) };
        Candidate {
            name: name.into(),
            signed_in: true,
            sign_in: SignIn::Usable,
            email: None,
            organization: None,
            twin: None,
            usage: (five.is_some() || seven.is_some()).then(|| Usage {
                five_hour: five.map(window),
                seven_day: seven.map(window),
                updated_at: 0,
            }),
        }
    }

    fn signed_out(name: &str) -> Candidate {
        Candidate { signed_in: false, ..candidate(name, None, None) }
    }

    /// A home with the default account and two more, each signed in as the
    /// given (address, user, organization).
    fn home_with(tag: &str, sign_ins: [(&str, &str, &str); 3]) -> (Paths, Config) {
        let home = std::env::temp_dir().join(format!("cas-select-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let paths = Paths::with_home(&home);
        let mut config = Config::default();
        config.add(&paths, "account1").unwrap();
        config.add(&paths, "account2").unwrap();
        for (profile, (email, user, organization)) in config.profiles().iter().zip(sign_ins) {
            let file = profile.claude_json(&paths);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            let oauth = serde_json::json!({
                "emailAddress": email,
                "accountUuid": user,
                "organizationUuid": organization,
                "organizationName": format!("{organization} Inc"),
            });
            std::fs::write(file, serde_json::json!({ "oauthAccount": oauth }).to_string()).unwrap();
        }
        (paths, config)
    }

    #[test]
    fn a_repeated_sign_in_is_not_an_account_to_use() {
        let me = ("me@example.com", "user-1", "org-1");
        let (paths, config) = home_with("twin", [me, ("you@example.com", "user-2", "org-1"), me]);
        let (all, _) = candidates(&paths, &config, 0);

        assert!(all[0].signed_in && all[1].signed_in, "two users of one organization are two accounts");
        assert_eq!((all[2].signed_in, all[2].twin.as_deref()), (false, Some("default")));
        assert_eq!(all[2].missing(), "on the same sign-in as default");
        assert!(!all[2].has_room(90.0));
        assert_eq!(all[2].email.as_deref(), Some("me@example.com"));
    }

    #[test]
    fn one_address_in_two_organizations_is_two_accounts() {
        let (paths, config) = home_with(
            "orgs",
            [("me@example.com", "user-1", "Own"), ("me@example.com", "user-1", "Team"), ("you@example.com", "user-2", "Team")],
        );
        let (all, _) = candidates(&paths, &config, 0);

        assert!(all.iter().all(|account| account.signed_in && account.twin.is_none()));
        assert_eq!(all[0].signed_in_as().as_deref(), Some("me@example.com · Own Inc"));
        assert_eq!(all[1].who(), "'account1' (me@example.com · Team Inc)");
        assert_eq!(all[2].signed_in_as().as_deref(), Some("you@example.com"), "an address of its own needs no organization");
    }

    #[test]
    fn who_names_the_account_with_its_address() {
        let known = Candidate { email: Some("you@example.com".into()), ..candidate("account2", None, None) };
        assert_eq!(known.who(), "'account2' (you@example.com)");
        assert_eq!(signed_out("account3").who(), "'account3'");
    }

    #[test]
    fn stays_on_preferred_while_it_has_room() {
        let all = [candidate("a", Some(89.9), Some(10.0)), candidate("b", None, None)];
        assert_eq!(choose(&all, 0, 90.0), Choice { index: 0, reason: Reason::Preferred });
    }

    #[test]
    fn either_window_over_threshold_counts_as_full() {
        let weekly_full = [candidate("a", Some(5.0), Some(95.0)), candidate("b", Some(50.0), None)];
        assert_eq!(choose(&weekly_full, 0, 90.0), Choice { index: 1, reason: Reason::SpilledOver });
    }

    #[test]
    fn spills_in_list_order_starting_after_preferred_and_wraps() {
        let all = [
            candidate("a", Some(10.0), None),
            candidate("b", Some(99.0), None),
            candidate("c", Some(99.0), None),
        ];
        // Preferred is "b": "c" is full too, so it wraps around to "a".
        assert_eq!(choose(&all, 1, 90.0), Choice { index: 0, reason: Reason::SpilledOver });
    }

    #[test]
    fn skips_signed_out_accounts() {
        let all = [candidate("a", Some(95.0), None), signed_out("b"), candidate("c", None, None)];
        assert_eq!(choose(&all, 0, 90.0).index, 2);
        let preferred_signed_out = [signed_out("a"), candidate("b", None, None)];
        assert_eq!(choose(&preferred_signed_out, 0, 90.0), Choice { index: 1, reason: Reason::SpilledOver });
    }

    #[test]
    fn keeps_preferred_when_nothing_has_room() {
        let all = [candidate("a", Some(95.0), None), candidate("b", Some(91.0), None)];
        assert_eq!(choose(&all, 0, 90.0), Choice { index: 0, reason: Reason::NothingFree });
        let alone = [candidate("a", Some(95.0), None)];
        assert_eq!(choose(&alone, 0, 90.0).reason, Reason::NothingFree);
    }

    #[test]
    fn next_prefers_room_then_any_signed_in_account() {
        let all = [
            candidate("a", Some(10.0), None),
            candidate("b", Some(99.0), None),
            candidate("c", Some(20.0), None),
        ];
        assert_eq!(next_after(&all, 0, 90.0), Some(2), "b is full, so c");
        let all_full = [candidate("a", Some(99.0), None), candidate("b", Some(99.0), None)];
        assert_eq!(next_after(&all_full, 0, 90.0), Some(1), "numbers may be stale: still move on");
        assert_eq!(next_after(&[candidate("a", None, None), signed_out("b")], 0, 90.0), None);
    }

    #[test]
    fn open_session_moves_only_to_an_account_with_room_that_is_not_ruled_out() {
        let all = [
            candidate("a", Some(95.0), None),
            candidate("b", Some(20.0), None),
            candidate("c", Some(30.0), None),
        ];
        assert_eq!(next_with_room(&all, 0, 90.0, |_| false), Some(1));
        assert_eq!(next_with_room(&all, 0, 90.0, |name| name == "b"), Some(2));
        assert_eq!(next_with_room(&all, 0, 90.0, |_| true), None);
        // Unlike `next_after`, it never falls back to a full account.
        let full = [candidate("a", Some(95.0), None), candidate("b", Some(99.0), None)];
        assert_eq!(next_with_room(&full, 0, 90.0, |_| false), None);
    }

    #[test]
    fn frees_at_waits_for_every_full_window() {
        let both = candidate("a", Some(95.0), Some(92.0));
        assert_eq!(both.frees_at(90.0), Some(9500));
        let one = candidate("a", Some(95.0), Some(20.0));
        assert_eq!(one.frees_at(90.0), Some(9500));
        assert_eq!(candidate("a", Some(10.0), None).frees_at(90.0), None);
    }
}
