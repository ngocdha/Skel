use super::*;
use pretty_assertions::assert_eq;
use serde_json::json;

fn mended(arguments: &str) -> String {
    let mut own = arguments.to_owned();
    mend(&mut own);
    own
}

/// What the arguments are as an object, if they are one.
fn object(arguments: &str) -> Option<Value> {
    serde_json::from_str::<Map<String, Value>>(arguments)
        .ok()
        .map(Value::Object)
}

#[test]
fn a_slip_that_can_mean_only_one_thing_is_mended() {
    for (slip, whole) in [
        // A line break, a tab and any other control character, as they are.
        ("{\"cmd\":\"ls\npwd\"}", r#"{"cmd":"ls\npwd"}"#),
        ("{\"cmd\":\"a\tb\r\n\"}", r#"{"cmd":"a\tb\r\n"}"#),
        ("{\"cmd\":\"\u{1b}[0m\"}", r#"{"cmd":"\u001b[0m"}"#),
        (
            "{\"cmd\":\"say \\\"hi\nyou\\\"\"}",
            r#"{"cmd":"say \"hi\nyou\""}"#,
        ),
        // Those between the strings are no slip, and stay.
        (
            "{\n\t\"cmd\": \"a\nb\"\n}\n",
            "{\n\t\"cmd\": \"a\\nb\"\n}\n",
        ),
        // The backslash of an expression.
        (
            r#"{"cmd":"grep -E '\d+\.py' a"}"#,
            r#"{"cmd":"grep -E '\\d+\\.py' a"}"#,
        ),
        (
            r#"{"cmd":"sed 's/(a)/\1\1/'"}"#,
            r#"{"cmd":"sed 's/(a)/\\1\\1/'"}"#,
        ),
        (
            "{\"cmd\":\"grep '\\w' a\nls\"}",
            r#"{"cmd":"grep '\\w' a\nls"}"#,
        ),
        // The object as a string.
        (
            r#""{\"cmd\":\"grep '\\\\d' a\\n\"}""#,
            r#"{"cmd":"grep '\\d' a\n"}"#,
        ),
        (r#" "{}" "#, "{}"),
    ] {
        assert_eq!(mended(slip), whole, "{slip}");
        assert!(object(slip).is_none() && object(whole).is_some(), "{slip}");
    }
}

/// These fail as they did before.
#[test]
fn whatever_is_in_doubt_or_cut_off_stays_as_it_came() {
    let mut doubtful: Vec<String> = [
        // Cut off: in a string, after one, and inside the string that holds the object.
        "{\"cmd\":\"rm -rf build\n",
        "{\"cmd\":\"rm -rf build\n\"",
        r#"{"cmd":"grep '\d"#,
        r#"{"cmd":"a\"#,
        r#""{\"cmd\":\"rm -rf /\"}"#,
        r#""{\"cmd\":\"rm -rf /\"""#,
        // More than one object, or none.
        "{\"cmd\":\"a\nb\"}{\"cmd\":\"c\"}",
        "[\"a\nb\"]",
        "\"a\nb\"",
        r#""ls""#,
        r#"["ls"]"#,
        "null",
        "1",
        "",
        "ls\npwd",
        // A quote that ends the string too early.
        "{\"cmd\":\"echo \"a\nb\"\"}",
        // JSON reads a tab and a backspace here. The folder and the word boundary are as likely.
        r#"{"cmd":"rmdir /s C:\Work\temp"}"#,
        r#"{"cmd":"grep -P '\bfoo\d' a"}"#,
        r#"{"cmd":"cd C:\users"}"#,
        r#"{"cmd":"dir \\server\Work"}"#,
        r#"{"cmd":"echo \u00e9\d"}"#,
        r#"{"cmd":"sed 's/\/usr\d//'"}"#,
        // No escape to JSON, but one to C, Python or a shell: Ctrl-C, Escape twice, a null, Ctrl-C again,
        // a line break, a picture and a space.
        r#"{"session_id":1,"input":"\x03"}"#,
        r#"{"session_id":1,"input":"\033"}"#,
        r#"{"session_id":1,"input":"\e"}"#,
        r#"{"cmd":"xargs -d '\0'"}"#,
        r#"{"session_id":1,"input":"\cC"}"#,
        r#"{"cmd":"printf 'a\12'"}"#,
        r#"{"cmd":"echo '\U0001F600'"}"#,
        r#"{"cmd":"echo '\N{SPACE}'"}"#,
        // Nor is any other letter worth a guess.
        r#"{"cmd":"dir C:\Work\Code"}"#,
        // With one line break as it is, the other can be two letters of a program.
        "{\"cmd\":\"cat > a.py <<E\nprint('a\\nb')\nE\"}",
        // The slip and the doubt are in two strings.
        r#"{"cmd":"grep '\d' a","workdir":"C:\temp"}"#,
        // A line that goes on, or a backslash too many.
        "{\"cmd\":\"rm -rf a \\\nb\"}",
        // The object in the string has a slip of its own.
        r#""{\"cmd\":\"a\nb\"}""#,
    ]
    .map(String::from)
    .into();
    // To leave one of these out, or to let it mean something to a shell, gives two commands.
    for sign in "|&;<>()$`' *?[]#~=%!{}^-_+,:@/".chars() {
        doubtful.push(format!(r#"{{"cmd":"rm -rf dist \{sign} src\d"}}"#));
    }
    for text in doubtful {
        assert_eq!(mended(&text), text);
        assert!(object(&text).is_none(), "{text}");
    }
    let whole = r#"{ "cmd" : "a\nb\\d\t\/" }"#;
    assert_eq!(mended(whole), whole);
}

/// Whoever reads the string as it was written, without any escape, reads the same command. So no mend
/// can turn a command into another one.
#[test]
fn a_mended_command_has_exactly_what_the_model_wrote() {
    let signs = [
        'd', 'n', 'x', '1', '.', '\\', '\n', '\t', '\'', '$', ';', ' ', '/',
    ];
    let mut count = 0;
    for first in signs {
        for second in signs {
            for third in signs {
                for fourth in signs {
                    let wrote = String::from_iter([first, second, third, fourth]);
                    let arguments = format!(r#"{{"cmd":"{wrote}"}}"#);
                    if object(&arguments).is_some() {
                        assert_eq!(mended(&arguments), arguments);
                    } else if let Some(object) = object(&mended(&arguments)) {
                        assert_eq!(object, json!({ "cmd": wrote }));
                        count += 1;
                    }
                }
            }
        }
    }
    assert!(count > 10_000, "{count}");
}
