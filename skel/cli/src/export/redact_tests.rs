//! Unit tests for redacting API keys, paths, and user names from exported session traces (`export/redact.rs`).

#![allow(clippy::expect_used, clippy::unwrap_used)]

use serde_json::json;

use super::*;

fn redactor() -> Redactor {
    Redactor::of(
        vec!["planted value".into(), "none".into()],
        Some(Path::new("/home/ngoc")),
        Path::new("/home/ngoc/My Work"),
        vec!["ngoc".into(), "root".into()],
        Some("Box.example.org".into()),
    )
}

#[test]
fn keys_of_every_kind_are_taken_out() {
    let redactor = redactor();
    // Put together here so that no scanner takes them for keys.
    let tail = "0123456789abcdefghijKLMN";
    for (before, key, after) in [
        ("the ", "planted value".to_string(), " here"),
        ("", format!("sk-{}-api03-{tail}", "ant"), " is it"),
        ("x ", format!("ghp_{tail}"), ""),
        ("x ", format!("github_pat_{tail}"), ""),
        ("", format!("eyJ{tail}.{tail}.{tail}"), "\n"),
        ("Authorization: Bearer ", tail.to_string(), ""),
        ("authorization: Basic ", "dXNlcjpwYXNz".to_string(), ""),
        (
            "export DEEPSEEK_API_KEY=",
            "short-key-1".to_string(),
            "\nls",
        ),
        (
            "{\"api_key\": \"",
            "short-key-1".to_string(),
            "\", \"model\": 1}",
        ),
        (
            "{\\\"password\\\": \\\"",
            "short-key-1".to_string(),
            "\\\"}",
        ),
        ("https://me:", "pa55".to_string(), "@example.com/x"),
        ("Cookie: ", "session=0123456789; b=1".to_string(), ""),
        (
            "",
            format!("-----BEGIN PRIVATE KEY-----\n{tail}\n-----END PRIVATE KEY-----"),
            "\n",
        ),
        ("", format!("-----BEGIN RSA PRIVATE KEY-----\n{tail}"), ""),
        // Short ones, where something says that it is one.
        ("psql --password ", "x1".to_string(), " -h db"),
        ("run --db-password=", "x1".to_string(), " now"),
        ("run --api-key '", "x1".to_string(), "' now"),
        ("PGPASSWORD=", "x1".to_string(), " psql"),
        ("{\"password\": \"", "x1".to_string(), "\"}"),
        ("curl -s -u me:", "x1".to_string(), " https://example.com"),
        (
            "curl --user 'me:",
            "x1".to_string(),
            "' https://example.com",
        ),
        ("curl -X POST \\\n  -u me:", "x1".to_string(), " x"),
        ("curl -H 'A: a; q=1' -u me:", "x1".to_string(), " x"),
        (
            "\"password\": \"",
            "correct horse battery".to_string(),
            "\"",
        ),
        ("mysql -u me -p", "x1".to_string(), " db"),
        ("sshpass -p ", "x1".to_string(), " ssh me@example.com"),
        (
            "https://b.example.com/f?X-Amz-Expires=60&X-Amz-Signature=",
            "ab12".to_string(),
            "&x=1",
        ),
        (
            "https://a.example.net/f?sv=2&sig=",
            "a%2Fb%3D".to_string(),
            " end",
        ),
        ("id ", format!("ASIA{}", "ABCDEFGH23456789"), "."),
    ] {
        let said = redactor.text(&format!("{before}{key}{after}"));
        assert_eq!(said, format!("{before}{SECRET}{after}"), "{key}");
    }
}

#[test]
fn ordinary_words_stay() {
    let text = "none of the tokens: 12000, a task-list-of-some-long-name and max_tokens = 4096; \
                see https://example.com:8080/a@b, git@example.com, /usr/share and boxes for ngocanh; \
                run --token-file /run/t --max-tokens 5 -u me, cp -p a b, password: String and \
                https://example.com/list?page=2&sort=signature, curl -u https://example.com";
    assert_eq!(redactor().text(text), text);
}

#[test]
fn places_and_names_get_words_that_stand_for_them() {
    let redactor = redactor();
    for (text, said) in [
        ("/home/ngoc/My Work/src/a.rs:3", "<project>/src/a.rs:3"),
        ("file:///home/ngoc/My%20Work/src", "file://<project>/src"),
        ("cd '/home/ngoc/My Work'", "cd '<project>'"),
        (
            "/home/ngoc/My Workshop /home/ngoc/.skel",
            "~/My Workshop ~/.skel",
        ),
        ("/home/ngocanh", "/home/ngocanh"),
        (
            "ngoc@box:~$ Ngoc's /tmp/run-ngoc/x",
            "<user>@<host>:~$ <user>'s /tmp/run-<user>/x",
        ),
        ("on box.example.org.", "on <host>."),
    ] {
        assert_eq!(redactor.text(text), said, "{text}");
    }
}

#[test]
fn a_record_stays_json_and_keeps_its_own_words() {
    let redactor = Redactor::of(
        vec![],
        None,
        Path::new("/w/user"),
        vec!["user".into()],
        None,
    );
    let arguments = json!({ "cmd": "echo \"token=abcdefgh1234\"", "workdir": "/w/user/a" });
    let line = redactor.line(json!({
        "type": "user",
        "payload": {
            "role": "user",
            "n": 1.5,
            "arguments": arguments.to_string(),
            "changes": { "/w/user/a.rs": { "type": "add", "content": "\u{9b}31m\u{e0001}é\n" } },
            "git": { "repository_url": "https://example.com/me/x" },
            "creator_account_id": "abc",
        },
    }));
    assert!(!line.contains(['\u{9b}', '\u{e0001}', '\n']), "{line:?}");
    let read: Value = serde_json::from_str(&line).unwrap();
    let inner = json!({ "cmd": "echo \"token=[REDACTED_SECRET]\"", "workdir": "<project>/a" });
    let own = &read["payload"];
    let given: Value = serde_json::from_str(own["arguments"].as_str().unwrap()).unwrap();
    assert_eq!(given, inner);
    assert_eq!(
        (&read["type"], &own["role"]),
        (&json!("user"), &json!("user"))
    );
    assert_eq!(own["n"], json!(1.5));
    let content = &own["changes"]["<project>/a.rs"]["content"];
    assert_eq!(content, "\u{9b}31m\u{e0001}é\n");
    assert_eq!(own["git"]["repository_url"], "<repository>");
    assert_eq!(own["creator_account_id"], "<account>");
}
