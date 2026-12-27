//! AGENTS.md discovery and user instruction assembly.
//!
//! Project-level documentation is primarily stored in files named `AGENTS.md`.
//! Additional fallback filenames can be configured via `project_doc_fallback_filenames`.
//! Fallback entries containing path syntax for the executor's OS are ignored
//! before any filesystem probes use them.
//! We include the concatenation of all files found along the path from the
//! project root to the current working directory as follows:
//!
//! 1.  Determine the project root by walking upwards from the current working
//!     directory until a configured `project_root_markers` entry is found.
//!     When `project_root_markers` is unset, the default marker list is used
//!     (`.git`). If no marker is found, only the current working directory is
//!     considered. An empty marker list disables parent traversal.
//! 2.  Collect every `AGENTS.md` found from the project root down to the
//!     current working directory (inclusive) and concatenate their contents in
//!     that order.
//! 3.  We do **not** walk past the project root.
//! 4.  A file counts only if it really is inside the project root, with every
//!     link followed. Skel reads these files itself, outside the sandbox, so a
//!     link in a cloned repository could otherwise send any file to the model.

use crate::config::Config;
use crate::context::UserInstructions as ContextUserInstructions;
use crate::environment_selection::TurnEnvironmentSnapshot;
use codex_config::ConfigLayerSource;
use codex_config::default_project_root_markers;
use codex_config::merge_toml_values;
use codex_config::project_root_markers_from_config;
use codex_exec_server::ExecutorFileSystem;
use codex_exec_server::GetMetadataOptions;
use codex_exec_server::ReadFileOptions;
use codex_extension_api::Instructions;
use codex_file_system::FileSystemSandboxContext;
use codex_file_system::FindUpErrorPolicy;
use codex_file_system::MAX_METADATA_BATCH_BYTES;
use codex_file_system::MAX_METADATA_BATCH_PROBES;
use codex_file_system::find_nearest_ancestor_with_markers;
use codex_protocol::protocol::TurnEnvironmentSelection;
use codex_utils_absolute_path::AbsolutePathBuf;
use codex_utils_path_uri::PathConvention;
use codex_utils_path_uri::PathUri;
use futures::StreamExt;
use std::io;
use std::time::Duration;
use tokio::time::Instant;
use tokio::time::timeout_at;
use toml::Value as TomlValue;
use tracing::error;

/// Default filename scanned for AGENTS.md instructions.
pub const DEFAULT_AGENTS_MD_FILENAME: &str = "AGENTS.md";
/// Preferred local override for AGENTS.md instructions.
pub const LOCAL_AGENTS_MD_FILENAME: &str = "AGENTS.override.md";

/// When both user and project AGENTS.md docs are present, they will be
/// concatenated with the following separator.
const AGENTS_MD_SEPARATOR: &str = "\n\n--- project-doc ---\n\n";

const PROJECT_DOC_BUDGET_GUIDANCE: &str = "Trim your project instructions to fit the budget. If you need to keep them all, increase `project_doc_max_bytes`.";

// Metadata probes are cheap and the exec-server transport already bounds total in-flight calls.
// This covers typical project hierarchies in one remote round trip without monopolizing that
// transport when independent startup discovery runs concurrently.
const MAX_CONCURRENT_ANCESTOR_PROBES: usize = 256;

/// Discovery and reads share one deadline across all selected environments.
const PROJECT_INSTRUCTIONS_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// Loads repository instructions across the selected environments.
pub(crate) async fn load_project_instructions(
    config: &Config,
    environments: &TurnEnvironmentSnapshot,
    warnings: &mut Vec<String>,
) -> io::Result<LoadedAgentsMd> {
    let mut loaded = LoadedAgentsMd::default();
    if config.active_project.is_untrusted() || config.project_doc_max_bytes == 0 {
        return Ok(loaded);
    }

    let mut remaining = config.project_doc_max_bytes;
    let deadline = Instant::now() + PROJECT_INSTRUCTIONS_TIMEOUT;
    for turn_environment in environments.turn_environments() {
        if remaining == 0 {
            warnings.push(format!(
                "The {}-byte project instruction budget was exhausted before checking environment `{}` or any later environments. {PROJECT_DOC_BUDGET_GUIDANCE}",
                config.project_doc_max_bytes,
                turn_environment.selection.environment_id
            ));
            break;
        }

        let filesystem = turn_environment.environment().get_filesystem();
        let policy = turn_environment
            .permission_profile()
            .file_system_sandbox_policy();
        let restricted_reads = !policy.has_full_disk_read_access();
        // Without the whole disk to write, the reader also keeps this process's private files.
        // A command can leave an AGENTS.md that is a link to one.
        let sandbox = (restricted_reads || !policy.has_full_disk_write_access())
            .then(|| turn_environment.sandbox_context(/*additional_permissions*/ None));
        let mut current_file = None;
        let load = read_agents_md(
            config,
            filesystem.as_ref(),
            &turn_environment.selection,
            remaining,
            sandbox.as_ref(),
            warnings,
            &mut current_file,
        );
        // Handle the deadline before the best-effort policy for unsandboxed I/O errors.
        let result = timeout_at(deadline, load).await.map_err(|_| {
            let (action, path) = match current_file.as_ref() {
                Some(path) => ("reading", path),
                None => ("looking for project instructions from", turn_environment.cwd()),
            };
            io::Error::new(
                io::ErrorKind::TimedOut,
                format!(
                    "Timed out after {}s {action} `{}` in environment `{}`. Check file access, make any cloud files available offline, and try again.",
                    PROJECT_INSTRUCTIONS_TIMEOUT.as_secs(),
                    path.inferred_native_path_string(),
                    turn_environment.selection.environment_id
                ),
            )
        })?;
        match result {
            Ok(docs) => {
                for entry in docs.entries {
                    remaining = remaining.saturating_sub(entry.contents.len());
                    loaded.entries.push(entry);
                }
            }
            Err(error) if !restricted_reads => {
                error!(
                    environment_id = turn_environment.selection.environment_id,
                    "error trying to find AGENTS.md docs: {error:#}"
                );
                let file = current_file.map_or_else(String::new, |path| {
                    format!("`{}`: ", path.inferred_native_path_string())
                });
                warnings.push(format!(
                    "Skipped all project instructions in environment `{}`: {file}{error}",
                    turn_environment.selection.environment_id
                ));
            }
            Err(error) => {
                return Err(io::Error::new(
                    error.kind(),
                    format!(
                        "failed to load AGENTS.md instructions for environment `{}`: {error}",
                        turn_environment.selection.environment_id
                    ),
                ));
            }
        }
    }

    Ok(loaded)
}

/// Loads project instructions for one environment, returning an empty collection if none are found.
#[tracing::instrument(name = "agents_md.load", skip_all, fields(max_total = max_total))]
async fn read_agents_md(
    config: &Config,
    fs: &dyn ExecutorFileSystem,
    selection: &TurnEnvironmentSelection,
    max_total: usize,
    sandbox: Option<&FileSystemSandboxContext>,
    warnings: &mut Vec<String>,
    current_file: &mut Option<PathUri>,
) -> io::Result<LoadedAgentsMd> {
    let environment_id = &selection.environment_id;
    let cwd = &selection.cwd;
    let ProjectFiles {
        root,
        paths,
        refused_names,
    } = agents_md_paths(config, cwd, fs, sandbox).await?;
    for name in refused_names {
        warnings.push(format!(
            "Skipped project instructions `{name}` in environment `{environment_id}`: `project_doc_fallback_filenames` takes the names of files, not paths."
        ));
    }
    let mut remaining = max_total;
    let mut loaded = LoadedAgentsMd::default();
    let real_root = if paths.is_empty() {
        Ok(root.clone())
    } else {
        fs.canonicalize(&root, sandbox).await
    };

    for p in paths {
        if remaining == 0 {
            warnings.push(format!(
                "Skipped project instructions in environment `{environment_id}` starting at `{}` because the {}-byte budget was exhausted. {PROJECT_DOC_BUDGET_GUIDANCE}",
                p.inferred_native_path_string(),
                config.project_doc_max_bytes
            ));
            break;
        }

        *current_file = Some(p.clone());
        let real_path = match locate_in_project(fs, &p, &root, &real_root, sandbox).await {
            Ok(Some(real_path)) => real_path,
            Ok(None) => {
                warnings.push(format!(
                    "Skipped project instructions `{}` in environment `{environment_id}`: they lead outside the project.",
                    p.inferred_native_path_string()
                ));
                continue;
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Err(err) => {
                tracing::warn!(path = %p, "cannot resolve project instructions: {err}");
                warnings.push(format!(
                    "Skipped project instructions `{}` in environment `{environment_id}`: Skel cannot tell whether they are inside the project.",
                    p.inferred_native_path_string()
                ));
                continue;
            }
        };
        let mut data = match read_real_path(fs, &real_path, sandbox).await {
            Ok(data) => data,
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            // Another machine's refusal comes back as invalid input.
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::PermissionDenied | io::ErrorKind::InvalidInput
                ) && sandbox.is_some_and(|sandbox| !sandbox.should_read_from_sandbox()) =>
            {
                warnings.push(format!(
                    "Skipped project instructions `{}` in environment `{environment_id}`: they cannot be read, or lead to a file that is kept from the model.",
                    p.inferred_native_path_string()
                ));
                continue;
            }
            Err(err) => {
                let now = locate_in_project(fs, &p, &root, &real_root, sandbox).await;
                let replaced = match now {
                    Ok(now) => now.as_ref() != Some(&real_path),
                    Err(err) => err.kind() == io::ErrorKind::NotFound,
                };
                if !replaced {
                    return Err(err);
                }
                warnings.push(format!(
                    "Skipped project instructions `{}` in environment `{environment_id}`: a file or folder on their path was replaced while Skel read them.",
                    p.inferred_native_path_string()
                ));
                continue;
            }
        };
        let size = data.len();
        if size > remaining {
            data.truncate(remaining);
            warnings.push(format!(
                "Loaded only {remaining} of {size} bytes from `{}` in environment `{environment_id}` under the {}-byte project instruction budget. {PROJECT_DOC_BUDGET_GUIDANCE}",
                p.inferred_native_path_string(),
                config.project_doc_max_bytes
            ));
            tracing::warn!(
                path = %p,
                remaining_bytes = remaining,
                "project doc exceeds remaining budget; truncating"
            );
        }

        let text = String::from_utf8_lossy(&data).to_string();
        if !text.trim().is_empty() {
            loaded.entries.push(InstructionEntry {
                contents: text,
                provenance: InstructionProvenance::Project {
                    source_path: p,
                    environment_id: environment_id.clone(),
                    cwd: cwd.clone(),
                },
            });
            remaining -= data.len();
        }
    }

    Ok(loaded)
}

/// Follows every link of `path`, a file found below `root`. `None` means that it leads out of the
/// project.
///
/// The path is taken below the real root, not below the name of it. A link above the project that
/// changes meanwhile then cannot make the check compare two different projects.
async fn locate_in_project(
    fs: &dyn ExecutorFileSystem,
    path: &PathUri,
    root: &PathUri,
    real_root: &io::Result<PathUri>,
    sandbox: Option<&FileSystemSandboxContext>,
) -> io::Result<Option<PathUri>> {
    // Without the root nothing can be placed inside it.
    let real_root = real_root
        .as_ref()
        .map_err(|err| io::Error::other(err.to_string()))?;
    let path = move_below(path, root, real_root)?;
    let real_path = fs.canonicalize(&path, sandbox).await?;
    Ok(is_in_project(&real_path, real_root).then_some(real_path))
}

/// Reads a path that has no link in it. One that is there now was put there since the check, in place
/// of the file or of a folder above it, and the read refuses it.
async fn read_real_path(
    fs: &dyn ExecutorFileSystem,
    path: &PathUri,
    sandbox: Option<&FileSystemSandboxContext>,
) -> io::Result<Vec<u8>> {
    let options = ReadFileOptions {
        follow_symlinks: false,
    };
    match fs.read_file(path, options, sandbox).await {
        // Such a read opens each folder from `/` down. A policy that restricts reading can forbid
        // that for the folders above the project and still allow the file. The rules for macOS
        // name only the allowed folders. This second read stays in that sandbox, so it gets only
        // what a command may read. A link is another kind of error.
        Err(err)
            if matches!(
                err.kind(),
                io::ErrorKind::PermissionDenied | io::ErrorKind::InvalidInput
            ) && sandbox.is_some_and(FileSystemSandboxContext::should_read_from_sandbox) =>
        {
            fs.read_file(path, ReadFileOptions::default(), sandbox)
                .await
        }
        read => read,
    }
}

/// Names a path below `root` by the same steps below `real_root`.
fn move_below(path: &PathUri, root: &PathUri, real_root: &PathUri) -> io::Result<PathUri> {
    if root == real_root {
        return Ok(path.clone());
    }
    let invalid = |reason: &str| io::Error::new(io::ErrorKind::InvalidInput, reason.to_string());
    if real_root.is_opaque() {
        return Err(invalid("the project root has no path URI"));
    }
    // The text of the URIs keeps names that are not UTF-8.
    let (path, root, real_root) = (path.to_string(), root.to_string(), real_root.to_string());
    let without_slash = |uri: &str| uri.strip_suffix('/').unwrap_or(uri).to_string();
    let steps = path
        .strip_prefix(&without_slash(&root))
        .filter(|steps| steps.starts_with('/'))
        .ok_or_else(|| invalid("the file is not below the project root"))?;
    PathUri::parse(&format!("{}{steps}", without_slash(&real_root)))
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err))
}

/// Both paths have every link resolved. `/proc` is in no project, also when the root is `/`: it
/// shows what Skel holds, such as the keys in its environment.
fn is_in_project(real_path: &PathUri, real_root: &PathUri) -> bool {
    let proc = PathUri::parse("file:///proc");
    real_path.starts_with(real_root) && proc.is_ok_and(|proc| !real_path.starts_with(&proc))
}

/// The instruction files of a project, by the names they were found under.
#[derive(Debug)]
struct ProjectFiles {
    /// The folder with the root marker, or the working directory without one.
    root: PathUri,
    /// From the root down to the working directory.
    paths: Vec<PathUri>,
    /// Configured fallback names that are paths. Nothing was looked up for them.
    refused_names: Vec<String>,
}

/// Discovers AGENTS.md files from the project root to the current working
/// directory, inclusive. Where a symlink leads is for the caller to check.
#[tracing::instrument(name = "agents_md.discover", skip_all)]
async fn agents_md_paths(
    config: &Config,
    cwd: &PathUri,
    fs: &dyn ExecutorFileSystem,
    sandbox: Option<&FileSystemSandboxContext>,
) -> io::Result<ProjectFiles> {
    let dir = cwd.clone();

    let mut merged = TomlValue::Table(toml::map::Map::new());
    for layer in config.config_layer_stack.layers_low_to_high() {
        if matches!(layer.name, ConfigLayerSource::Project { .. }) {
            continue;
        }
        merge_toml_values(&mut merged, &layer.config);
    }
    let project_root_markers = match project_root_markers_from_config(&merged) {
        Ok(Some(markers)) => markers,
        Ok(None) => default_project_root_markers(),
        Err(err) => {
            tracing::warn!("invalid project_root_markers: {err}");
            default_project_root_markers()
        }
    };
    let (filenames, refused_names) = candidate_filenames(config, cwd);
    match batched_instruction_paths(fs, cwd, &project_root_markers, &filenames, sandbox).await {
        Ok((root, paths)) => {
            return Ok(ProjectFiles {
                root,
                paths,
                refused_names,
            });
        }
        Err(err) if err.kind() == io::ErrorKind::Unsupported => {}
        Err(err) => return Err(err),
    }

    let project_root = find_nearest_ancestor_with_markers(
        fs,
        &dir,
        project_root_markers,
        FindUpErrorPolicy::Ignore,
        sandbox,
    )
    .await?;
    let root = project_root.clone().unwrap_or_else(|| dir.clone());
    let search_dirs = if let Some(root) = project_root {
        let mut dirs = Vec::new();
        let mut cursor = dir.clone();
        loop {
            dirs.push(cursor.clone());
            if cursor == root {
                break;
            }
            let Some(parent) = cursor.parent() else {
                break;
            };
            cursor = parent;
        }
        dirs.reverse();
        dirs
    } else {
        vec![dir]
    };

    let candidate_filenames = &filenames;
    let mut results = futures::stream::iter(search_dirs)
        .map(|directory| async move {
            for name in candidate_filenames {
                let candidate = directory
                    .join(name)
                    .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err))?;
                let metadata = fs
                    .get_metadata(&candidate, GetMetadataOptions::default(), sandbox)
                    .await;
                if let Some(result) = select_instruction(candidate, metadata) {
                    return result.map(Some);
                }
            }
            Ok(None)
        })
        .buffered(MAX_CONCURRENT_ANCESTOR_PROBES);
    let mut found = Vec::new();
    while let Some(result) = results.next().await {
        if let Some(candidate) = result? {
            found.push(candidate);
        }
    }
    Ok(ProjectFiles {
        root,
        paths: found,
        refused_names,
    })
}

/// Start with the working directory, which is always in scope. The first batch
/// also checks root markers to find any other directories to include. Each round
/// checks just the next filename in each unresolved directory. Returns the root too.
async fn batched_instruction_paths(
    fs: &dyn ExecutorFileSystem,
    cwd: &PathUri,
    markers: &[String],
    names: &[&str],
    sandbox: Option<&FileSystemSandboxContext>,
) -> io::Result<(PathUri, Vec<PathUri>)> {
    let search_directory = |dir| (dir, names.iter(), None);
    let mut directories = vec![search_directory(cwd.clone())];
    let mut check_markers = !markers.is_empty();
    let mut root = cwd.clone();

    loop {
        let mut paths = Vec::new();
        let mut bytes = 0usize;
        let mut add_path = |dir: &PathUri, name: &str| {
            let path = dir.join(name).map_err(|_| io::ErrorKind::Unsupported)?;
            bytes = bytes.saturating_add(path.to_string().len());
            if paths.len() >= MAX_METADATA_BATCH_PROBES || bytes > MAX_METADATA_BATCH_BYTES {
                return Err(io::ErrorKind::Unsupported);
            }
            paths.push(path);
            Ok(())
        };
        let mut instruction_slots = Vec::new();
        for (dir, remaining, found) in directories.iter_mut().rev() {
            if matches!(found, Some(Err(_))) {
                break;
            }
            if found.is_none()
                && let Some(name) = remaining.next()
            {
                add_path(dir, name)?;
                instruction_slots.push(found);
            }
        }
        if instruction_slots.is_empty() {
            break;
        }

        if check_markers {
            for dir in cwd.ancestors() {
                for marker in markers {
                    add_path(&dir, marker)?;
                }
            }
            check_markers = false;
        }

        let results = fs
            .get_metadata_batch(&paths, GetMetadataOptions::default(), sandbox)
            .await?;
        if results.len() != paths.len() {
            return Err(io::ErrorKind::InvalidData.into());
        }

        // Marker results, when present, follow the instruction results, nearest directory first.
        let nearest_marker = results[instruction_slots.len()..]
            .iter()
            .position(Result::is_ok);
        for ((slot, path), result) in instruction_slots.into_iter().zip(paths).zip(results) {
            *slot = select_instruction(path, result);
        }

        if let Some(index) = nearest_marker {
            let depth = index / markers.len();
            for dir in cwd.ancestors().skip(1).take(depth) {
                root = dir.clone();
                directories.push(search_directory(dir));
            }
        }
    }
    let paths = directories
        .into_iter()
        .rev()
        .filter_map(|(_, _, found)| found)
        .collect::<io::Result<_>>()?;
    Ok((root, paths))
}

fn select_instruction(
    path: PathUri,
    result: io::Result<codex_file_system::FileMetadata>,
) -> Option<io::Result<PathUri>> {
    match result {
        Ok(metadata) if metadata.is_file => Some(Ok(path)),
        Ok(_) => None,
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) => Some(Err(err)),
    }
}

/// The filenames to look for, and the configured ones that are paths and so are not.
fn candidate_filenames<'a>(config: &'a Config, cwd: &PathUri) -> (Vec<&'a str>, Vec<String>) {
    let mut refused = Vec::new();
    let mut names: Vec<&str> = Vec::with_capacity(2 + config.project_doc_fallback_filenames.len());
    names.push(LOCAL_AGENTS_MD_FILENAME);
    names.push(DEFAULT_AGENTS_MD_FILENAME);
    for candidate in &config.project_doc_fallback_filenames {
        let candidate = candidate.as_str();
        if candidate.is_empty() {
            continue;
        }
        // Use the executor's path convention, not the host's: resolving a Windows
        // network path can send ambient credentials even during metadata probes.
        if matches!(candidate, "." | "..")
            || candidate.contains(['/', '\0'])
            || cwd.infer_path_convention() == Some(PathConvention::Windows)
                && candidate.contains(['\\', ':'])
        {
            tracing::warn!("ignoring project_doc_fallback_filenames entry that is not a filename");
            refused.push(candidate.to_string());
            continue;
        }
        if !names.contains(&candidate) {
            names.push(candidate);
        }
    }
    (names, refused)
}

/// Model-visible instructions loaded from AGENTS.md files and internal
/// guidance.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LoadedAgentsMd {
    /// Account- or home-scoped instructions supplied by the host.
    pub(crate) user_instructions: Option<Instructions>,

    /// Thread-scoped instructions supplied by the host.
    pub(crate) thread_instructions: Option<Instructions>,

    /// Ordered instructions and their provenance.
    entries: Vec<InstructionEntry>,
}

impl LoadedAgentsMd {
    /// Creates loaded instructions containing one user-level AGENTS.md entry.
    pub fn new_user(contents: String, path: AbsolutePathBuf) -> Self {
        if contents.trim().is_empty() {
            return Self::default();
        }
        Self {
            user_instructions: Some(Instructions {
                text: contents,
                source: Some(path),
            }),
            thread_instructions: None,
            entries: Vec::new(),
        }
    }

    pub(crate) fn with_instructions(
        mut self,
        user_instructions: Option<Instructions>,
        thread_instructions: Option<Instructions>,
    ) -> Option<Self> {
        self.user_instructions =
            user_instructions.filter(|instructions| !instructions.text.trim().is_empty());
        self.thread_instructions =
            thread_instructions.filter(|instructions| !instructions.text.trim().is_empty());
        (!self.is_empty()).then_some(self)
    }

    /// Creates source-less user instructions for tests.
    ///
    /// This cannot be gated with `#[cfg(test)]` because integration tests
    /// compile `codex-core` as a normal dependency without that configuration.
    pub fn from_text_for_testing(contents: impl Into<String>) -> Self {
        let contents = contents.into();
        if contents.trim().is_empty() {
            return Self::default();
        }
        Self {
            user_instructions: None,
            thread_instructions: None,
            entries: vec![InstructionEntry {
                contents,
                provenance: InstructionProvenance::Internal,
            }],
        }
    }

    fn is_empty(&self) -> bool {
        self.user_instructions.is_none()
            && self.thread_instructions.is_none()
            && self
                .entries
                .iter()
                .all(|entry| entry.contents.trim().is_empty())
    }

    /// Returns the concatenated model-visible instruction text.
    pub fn text(&self) -> String {
        if self.has_multiple_project_environments() {
            self.environment_labeled_text()
        } else {
            self.legacy_text()
        }
    }

    fn legacy_text(&self) -> String {
        let mut output = String::new();
        let mut has_previous = false;
        let mut previous_was_project = false;
        for instructions in self
            .user_instructions
            .iter()
            .chain(self.thread_instructions.iter())
        {
            if has_previous {
                output.push_str("\n\n");
            }
            output.push_str(&instructions.text);
            has_previous = true;
        }
        for entry in &self.entries {
            let is_project = matches!(&entry.provenance, InstructionProvenance::Project { .. });
            if has_previous {
                // The project-doc marker tells the model where workspace-scoped
                // instructions begin, so it is only needed on the transition
                // from user or internal instructions to project instructions.
                let separator = if is_project && !previous_was_project {
                    AGENTS_MD_SEPARATOR
                } else {
                    "\n\n"
                };
                output.push_str(separator);
            }
            output.push_str(&entry.contents);
            has_previous = true;
            previous_was_project = is_project;
        }
        output
    }

    fn environment_labeled_text(&self) -> String {
        let mut output = String::new();
        let mut has_previous = false;
        let mut previous_environment: Option<(&str, &PathUri)> = None;
        for instructions in self
            .user_instructions
            .iter()
            .chain(self.thread_instructions.iter())
        {
            if has_previous {
                output.push_str("\n\n");
            }
            output.push_str(&instructions.text);
            has_previous = true;
        }
        for entry in &self.entries {
            match &entry.provenance {
                InstructionProvenance::Project {
                    environment_id,
                    cwd,
                    ..
                } => {
                    if has_previous {
                        output.push_str("\n\n");
                    }
                    // One environment can contribute several hierarchical AGENTS.md files from
                    // its project root through its cwd. Label that environment once for the
                    // complete group rather than repeating the label before every file.
                    let environment = (environment_id.as_str(), cwd);
                    if previous_environment != Some(environment) {
                        output.push_str(&format!(
                            "for `{}` with root {}\n\n",
                            environment_id,
                            cwd.inferred_native_path_string()
                        ));
                    }
                    output.push_str(&entry.contents);
                    previous_environment = Some(environment);
                }
                InstructionProvenance::Internal => {
                    if has_previous {
                        output.push_str("\n\n");
                    }
                    output.push_str(&entry.contents);
                    previous_environment = None;
                }
            }
            has_previous = true;
        }
        output
    }

    pub(crate) fn contextual_user_fragment(&self) -> ContextUserInstructions {
        // One contributing project environment retains the legacy cwd wrapper. With two or more,
        // the body labels every contributing environment itself, so the outer cwd is omitted.
        let directory = if self.has_multiple_project_environments() {
            None
        } else {
            self.single_project_cwd()
                .map(PathUri::inferred_native_path_string)
        };
        ContextUserInstructions {
            directory,
            text: self.text(),
        }
    }

    /// Returns the AGENTS.md files that supplied instruction entries.
    pub fn sources(&self) -> impl Iterator<Item = PathUri> + '_ {
        self.user_instructions
            .iter()
            .chain(self.thread_instructions.iter())
            .filter_map(|instructions| instructions.source.as_ref().map(PathUri::from_abs_path))
            .chain(
                self.entries
                    .iter()
                    .filter_map(|entry| entry.provenance.path()),
            )
    }

    fn has_multiple_project_environments(&self) -> bool {
        let mut first_environment_id = None;
        self.entries.iter().any(|entry| {
            let InstructionProvenance::Project { environment_id, .. } = &entry.provenance else {
                return false;
            };
            match first_environment_id {
                Some(first_environment_id) => first_environment_id != environment_id,
                None => {
                    first_environment_id = Some(environment_id);
                    false
                }
            }
        })
    }

    fn single_project_cwd(&self) -> Option<&PathUri> {
        self.entries
            .iter()
            .find_map(|entry| match &entry.provenance {
                InstructionProvenance::Project { cwd, .. } => Some(cwd),
                InstructionProvenance::Internal => None,
            })
    }
}

/// One model-visible instruction and its provenance.
#[derive(Clone, Debug, PartialEq, Eq)]
struct InstructionEntry {
    /// Model-visible instruction text.
    contents: String,

    /// Origin of the instruction.
    provenance: InstructionProvenance,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum InstructionProvenance {
    /// Workspace instructions discovered from project AGENTS.md files.
    Project {
        /// Exact AGENTS.md file, distinct from the environment's selected cwd.
        source_path: PathUri,
        environment_id: String,
        cwd: PathUri,
    },

    /// Instructions without a file source, including internally defined guidance.
    Internal,
}

impl InstructionProvenance {
    fn path(&self) -> Option<PathUri> {
        match self {
            Self::Project { source_path, .. } => Some(source_path.clone()),
            Self::Internal => None,
        }
    }
}

#[cfg(test)]
#[path = "agents_md_tests.rs"]
mod tests;
