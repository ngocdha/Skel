use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::path::PathBuf;

mod executable;
pub use executable::copy_executable;
#[cfg(unix)]
pub use executable::write_executable;

#[derive(Debug, thiserror::Error)]
pub enum CargoBinError {
    #[error("CARGO_BIN_EXE env var {key} resolved to {path:?}, but it does not exist")]
    ResolvedPathDoesNotExist { key: String, path: PathBuf },
    #[error("could not locate binary {name:?}; tried env vars {env_keys:?}; {fallback}")]
    NotFound {
        name: String,
        env_keys: Vec<String>,
        fallback: String,
    },
}

/// Returns an absolute path to a binary target built for the current test run.
///
/// In `cargo test`, `CARGO_BIN_EXE_*` env vars are absolute.
pub fn cargo_bin(name: &str) -> Result<PathBuf, CargoBinError> {
    let env_keys = cargo_bin_env_keys(name);
    for key in &env_keys {
        if let Some(value) = std::env::var_os(key) {
            return resolve_bin_from_env(key, value);
        }
    }
    // Fall back to a binary beside the test executable, as Cargo lays them
    // out. assert_cmd 2.2 panics instead of returning an error when the
    // binary is missing, so look for it here and keep failures recoverable.
    match binary_beside_test(name) {
        Some(path) => Ok(path),
        None => Err(CargoBinError::NotFound {
            name: name.to_owned(),
            env_keys,
            fallback: "no binary beside the test executable".to_owned(),
        }),
    }
}

/// Looks for `name` in the target directory that holds the running test,
/// stepping out of `deps/` the way Cargo places test executables.
fn binary_beside_test(name: &str) -> Option<PathBuf> {
    let mut dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    if dir.ends_with("deps") {
        dir.pop();
    }
    let path = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    path.is_file().then_some(path)
}

fn cargo_bin_env_keys(name: &str) -> Vec<String> {
    let mut keys = Vec::with_capacity(2);
    keys.push(format!("CARGO_BIN_EXE_{name}"));

    // Cargo replaces dashes in target names when exporting env vars.
    let underscore_name = name.replace('-', "_");
    if underscore_name != name {
        keys.push(format!("CARGO_BIN_EXE_{underscore_name}"));
    }

    keys
}

fn resolve_bin_from_env(key: &str, value: OsString) -> Result<PathBuf, CargoBinError> {
    let raw = PathBuf::from(&value);
    if raw.is_absolute() && raw.exists() {
        return Ok(raw);
    }

    Err(CargoBinError::ResolvedPathDoesNotExist {
        key: key.to_owned(),
        path: raw,
    })
}

/// Derives the path to a test resource from the calling package's directory.
/// This is a macro rather than a function because `CARGO_MANIFEST_DIR` is read
/// at compile time and must be captured at the call site.
///
/// This is expected to be used exclusively in test code because Codex CLI is a
/// standalone binary with no packaged resources.
#[macro_export]
macro_rules! find_resource {
    ($resource:expr) => {{
        let resource = std::path::Path::new(&$resource);
        let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        Ok::<std::path::PathBuf, std::io::Error>(manifest_dir.join(resource))
    }};
}

pub fn repo_root() -> io::Result<PathBuf> {
    // This crate is in codex-rs/utils/cargo-bin.
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .map(Path::to_path_buf)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "the crate's directory did not have the expected parent depth",
            )
        })
}
