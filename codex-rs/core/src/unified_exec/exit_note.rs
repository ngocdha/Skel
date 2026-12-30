//! What the exit code of a command means where the code alone misleads a model: a search that found
//! nothing has not failed, and a command that memory ran out for has no fault to look for.

const NOTHING_FOUND: &str = "the search found nothing, which is no failure";
const DIFFERENT: &str = "the two differ, which is no failure";
const NO_MEMORY: &str = "the system ran out of memory meanwhile and stopped a program, probably this \
     one. Use less at a time, such as fewer jobs side by side";

/// How many programs this machine has stopped for want of memory since it started. No other system
/// says it.
pub(crate) fn stopped_for_memory() -> Option<u64> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let counts = std::fs::read_to_string("/proc/vmstat").ok()?;
    let own = counts.lines().find_map(|own| own.strip_prefix("oom_kill "));
    own?.trim().parse().ok()
}

/// A word on `code`, with which `command` ended. `before` is what [`stopped_for_memory`] said as it
/// began.
pub(crate) fn exit_note(command: &str, code: i32, before: Option<u64>) -> Option<&'static str> {
    if code == 0 {
        return None;
    }
    if before
        .zip(stopped_for_memory())
        .is_some_and(|(before, now)| now > before)
    {
        return Some(NO_MEMORY);
    }
    if code != 1 {
        return None;
    }
    // Which command of several it was that ended with it is known only for one, or for the last of
    // a pipe.
    let commands = codex_shell_command::bash::parse_shell_script_into_commands(command)?;
    if commands.len() > 1 && joined_otherwise(command) {
        return None;
    }
    let words: Vec<&str> = commands.last()?.iter().map(String::as_str).collect();
    let [program, rest @ ..] = words.as_slice() else {
        return None;
    };
    match program.rsplit('/').next()? {
        "grep" | "egrep" | "fgrep" | "zgrep" | "rg" | "pgrep" => Some(NOTHING_FOUND),
        "diff" | "cmp" => Some(DIFFERENT),
        "git" => match rest {
            ["grep", ..] => Some(NOTHING_FOUND),
            ["diff", options @ ..]
                if options
                    .iter()
                    .any(|own| matches!(*own, "--exit-code" | "--quiet" | "--no-index")) =>
            {
                Some(DIFFERENT)
            }
            _ => None,
        },
        _ => None,
    }
}

/// Whether anything but a pipe joins the commands of a script, outside its quotes.
fn joined_otherwise(script: &str) -> bool {
    let (mut quote, mut escaped, mut bare) = (None, false, String::new());
    for c in script.trim().chars() {
        match (quote, c) {
            _ if escaped => escaped = false,
            (None | Some('"'), '\\') => escaped = true,
            (Some(own), c) if own == c => quote = None,
            (Some(_), _) => {}
            (None, '\'' | '"') => quote = Some(c),
            (None, c) => bare.push(c),
        }
    }
    bare.contains([';', '&', '\n']) || bare.contains("||")
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn a_search_that_finds_nothing_has_not_failed() {
        let note = |command: &str, code| exit_note(command, code, None);
        for command in [
            "grep -rn foo src",
            "rg 'a; b || c' .",
            "/usr/bin/grep x f",
            "cat f | grep -v \"a|b\"",
            "git grep -n foo",
        ] {
            assert_eq!(note(command, 1), Some(NOTHING_FOUND), "{command}");
        }
        for command in ["diff a b", "cmp a b", "git diff --no-index a b"] {
            assert_eq!(note(command, 1), Some(DIFFERENT), "{command}");
        }
        for (command, code) in [
            ("grep -rn foo src", 0),
            // It could not read something, or did not understand its arguments.
            ("grep -rn foo src", 2),
            ("cargo test", 1),
            ("git diff", 1),
            // Which of them it was is not known.
            ("cd src && grep foo a", 1),
            ("false; grep foo a", 1),
            ("grep foo a || true", 1),
            ("grep foo a | head", 1),
            ("grep foo a\nls", 1),
            ("(grep foo a)", 1),
        ] {
            assert_eq!(note(command, code), None, "{command} {code}");
        }
    }

    #[test]
    fn memory_is_named_only_where_the_system_stopped_something_meanwhile() {
        let Some(now) = stopped_for_memory() else {
            return;
        };
        assert_eq!(exit_note("make", 137, Some(now)), None);
        assert_eq!(exit_note("make", 137, None), None);
        // As if one was stopped since then.
        if let Some(before) = now.checked_sub(1) {
            assert_eq!(exit_note("make", 2, Some(before)), Some(NO_MEMORY));
            assert_eq!(exit_note("make", 0, Some(before)), None);
        }
    }
}
