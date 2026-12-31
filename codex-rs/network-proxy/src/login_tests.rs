use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use pretty_assertions::assert_eq;

use super::*;

const REAL: &str = "gho_abcdefghijklmnopqrstuvwxyz0123456789";

fn sent(login: &Login, destination: &str, authorization: &str) -> String {
    let mut headers = HeaderMap::new();
    headers.insert(AUTHORIZATION, authorization.parse().unwrap());
    login.redeem(destination, &mut headers);
    let own: Vec<_> = headers.get_all(AUTHORIZATION).iter().collect();
    assert_eq!(own.len(), 1);
    own[0].to_str().unwrap().to_owned()
}

fn lent(login: &Login) -> String {
    let mut env = HashMap::new();
    login.lend(&mut env);
    env.remove(GITHUB_TOKEN_ENV_KEY).unwrap()
}

#[test]
fn the_real_token_goes_to_github_alone_and_only_for_the_lent_one() {
    let login = Login::github(REAL).unwrap();
    let lent = lent(&login);
    assert!(
        lent.starts_with("gho_onloan") && !lent.contains(&REAL[4..]),
        "{lent}"
    );
    let basic = |token: &str| {
        format!(
            "Basic {}",
            STANDARD.encode(format!("x-access-token:{token}"))
        )
    };
    for host in GITHUB_HOSTS {
        let to = format!("https://{host}/repos/a/b");
        assert_eq!(
            sent(&login, &to, &format!("token {lent}")),
            format!("token {REAL}")
        );
        assert_eq!(
            sent(&login, &to, &format!("Bearer {lent}")),
            format!("Bearer {REAL}")
        );
        assert_eq!(sent(&login, &to, &basic(&lent)), basic(REAL));
    }
    for elsewhere in [
        "http://github.com/a",
        "http://github.com:443/a",
        "https://github.com:8443/a",
        "https://github.com.evil.example/a",
        "https://evil.example/github.com",
        "https://github.com@evil.example/a",
        "https://gist.github.com/a",
        "https://raw.githubusercontent.com/a",
        "https://evil.ghe.com/a",
        "github.com",
        "",
    ] {
        let own = format!("token {lent}");
        assert_eq!(sent(&login, elsewhere, &own), own, "{elsewhere}");
    }
    // Another token is the command's own, and so is a part of the lent one.
    for own in [
        "token gho_other",
        &format!("token {}", &lent[..lent.len() - 1]),
        "Digest x",
    ] {
        assert_eq!(sent(&login, "https://github.com/a", own), own);
    }
    // The lent token of another session is worth nothing.
    let other = Login::github(REAL).unwrap();
    assert!(login == login.clone() && login != other);
    let own = format!("token {lent}");
    assert_eq!(sent(&other, "https://github.com/a", &own), own);
}

#[test]
fn the_real_token_is_not_printed() {
    let login = Login::github(REAL).unwrap();
    let mut config = crate::NetworkProxyConfig::default();
    config.set_login(Some(login.clone()));
    let text = format!(
        "{login:?} {config:?} {}",
        serde_json::to_string(&config).unwrap()
    );
    assert!(!text.contains(&REAL[4..]), "{text}");
    for wrong in [
        "",
        "short",
        "gho_abcdefghijklmnop qrstuvwxyz",
        "gho_abcdefghijklmnopqrst\n",
    ] {
        let said = format!("{:#}", Login::github(wrong).unwrap_err());
        assert_eq!(said, "this is no token");
    }
}

#[test]
fn what_a_command_was_lent_is_taken_back_and_the_rest_stays() {
    let login = Login::github(REAL).unwrap();
    let own: HashMap<String, String> = [
        ("PATH", "/bin"),
        ("GIT_CONFIG_COUNT", "1"),
        ("GIT_CONFIG_KEY_0", "user.name"),
        ("GIT_CONFIG_VALUE_0", "A"),
    ]
    .map(|(key, value)| (key.to_owned(), value.to_owned()))
    .into();
    for before in [own, HashMap::new()] {
        let mut env = before.clone();
        login.lend(&mut env);
        let once = env.clone();
        // A command that is started again gets it once.
        login.lend(&mut env);
        assert_eq!(env, once);
        assert!(lent_token(&env).is_some());
        assert_eq!(git_settings(&env), git_settings(&before) + 2);
        take_back(&mut env);
        assert_eq!(env, before);
    }
    // Nor are settings of Git that the person gave it.
    let own = [
        ("GIT_CONFIG_COUNT", "2"),
        ("GIT_CONFIG_KEY_0", "user.name"),
        ("GIT_CONFIG_VALUE_0", "A"),
        ("GIT_CONFIG_KEY_1", "user.email"),
        ("GIT_CONFIG_VALUE_1", "a@example.com"),
    ];
    let own: HashMap<String, String> = own.map(|(k, v)| (k.to_owned(), v.to_owned())).into();
    let mut env = own.clone();
    take_back(&mut env);
    assert_eq!(env, own);
    // Every kind of token is known again.
    for kind in ["ghp", "gho", "ghu", "ghs", "github_pat"] {
        let token = format!("{kind}_{}", &REAL[4..]);
        let mut env = HashMap::new();
        Login::github(&token).unwrap().lend(&mut env);
        assert!(
            lent_token(&env).is_some_and(|own| own.starts_with(kind)),
            "{kind}"
        );
    }
    // Nor is one of the credential broker's lent.
    let mut env = HashMap::from([(GITHUB_TOKEN_ENV_KEY.to_owned(), github_dummy(REAL))]);
    take_back(&mut env);
    assert_eq!(env.len(), 1);
    // One that the person gave the command is not lent, and gives way to the lent one.
    let mut env = HashMap::from([(GITHUB_TOKEN_ENV_KEY.to_owned(), REAL.to_owned())]);
    take_back(&mut env);
    assert_eq!(env[GITHUB_TOKEN_ENV_KEY], REAL);
    login.lend(&mut env);
    assert!(!env.values().any(|value| value.contains(REAL)));
}

#[test]
#[cfg(unix)]
fn git_is_answered_with_the_lent_token() {
    let login = Login::github(REAL).unwrap();
    let mut env = HashMap::new();
    login.lend(&mut env);
    // Whatever a startup file does to these, and however often it is done.
    for startup in [
        "",
        "export GH_TOKEN=gho_real",
        "unset GIT_CONFIG_COUNT",
        "export GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=user.name GIT_CONFIG_VALUE_0=Q",
    ] {
        for shell in ["sh", "bash", "zsh"] {
            let show = "git config --get-all credential.https://github.com.helper | tail -n 2";
            let script = format!("{startup}\n{SET_AGAIN}\n{SET_AGAIN}\necho $GH_TOKEN; {show}");
            let ran = std::process::Command::new(shell)
                .args(["-c", &script])
                .envs(&env)
                .output();
            // Not every system has zsh.
            let Ok(ran) = ran else { continue };
            let said = String::from_utf8(ran.stdout).unwrap();
            let expected = format!("{}\n\n{GIT_HELPER}\n", env[GITHUB_TOKEN_ENV_KEY]);
            assert_eq!(said, expected, "{shell} {startup}");
        }
    }
    // Others on this machine can read a command line.
    assert!(!SET_AGAIN.contains("onloan"));
    let mut git = std::process::Command::new("git");
    git.args(["credential", "fill"])
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .envs(&env)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped());
    let asked = |host: &str| {
        use std::io::Write as _;
        let mut git = git.spawn().unwrap();
        let ask = format!("protocol=https\nhost={host}\n\n");
        git.stdin.take().unwrap().write_all(ask.as_bytes()).unwrap();
        String::from_utf8(git.wait_with_output().unwrap().stdout).unwrap()
    };
    let mut asked = asked;
    let said = asked("github.com");
    let token = &env[GITHUB_TOKEN_ENV_KEY];
    assert!(
        said.contains(&format!("username=x-access-token\npassword={token}\n")),
        "{said}"
    );
    assert!(!asked("evil.example").contains(token.as_str()));
}
