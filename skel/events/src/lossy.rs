//! Paths as JSON. A path that is not Unicode is one of a file that exists, so it must not fail the
//! whole message, which could be an approval: it goes with its odd bytes replaced.

use std::path::Path;
use std::path::PathBuf;

use serde::Serialize;
use serde::Serializer;

struct Lossy<'a>(&'a Path);

impl Serialize for Lossy<'_> {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        to.serialize_str(&self.0.to_string_lossy())
    }
}

pub(crate) fn path<S: Serializer>(path: &Path, to: S) -> Result<S::Ok, S::Error> {
    Lossy(path).serialize(to)
}

pub(crate) fn some_path<S: Serializer>(path: &Option<PathBuf>, to: S) -> Result<S::Ok, S::Error> {
    path.as_deref().map(Lossy).serialize(to)
}

pub(crate) fn paths<S: Serializer>(paths: &[PathBuf], to: S) -> Result<S::Ok, S::Error> {
    to.collect_seq(paths.iter().map(|path| Lossy(path)))
}

pub(crate) fn some_paths<S: Serializer>(
    paths: &Option<Vec<PathBuf>>,
    to: S,
) -> Result<S::Ok, S::Error> {
    let paths = paths.as_ref();
    let paths = paths.map(|paths| paths.iter().map(|path| Lossy(path)).collect::<Vec<_>>());
    paths.serialize(to)
}
