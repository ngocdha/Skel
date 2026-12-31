//! `skel extensions import`: the MCP servers that Claude Code or Codex have on this computer, as
//! extensions that wait for the person's yes. It starts none and approves none. A value that such a
//! file gives a variable is often a key, so only the variable's name is taken.

use std::ffi::OsStr;
use std::ffi::OsString;
use std::path::Path;
use std::path::PathBuf;

use anyhow::Context as _;
use anyhow::ensure;
use codex_config::TomlValue;
use serde_json::Value;

use super::approvals::is_name;

/// A server as the other program has it.
#[derive(Debug, PartialEq, Eq)]
struct Server {
    name: String,
    /// Which program has it, for the description.
    from: &'static str,
    program: String,
    arguments: Vec<String>,
    variables: Vec<String>,
}

/// Takes the servers of `file`, or of the places where those programs keep them. Returns what there
/// is to say.
pub fn run(home: &Path, file: Option<&Path>, user: Option<&Path>) -> anyhow::Result<String> {
    let files = match (file, user) {
        (Some(file), _) => vec![file.to_path_buf()],
        (None, Some(user)) => [".claude.json", ".codex/config.toml"]
            .map(|name| user.join(name))
            .into_iter()
            .filter(|file| file.is_file())
            .collect(),
        (None, None) => vec![],
    };
    let search = std::env::var_os("PATH").unwrap_or_default();
    let mut said = String::new();
    let mut wrote = false;
    for file in &files {
        let text = std::fs::read_to_string(file)
            .with_context(|| format!("read {}", file.display()))?;
        // The file can hold keys, so what is wrong with it is told without its words.
        let all = all(file, &text)
            .with_context(|| format!("{} is not as its program writes it", file.display()))?;
        for (name, server) in all {
            let written = server.and_then(|own| Ok((write(home, &own, &search)?, own.name)));
            let line = match written {
                Ok((more, name)) => {
                    wrote = true;
                    format!("mcp/{name} waits for you.{more}\n")
                }
                Err(why) => format!("{name} is left out: {why:#}\n"),
            };
            said.push_str(&line);
        }
    }
    if said.is_empty() {
        said = match file {
            Some(file) => format!("{} has no MCP server\n", file.display()),
            None => "Neither Claude Code nor Codex has an MCP server in your home. To take those of \
                     another file, name it\n"
                .into(),
        };
    }
    if wrote {
        said.push_str(
            "\nLook at each and answer with: skel extensions approve mcp/NAME\n\
             A session then tells which tools it has. Add those that the model may use to its \
             extension.toml, as \"tool NAME\", and \"network\" if it needs that.\n",
        );
    }
    Ok(said)
}

type Found = (String, anyhow::Result<Server>);

fn all(file: &Path, text: &str) -> Option<Vec<Found>> {
    let is_toml = file.extension() == Some(OsStr::new("toml"));
    let (servers, from) = match is_toml {
        true => {
            let all: TomlValue = text.parse().map(TomlValue::Table).ok()?;
            let all = serde_json::to_value(all).ok()?;
            (all.get("mcp_servers").cloned(), "Codex")
        }
        false => {
            let all: Value = serde_json::from_str(text).ok()?;
            (all.get("mcpServers").cloned(), "Claude Code")
        }
    };
    let Some(servers) = servers else {
        return Some(vec![]);
    };
    let servers = servers.as_object()?.iter();
    Some(servers.map(|(name, own)| (name.clone(), server(name, own, from))).collect())
}

fn server(name: &str, own: &Value, from: &'static str) -> anyhow::Result<Server> {
    let program = own["command"].as_str().filter(|own| !own.trim().is_empty());
    let program = program.context("it is reached over HTTP, and Skel only starts programs here")?;
    let arguments = own["args"].as_array().into_iter().flatten();
    let arguments: Option<Vec<String>> =
        arguments.map(|own| own.as_str().map(str::to_owned)).collect();
    let arguments = arguments.context("its arguments are not all text")?;
    let given = own["env"].as_object().into_iter().flatten();
    let mut variables: Vec<String> = given.map(|(name, _)| name.clone()).collect();
    // Codex names those that it passes on in a list of their own.
    let passed = own["env_vars"].as_array().into_iter().flatten();
    variables.extend(passed.filter_map(Value::as_str).map(str::to_owned));
    let lower = name.to_ascii_lowercase();
    let name: String = lower
        .chars()
        .map(|c| match c {
            'a'..='z' | '0'..='9' | '-' | '_' => c,
            _ => '-',
        })
        .collect();
    let name = name.trim_matches(['-', '_']).to_owned();
    ensure!(is_name(&name), "its name cannot be that of a folder here");
    Ok(Server {
        name,
        from,
        program: program.to_owned(),
        arguments,
        variables,
    })
}

/// Makes the folder of the extension. Returns what the person has to do beside the yes.
fn write(home: &Path, own: &Server, search: &OsString) -> anyhow::Result<String> {
    let program = whole(&own.program, search)
        .with_context(|| format!("there is no program {} here", own.program))?;
    let words = std::iter::once(program.to_str().context("its path is not all text")?);
    let words: Vec<&str> = words
        .chain(own.arguments.iter().map(String::as_str))
        .collect();
    // The line in the file has no quotes, so that nobody has to wonder what they do.
    ensure!(
        words
            .iter()
            .all(|word| !word.is_empty() && !word.contains(|c: char| c.is_whitespace() || c.is_control())),
        "its command has a space in a word, which a run line cannot have. Put the command into a \
         script of the extension"
    );
    ensure!(
        !crate::export::holds_key(&own.arguments.join(" ")),
        "its arguments seem to have a key in them, which would be written where commands read it. Give \
         the server that value in a variable, if it takes one"
    );
    let mut may = vec![format!("run {}", words.join(" "))];
    may.extend(own.variables.iter().map(|name| format!("variable {name}")));
    let text = |own: &str| TomlValue::String(own.to_owned()).to_string();
    let rows: String = may.iter().map(|own| format!("  {},\n", text(own))).collect();
    let about = format!(
        "description = {}\nmay = [\n{rows}]\n",
        text(&format!("{}, as {} has it", own.name, own.from))
    );
    let folder = home.join("extensions/mcp").join(&own.name);
    ensure!(
        !folder.exists() && !folder.is_symlink(),
        "{} is there already",
        folder.display()
    );
    std::fs::create_dir_all(&folder).with_context(|| format!("make {}", folder.display()))?;
    std::fs::write(folder.join("extension.toml"), about).context("write its extension.toml")?;
    Ok(match own.variables.as_slice() {
        [] => String::new(),
        names => {
            let seen: Vec<&str> = names
                .iter()
                .map(String::as_str)
                .filter(|name| !crate::config::is_secret_name(name))
                .collect();
            let seen = match seen.is_empty() {
                true => String::new(),
                false => format!(" Commands see {} too, as its name tells of no secret.", seen.join(", ")),
            };
            format!(
                " Set {} in {}: the value was not copied.{seen}",
                names.join(", "),
                home.join(".env").display()
            )
        }
    })
}

/// The program by its whole path. A folder of `PATH` that is not named whole is passed over: it would
/// be another one in each project.
fn whole(program: &str, search: &OsString) -> Option<PathBuf> {
    let own = Path::new(program);
    if own.is_absolute() {
        return own.is_file().then(|| own.to_path_buf());
    }
    if program.contains('/') {
        return None;
    }
    std::env::split_paths(search)
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join(program))
        .find(|file| file.is_file())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::extensions::Extensions;

    #[test]
    fn servers_become_extensions_that_wait_and_no_value_is_copied() {
        let home = tempfile::tempdir().unwrap();
        let user = tempfile::tempdir().unwrap();
        std::fs::write(
            user.path().join(".claude.json"),
            r#"{"theme": "dark", "mcpServers": {
                "My Tracker": {"command": "/bin/cat", "args": ["--serve", "a=b"],
                    "env": {"TRACKER_TOKEN": "planted-value"}},
                "far": {"type": "http", "url": "https://x.example/mcp"},
                "keyed": {"command": "/bin/cat", "args": ["--api-key=planted-argument"]},
                "gone": {"command": "no-such-program-here"},
                "spaced": {"command": "/bin/cat", "args": ["a b"]}
            }}"#,
        )
        .unwrap();
        std::fs::create_dir(user.path().join(".codex")).unwrap();
        std::fs::write(
            user.path().join(".codex/config.toml"),
            "model = 'm'\n[mcp_servers.docs]\ncommand = 'sh'\nenv_vars = ['DOCS_KEY']\n",
        )
        .unwrap();
        let said = run(home.path(), None, Some(user.path())).unwrap();
        for words in [
            "mcp/my-tracker waits for you. Set TRACKER_TOKEN in ",
            "far is left out: it is reached over HTTP",
            "gone is left out: there is no program",
            "spaced is left out: its command has a space",
            "mcp/docs waits for you.",
            "Commands see DOCS_KEY too",
            "keyed is left out: its arguments seem to have a key",
        ] {
            assert!(said.contains(words), "{words}: {said}");
        }
        let file = home.path().join("extensions/mcp/my-tracker/extension.toml");
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("run /bin/cat --serve a=b"), "{text}");
        assert!(text.contains("variable TRACKER_TOKEN"), "{text}");
        assert!(!text.contains("planted") && !said.contains("planted"));
        // It is one that Skel takes, and nobody has said yes to it.
        let found = Extensions::of(home.path()).look();
        assert!(found.approved.is_empty());
        let waits = |name: &str| found.waiting.iter().any(|own| own.name == name && own.asks);
        assert!(waits("my-tracker") && waits("docs"), "{:?}", found.problems);
        // Once more changes nothing of what is there.
        let again = run(home.path(), None, Some(user.path())).unwrap();
        assert!(again.contains("is there already"), "{again}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    }

    #[test]
    fn a_file_that_is_not_understood_is_told_without_its_words() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join("x.json");
        std::fs::write(&file, r#"{"mcpServers": ["planted-value"]}"#).unwrap();
        let why = format!("{:#}", run(home.path(), Some(&file), None).unwrap_err());
        assert!(why.contains("x.json") && !why.contains("planted"), "{why}");
        std::fs::write(&file, "{}").unwrap();
        let said = run(home.path(), Some(&file), None).unwrap();
        assert!(said.contains("has no MCP server"), "{said}");
    }
}
