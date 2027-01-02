//! Google's Antigravity CLI, `agy`, answering with Skel's prompt and Skel's tools alone.
//!
//! The unmodified program runs its own loop over the Agent Client Protocol. It is started in a
//! private folder with settings of its own, so that it finds none of the person's or the
//! project's rules, hooks, plugins and servers. Its built-in tools are left out, and each call
//! that it makes of Skel's waits until Skel has checked, asked about and run it.
#![cfg(unix)]

pub mod bridge;
mod flow;
pub mod session;

/// The releases that this was tried with. `agy` keeps one version at a time and replaces it by
/// itself, so that a single one could not be asked for.
pub const SERIES: &str = "1.6.";
/// The first of them that was tried.
pub const LEAST_PATCH: u64 = 7;

pub const EFFORTS: [&str; 3] = ["low", "medium", "high"];
pub const EFFORT: &str = "medium";

/// The models to choose from, by the names that `agy` has for them.
pub const MODELS: [(&str, &str); 4] = [
    ("gemini-4-neon", "Gemini Neon"),
    ("gemini-4-carbon", "Gemini Carbon"),
    ("gemini-helium", "Gemini Helium"),
    ("gemini-4-hydrogen", "Gemini Hydrogen"),
];

/// Whether a session may ask for `model`. Only Gemini's: others get the conversation under terms
/// of their own, and the orchestrators start agents that Skel doesn't see.
pub fn is_model(model: &str) -> bool {
    model.strip_prefix("gemini-").is_some_and(|rest| {
        !rest.is_empty()
            && !rest.contains("orchestrator")
            && rest
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-._".contains(&c))
    })
}

/// The tokens that a conversation may have. `agy` shortens one by itself at about 512,000, so
/// Skel has to do it earlier. A model that isn't known gets a smaller window.
pub fn window(model: &str) -> i64 {
    match MODELS.iter().any(|(own, _)| *own == model) {
        true => 400_000,
        false => 160_000,
    }
}

/// `agy` 1.6.7 cuts the middle out of a longer tool result, and offers a file that no tool of
/// Skel's serves.
pub const MAX_RESULT_BYTES: usize = 10_000;
/// The same as a limit for Skel's tools: history allows a fifth more, at four bytes a token.
pub const MAX_RESULT_TOKENS: usize = 2_000;

/// Whether this is a version that Skel works with.
pub(crate) fn is_version(version: &str) -> bool {
    version
        .strip_prefix(SERIES)
        .and_then(|patch| patch.parse::<u64>().ok())
        .is_some_and(|patch| patch >= LEAST_PATCH)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_geminis_own_models_are_taken() {
        for (own, _) in MODELS {
            assert!(is_model(own), "{own}");
            assert_eq!(window(own), 400_000);
        }
        assert_eq!(window("gemini-5-new"), 160_000);
        for other in [
            "gemini-",
            "gemini-pro-orchestrator",
            "claude-opus-5-5",
            "gemini-4 neon",
            "",
        ] {
            assert!(!is_model(other), "{other}");
        }
    }

    #[test]
    fn a_version_has_to_be_one_that_was_tried_or_a_later_fix_of_it() {
        for (version, fits) in [
            ("1.6.7", true),
            ("1.6.12", true),
            ("1.6.6", false),
            ("1.7.0", false),
            ("1.6", false),
            ("1.6.7-beta", false),
            ("", false),
        ] {
            assert_eq!(is_version(version), fits, "{version}");
        }
    }
}
