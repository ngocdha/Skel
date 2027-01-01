//! What the desktop window hears of earlier messages and sessions: where a session can go back to,
//! what the sessions of this computer used, and which of them say some words.

use std::path::PathBuf;

use serde::Deserialize;
use serde::Serialize;

use crate::lossy;
use crate::window::Listed;

/// A session that begins with what another one had by then. The other one stays as it is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fork {
    pub session: String,
    /// The turn that it goes back to before. Without it, it has all of the turns that are over.
    pub before: Option<String>,
}

/// A turn that a message of the person began.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Point {
    pub turn: String,
    pub said: String,
    /// When it began, in seconds since 1970.
    pub at: Option<u64>,
    /// How many files Skel edited in it, and how many commands ran.
    pub files: usize,
    pub commands: usize,
}

/// What going back to before a turn does to the files.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Back {
    pub turn: String,
    /// Names exactly the files that would change, as they are now.
    pub digest: String,
    /// They would be as they were before the turn.
    #[serde(serialize_with = "lossy::paths")]
    pub files: Vec<PathBuf>,
    /// They stay as they are, each with why.
    pub stays: Vec<String>,
    /// The commands that ran since. What those changed is on no record.
    pub commands: Vec<String>,
    /// Why nothing could be told, for the person.
    pub fault: Option<String>,
}

/// How much of a plan is used, as the account's server said it with an answer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limits(pub Vec<Limit>);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limit {
    /// How long the time is that it is for.
    pub minutes: Option<u64>,
    /// The share that is used, in percent.
    pub used: u32,
    /// When it begins anew, in seconds since 1970.
    pub resets: Option<u64>,
}

impl Limit {
    /// What it is called.
    pub fn name(&self) -> String {
        match self.minutes {
            Some(300) => "5 hours".into(),
            Some(10_080) => "Week".into(),
            Some(1_440) => "Day".into(),
            Some(minutes) if minutes % 1_440 == 0 => format!("{} days", minutes / 1_440),
            Some(minutes) if minutes % 60 == 0 => format!("{} hours", minutes / 60),
            Some(minutes) => format!("{minutes} minutes"),
            None => "Plan".into(),
        }
    }

    /// How long until it begins anew, where `now` is in seconds since 1970.
    pub fn left(&self, now: u64) -> Option<String> {
        let seconds = self.resets?.checked_sub(now)?;
        let (hours, minutes) = (seconds / 3_600, seconds % 3_600 / 60);
        Some(match (hours / 24, hours % 24) {
            (0, 0) => format!("{} min", minutes.max(1)),
            (0, hours) => format!("{hours} h {minutes} min"),
            (days, hours) => format!("{days} d {hours} h"),
        })
    }
}

/// What the saved sessions used, of one model on one day.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Spent {
    /// The day, as `2026-12-30`, where this computer is.
    pub day: String,
    pub model: String,
    pub profile: String,
    pub requests: u64,
    pub input: u64,
    /// The part of the input that the server had already.
    pub cached: u64,
    /// The part that it wrote to its cache, which can cost more.
    #[serde(default)]
    pub written: u64,
    pub output: u64,
    /// In US dollars, where the profile names a price.
    pub cost: Option<f64>,
}

/// What was read for [`Spent`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Spending {
    pub days: u32,
    pub rows: Vec<Spent>,
    pub sessions: usize,
    /// There is more, which was not read: it would have taken too long.
    pub cut: bool,
}

/// The sessions that say some words.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saying {
    pub words: String,
    /// The last used first, each with the place.
    pub sessions: Vec<(Listed, String)>,
    /// There can be more: the search stopped at its limit.
    pub cut: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_limit_says_its_time_and_what_is_left_of_it() {
        let of = |minutes| Limit {
            minutes,
            ..Limit::default()
        };
        let names = [300, 10_080, 1_440, 2_880, 120, 90].map(|own| of(Some(own)).name());
        let said = ["5 hours", "Week", "Day", "2 days", "2 hours", "90 minutes"];
        assert_eq!(names, said);
        assert_eq!(of(None).name(), "Plan");
        let left = |resets| {
            let own = Limit {
                resets: Some(resets),
                ..Limit::default()
            };
            own.left(1_000)
        };
        assert_eq!(left(1_010).as_deref(), Some("1 min"));
        assert_eq!(left(1_000 + 7_380).as_deref(), Some("2 h 3 min"));
        assert_eq!(left(1_000 + 93_600).as_deref(), Some("1 d 2 h"));
        // It is over, so what was said of it is no longer so.
        assert_eq!(left(999), None);
        assert_eq!(of(None).left(0), None);
    }
}
