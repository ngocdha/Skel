use regex::Regex;
use std::sync::LazyLock;

static OPENAI_KEY_REGEX: LazyLock<Regex> = LazyLock::new(|| compile_regex(r"sk-[A-Za-z0-9]{20,}"));
static AWS_ACCESS_KEY_ID_REGEX: LazyLock<Regex> =
    LazyLock::new(|| compile_regex(r"\bAKIA[0-9A-Z]{16}\b"));
static BEARER_TOKEN_REGEX: LazyLock<Regex> =
    LazyLock::new(|| compile_regex(r"(?i:\bBearer)[ \t]+[A-Za-z0-9._~+/-]{16,}=*"));
static SECRET_ASSIGNMENT_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    compile_regex(r#"(?i)\b(api[_-]?key|token|secret|password)\b(\s*[:=]\s*)(["']?)[^\s"']{8,}"#)
});
// `env` prints values with spaces unquoted. Mask through the end of the
// assignment line so the next diagnostic stays visible.
static COMMAND_SECRET_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    compile_regex(concat!(
        r"[\w+.-]+://[^\s/?#]*@\S*",
        r"|(?<escape>\\[nrt]|\b)",
        r"(?:sk-|github_pat_|gh[pousr]_|glpat-|xox[abeoprs]-|[sr]k_live_)[A-Za-z0-9_-]{20,}",
        r"|(?i)\b(?<assignment>(?:[a-z0-9]+[_-])*",
        r"(?:api[_-]?key|secret[_-]?access[_-]?key|secret[_-]?key|(?:_?auth)?token|_auth|secret",
        r"|(?:pg)?password|passwd|[a-z0-9]+[_-]pass)",
        r#"\b["']?[ \t]*[:=]\s*)[^\r\n]*"#,
    ))
});

/// Remove secret and keys from a String. This is done on best effort basis following some
/// well-known REGEX.
pub fn redact_secrets(input: String) -> String {
    let redacted = BEARER_TOKEN_REGEX.replace_all(&input, "Bearer [REDACTED_SECRET]");
    let redacted = OPENAI_KEY_REGEX.replace_all(&redacted, "[REDACTED_SECRET]");
    let redacted = AWS_ACCESS_KEY_ID_REGEX.replace_all(&redacted, "[REDACTED_SECRET]");
    let redacted = SECRET_ASSIGNMENT_REGEX.replace_all(&redacted, "$1$2$3[REDACTED_SECRET]");

    redacted.to_string()
}

/// Redact command text and diagnostics before recording them in history.
/// Headers and shell arguments can contain multiple credentials or quoted values.
pub fn redact_command_history(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    if lower.contains("authorization:")
        || lower.contains("cookie:")
        || lower.contains("sshpass")
        || lower.contains("--password")
        || lower
            .split_whitespace()
            .any(|arg| matches!(arg.trim_matches(['\'', '"']), "--token" | "--api-key"))
        || lower.contains("--user=")
        || (lower.contains("curl")
            && lower.split_whitespace().any(|arg| {
                matches!(arg, "--user" | "--cookie")
                    || arg.starts_with("--cookie=")
                    || arg.starts_with("-u")
                    || arg.starts_with("-b")
            }))
        || has_short_password_flag(text)
    {
        return "[REDACTED_SECRET]".to_string();
    }

    let redacted = BEARER_TOKEN_REGEX.replace_all(text, "Bearer [REDACTED_SECRET]");
    let redacted = AWS_ACCESS_KEY_ID_REGEX.replace_all(&redacted, "[REDACTED_SECRET]");
    COMMAND_SECRET_REGEX
        .replace_all(&redacted, "$escape$assignment[REDACTED_SECRET]")
        .into_owned()
}

/// `-p` means a password only for a few tools; elsewhere it is a port,
/// a parent directory or a preserve flag. MySQL takes the value attached
/// (`-pVALUE`, while a bare `-p` prompts), and registry logins take it as
/// the next argument. Case matters: `-P` is MySQL's port.
fn has_short_password_flag(text: &str) -> bool {
    let words = || {
        text.split_whitespace()
            .map(|word| word.trim_matches(['\'', '"']))
    };
    let names = || words().map(|word| word.rsplit('/').next().unwrap_or(word));
    let mysql = names().any(|name| name.starts_with("mysql") || name.starts_with("mariadb"));
    let login = words().any(|word| word == "login")
        && names().any(|name| {
            matches!(
                name,
                "docker" | "podman" | "nerdctl" | "buildah" | "skopeo" | "helm" | "oras" | "crane"
            )
        });
    words().any(|word| {
        word.strip_prefix("-p")
            .is_some_and(|value| (mysql && !value.is_empty()) || login)
    })
}

fn compile_regex(pattern: &str) -> Regex {
    match Regex::new(pattern) {
        Ok(regex) => regex,
        Err(err) => panic!("invalid regex pattern `{pattern}`: {err}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn redacts_supported_bearer_tokens() {
        let cases = [
            (
                "Bearer abcde+fghijklmnopqrstuvwxyz012345",
                "Bearer [REDACTED_SECRET]",
            ),
            (
                "Bearer abcdefghijklmnop+secret_suffix",
                "Bearer [REDACTED_SECRET]",
            ),
            (
                "Bearer sk-abcdefghijklmnopqrst+secret_suffix",
                "Bearer [REDACTED_SECRET]",
            ),
            (
                "Bearer AKIAABCDEFGHIJKLMNOP/~secret_suffix",
                "Bearer [REDACTED_SECRET]",
            ),
            (
                "Bearer AbcdefghijklMN09._~+/-==; echo done",
                "Bearer [REDACTED_SECRET]; echo done",
            ),
            (
                "authorization: bEaReR\tabcdefghijklmnop",
                "authorization: Bearer [REDACTED_SECRET]",
            ),
            ("Bearer   abcdefghijklmnop", "Bearer [REDACTED_SECRET]"),
        ];

        for (input, expected) in cases {
            assert_eq!(redact_secrets(input.to_string()), expected);
        }
    }

    #[test]
    fn avoids_bearer_false_positives() {
        let cases = [
            "Bearer of good news",
            "Bearer abcdefghijklmno",
            "NotABearer abcdefghijklmnop",
            "Bearerabcdefghijklmnop",
            "Bearer\nabcdefghijklmnop",
            "Bearer\u{a0}abcdefghijklmnop",
            "Bearer abcdefghijklmno\u{212a}",
        ];

        for input in cases {
            assert_eq!(redact_secrets(input.to_string()), input);
        }
    }

    #[test]
    fn redacts_command_credentials() {
        for input in [
            "docker login -p hunter2 registry.example",
            "docker login -u me -phunter2",
            "/usr/bin/podman login --username me -p hunter2",
            "mysql -u root -phunter2 app",
            "mysqldump -p'hunter2' app > dump.sql",
            "sh probe.sh --token private-value",
        ] {
            assert_eq!(
                redact_command_history(input),
                "[REDACTED_SECRET]",
                "{input}"
            );
        }

        // Built at run time so secret scanners do not flag the fixtures.
        let tail = "0123456789abcdefghijKLMN";
        let cases = [
            ("export SECRET_KEY=abc123".to_string(), "export SECRET_KEY="),
            ("DB_PASS=hunter2 ./migrate".to_string(), "DB_PASS="),
            ("GITHUB_TOKEN=abc ./release".to_string(), "GITHUB_TOKEN="),
            ("PGPASSWORD=abc psql".to_string(), "PGPASSWORD="),
            (
                "git clone https://me:abc@example.com/r.git".to_string(),
                "git clone ",
            ),
            (format!("echo xox{}-1234567890-{tail}", "b"), "echo "),
            (format!("echo glp{}-{tail}", "at"), "echo "),
            (format!("echo sk_{}_{tail}", "live"), "echo "),
        ];
        for (input, kept) in cases {
            assert_eq!(
                redact_command_history(&input),
                format!("{kept}[REDACTED_SECRET]"),
                "{input}"
            );
        }
    }

    #[test]
    fn keeps_ordinary_commands() {
        let cases = [
            "mkdir -p build/out",
            "ssh -p 2222 host uptime",
            "cargo test -p codex-secrets",
            "docker run -p 8080:80 nginx",
            "gh auth login -p ssh",
            "git log -p",
            "mysql -p app",
            "mysql -P3306 -u root app",
            "cat tests/test_password_reset.py",
            "SECRET_FILE=/run/secrets/db TOKEN_FILE=/run/token ./serve",
            "echo pass: ok",
            "ls xoxb-short glpat-short sk_live_short",
            "/home/user/project",
        ];

        for input in cases {
            assert_eq!(redact_command_history(input), input);
        }
    }
}
