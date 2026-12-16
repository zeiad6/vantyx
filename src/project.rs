//! Minimal, dependency-free project manifests, local path dependencies, and a
//! lockfile (`vantyx.lock`) for reproducible resolution.
//!
//! A project is a directory containing `vantyx.toml`:
//!
//! ```toml
//! [project]
//! name = "hello"
//! version = "0.1.0"
//! entry = "src/main.vtx"
//!
//! [dependencies]
//! greeter = { path = "vendor/greeter" }
//! ```
//!
//! The parser is deliberately a small, strict subset of TOML. It accepts one
//! `[project]` section with `name`, `version`, and `entry` string keys, and a
//! `[dependencies]` section whose entries are inline tables with a single
//! `path` key. Unknown sections, keys, and dependency fields are rejected
//! rather than ignored, so a manifest that asks for an unsupported feature
//! cannot silently appear to work.
//!
//! There is **no registry, no version-requirement resolution, no download, and
//! no package execution** in this module (T-300/T-301, ADR-0070). A dependency
//! is a local directory, confined to the project directory, that itself
//! contains a `vantyx.toml`; resolution records a content digest in
//! `vantyx.lock` so drift is detectable. Registry sources, version
//! requirements, signatures, and vendoring are deliberately unimplemented and
//! are rejected with explicit errors instead of half-working.
//!
//! `scaffold` only creates a manifest and an entry file and never overwrites an
//! existing path.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

pub const MANIFEST_NAME: &str = "vantyx.toml";
pub const DEFAULT_ENTRY: &str = "src/main.vtx";
pub const DEFAULT_VERSION: &str = "0.1.0";

/// The parsed project manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    pub entry: String,
    /// Local path dependencies, keyed by dependency name and iterated in
    /// sorted order for deterministic output.
    pub dependencies: BTreeMap<String, DependencySpec>,
}

/// One local path dependency declared in `[dependencies]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DependencySpec {
    pub name: String,
    /// Project-relative, `/`-separated directory path (see
    /// [`validate_dependency_path`] for the exact rules).
    pub path: String,
}

/// Reads and validates `vantyx.toml` in `directory`.
pub fn discover(directory: &Path) -> Result<Manifest, String> {
    let path = directory.join(MANIFEST_NAME);
    let text = fs::read_to_string(&path)
        .map_err(|error| format!("cannot read `{}`: {error}", path.display()))?;
    parse_manifest(&text).map_err(|error| format!("invalid `{}`: {error}", path.display()))
}

/// Resolves the entry file of a project directory.
pub fn entry_path(directory: &Path) -> Result<PathBuf, String> {
    let manifest = discover(directory)?;
    Ok(directory.join(manifest.entry))
}

/// Parses the supported manifest subset.
pub fn parse_manifest(text: &str) -> Result<Manifest, String> {
    let mut section = String::new();
    let mut name = None;
    let mut version = None;
    let mut entry = None;
    let mut saw_project = false;
    let mut dependencies = BTreeMap::new();

    for (index, raw) in text.lines().enumerate() {
        let line_number = index + 1;
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            let Some(inner) = line
                .strip_prefix('[')
                .and_then(|line| line.strip_suffix(']'))
            else {
                return Err(format!("line {line_number}: malformed section header"));
            };
            let header = inner.trim();
            if header != "project" && header != "dependencies" {
                return Err(format!(
                    "line {line_number}: unsupported section `{header}`; only `[project]` and `[dependencies]` are supported"
                ));
            }
            if header == "project" {
                if saw_project {
                    return Err(format!("line {line_number}: duplicate `[project]` section"));
                }
                saw_project = true;
            }
            section = header.to_string();
            continue;
        }
        if section == "dependencies" {
            parse_dependency_entry(line, &mut dependencies, line_number)?;
            continue;
        }
        if section != "project" {
            return Err(format!(
                "line {line_number}: keys must appear under `[project]` or `[dependencies]`"
            ));
        }
        let Some((key, value)) = line.split_once('=') else {
            return Err(format!("line {line_number}: expected `key = \"value\"`"));
        };
        let key = key.trim();
        let value = value.trim();
        let Some(value) = value
            .strip_prefix('"')
            .and_then(|value| value.strip_suffix('"'))
        else {
            return Err(format!(
                "line {line_number}: `{key}` must be a double-quoted string"
            ));
        };
        if value.contains('"') {
            return Err(format!(
                "line {line_number}: `{key}` must not contain an unescaped quote"
            ));
        }
        match key {
            "name" => {
                if name.replace(value.to_string()).is_some() {
                    return Err(format!("line {line_number}: duplicate `name`"));
                }
            }
            "version" => {
                if version.replace(value.to_string()).is_some() {
                    return Err(format!("line {line_number}: duplicate `version`"));
                }
            }
            "entry" => {
                if entry.replace(value.to_string()).is_some() {
                    return Err(format!("line {line_number}: duplicate `entry`"));
                }
            }
            _ => {
                return Err(format!(
                    "line {line_number}: unsupported key `{key}`; expected `name`, `version`, or `entry`"
                ));
            }
        }
    }

    if !saw_project {
        return Err("missing `[project]` section".to_string());
    }
    let name = name.ok_or_else(|| "missing `name`".to_string())?;
    validate_name(&name)?;
    let version = version.unwrap_or_else(|| DEFAULT_VERSION.to_string());
    validate_version(&version)?;
    let entry = entry.unwrap_or_else(|| DEFAULT_ENTRY.to_string());
    validate_entry(&entry)?;
    Ok(Manifest {
        name,
        version,
        entry,
        dependencies,
    })
}

/// Parses one `name = { path = "..." }` entry inside `[dependencies]`.
///
/// The grammar is intentionally minimal: an inline table whose only supported
/// field is `path`. Registry sources, version requirements, and other TOML
/// value shapes are rejected with an error that names the unsupported feature,
/// because implementing any of them (especially downloading code) requires its
/// own threat model and ADR.
fn parse_dependency_entry(
    line: &str,
    dependencies: &mut BTreeMap<String, DependencySpec>,
    line_number: usize,
) -> Result<(), String> {
    let Some((key, value)) = line.split_once('=') else {
        return Err(format!(
            "line {line_number}: expected `name = {{ path = \"...\" }}`"
        ));
    };
    let name = key.trim();
    validate_name(name).map_err(|error| format!("line {line_number}: dependency {error}"))?;
    let value = value.trim();
    let Some(inner) = value
        .strip_prefix('{')
        .and_then(|value| value.strip_suffix('}'))
    else {
        return Err(format!(
            "line {line_number}: dependency `{name}` must be an inline table `{{ path = \"...\" }}`; registry dependencies are not implemented (nothing in Vantyx downloads code)"
        ));
    };
    let mut path = None;
    for field in inner.split(',') {
        let field = field.trim();
        if field.is_empty() {
            continue;
        }
        let Some((key, value)) = field.split_once('=') else {
            return Err(format!(
                "line {line_number}: expected `path = \"...\"` inside the `{name}` dependency table"
            ));
        };
        let key = key.trim();
        let value = value.trim();
        let Some(value) = value
            .strip_prefix('"')
            .and_then(|value| value.strip_suffix('"'))
        else {
            return Err(format!(
                "line {line_number}: dependency field `{key}` of `{name}` must be a double-quoted string"
            ));
        };
        if value.contains('"') {
            return Err(format!(
                "line {line_number}: dependency field `{key}` of `{name}` must not contain an unescaped quote"
            ));
        }
        if key != "path" {
            return Err(format!(
                "line {line_number}: dependency field `{key}` of `{name}` is not supported; only `path` is supported today (registry sources and version requirements are deliberately unimplemented)"
            ));
        }
        if path.replace(value.to_string()).is_some() {
            return Err(format!(
                "line {line_number}: duplicate `path` for dependency `{name}`"
            ));
        }
    }
    let path = path.ok_or_else(|| {
        format!("line {line_number}: dependency `{name}` requires a `path` field")
    })?;
    validate_dependency_path(&path).map_err(|error| format!("line {line_number}: {error}"))?;
    if dependencies.contains_key(name) {
        return Err(format!("line {line_number}: duplicate dependency `{name}`"));
    }
    dependencies.insert(
        name.to_string(),
        DependencySpec {
            name: name.to_string(),
            path,
        },
    );
    Ok(())
}

/// Validates a dependency path: project-relative, `/`-separated, and free of
/// `.`, `..`, root, and drive-prefix components. Mirrors [`validate_entry`]
/// without the `.vtx` requirement, because a dependency is a directory.
fn validate_dependency_path(path: &str) -> Result<(), String> {
    if path.is_empty() {
        return Err("dependency `path` must not be empty".to_string());
    }
    if path.len() > 256 {
        return Err("dependency `path` must be at most 256 bytes".to_string());
    }
    if path.contains('\\') {
        return Err("dependency `path` must use `/` separators".to_string());
    }
    let path = Path::new(path);
    if path.is_absolute() {
        return Err("dependency `path` must be relative to the project directory".to_string());
    }
    for component in path.components() {
        match component {
            Component::Normal(_) => {}
            Component::CurDir
            | Component::ParentDir
            | Component::RootDir
            | Component::Prefix(_) => {
                return Err(
                    "dependency `path` must not contain `.`, `..`, a root, or a drive prefix"
                        .to_string(),
                );
            }
        }
    }
    Ok(())
}

/// Adds one dependency entry to an existing manifest without rewriting the
/// file: the new line is inserted into an existing `[dependencies]` section or
/// a new section is appended, preserving every other byte of the file
/// (comments, blank lines, and key order included). The write goes through a
/// same-directory temporary file and a rename so an interrupted `add` cannot
/// truncate the manifest.
pub fn add_dependency_entry(manifest_path: &Path, name: &str, path: &str) -> Result<(), String> {
    validate_name(name)?;
    validate_dependency_path(path)?;
    let text = fs::read_to_string(manifest_path)
        .map_err(|error| format!("cannot read `{}`: {error}", manifest_path.display()))?;
    // Reject a name that is already declared, including inside an existing
    // `[dependencies]` section, before touching the file.
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            if key.trim() == name && value.trim().starts_with('{') && value.trim().ends_with('}') {
                return Err(format!(
                    "dependency `{name}` is already declared in `{}`",
                    manifest_path.display()
                ));
            }
        }
    }

    let entry_line = format!("{name} = {{ path = \"{path}\" }}");
    let mut output = String::with_capacity(text.len() + entry_line.len() + 32);
    let mut in_dependencies = false;
    let mut inserted = false;
    for raw in text.split_inclusive('\n') {
        let trimmed = raw.trim_end_matches(['\n', '\r']).trim();
        let is_header = trimmed.starts_with('[') && trimmed.ends_with(']');
        if is_header {
            if in_dependencies && !inserted {
                push_entry_line(&mut output, &entry_line);
                inserted = true;
            }
            in_dependencies = trimmed == "[dependencies]";
            output.push_str(raw);
            continue;
        }
        output.push_str(raw);
    }
    if in_dependencies && !inserted {
        push_entry_line(&mut output, &entry_line);
        inserted = true;
    }
    if !inserted {
        if !output.is_empty() && !output.ends_with('\n') {
            output.push('\n');
        }
        output.push_str("\n[dependencies]\n");
        push_entry_line(&mut output, &entry_line);
    }
    write_atomic(manifest_path, output.as_bytes())
}

fn push_entry_line(output: &mut String, entry_line: &str) {
    if !output.is_empty() && !output.ends_with('\n') {
        output.push('\n');
    }
    output.push_str(entry_line);
    output.push('\n');
}

/// Writes `bytes` to `path` through a same-directory temporary file and a
/// rename, so a reader never observes a partially written file.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&temporary)
            .map_err(|error| format!("cannot create `{}`: {error}", temporary.display()))?;
        file.write_all(bytes)
            .and_then(|()| file.flush())
            .map_err(|error| format!("cannot write `{}`: {error}", temporary.display()))?;
    }
    fs::rename(&temporary, path).map_err(|error| {
        let _ = fs::remove_file(&temporary);
        format!("cannot replace `{}`: {error}", path.display())
    })
}

/// Creates `vantyx.toml` and the entry file below `directory`.
///
/// Existing files are never overwritten. Missing parent directories are
/// created. If the entry cannot be written after the manifest was created, the
/// new manifest is removed again so a failed scaffold does not leave a
/// half-configured project.
pub fn scaffold(directory: &Path, name: Option<&str>) -> Result<Vec<PathBuf>, String> {
    let name = match name {
        Some(name) => name.to_string(),
        None => directory_name(directory)?,
    };
    validate_name(&name)?;
    fs::create_dir_all(directory).map_err(|error| {
        format!(
            "cannot create project directory `{}`: {error}",
            directory.display()
        )
    })?;

    let manifest_path = directory.join(MANIFEST_NAME);
    let entry_path = directory.join(DEFAULT_ENTRY);
    if manifest_path.exists() {
        return Err(format!(
            "`{}` already exists; refusing to overwrite it",
            manifest_path.display()
        ));
    }
    if entry_path.exists() {
        return Err(format!(
            "`{}` already exists; refusing to overwrite it",
            entry_path.display()
        ));
    }
    if let Some(parent) = entry_path.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            format!(
                "cannot create source directory `{}`: {error}",
                parent.display()
            )
        })?;
    }

    let manifest = format!(
        "[project]\nname = \"{name}\"\nversion = \"{DEFAULT_VERSION}\"\nentry = \"{DEFAULT_ENTRY}\"\n"
    );
    write_new(&manifest_path, &manifest)?;
    let source = format!("fn main():\n    print(\"hello from {name}\")\n");
    if let Err(error) = write_new(&entry_path, &source) {
        let _ = fs::remove_file(&manifest_path);
        return Err(error);
    }
    Ok(vec![manifest_path, entry_path])
}

fn write_new(path: &Path, content: &str) -> Result<(), String> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    let mut file = options
        .open(path)
        .map_err(|error| format!("cannot create `{}`: {error}", path.display()))?;
    file.write_all(content.as_bytes())
        .and_then(|()| file.flush())
        .map_err(|error| format!("cannot write `{}`: {error}", path.display()))
}

fn directory_name(directory: &Path) -> Result<String, String> {
    let name = directory
        .file_name()
        .and_then(OsStr::to_str)
        .filter(|name| !name.is_empty() && *name != ".")
        .ok_or_else(|| {
            "cannot derive a project name from this directory; pass `--name <name>`".to_string()
        })?;
    Ok(name.to_string())
}

fn validate_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > 64 {
        return Err("project `name` must contain 1 to 64 bytes".to_string());
    }
    if name.starts_with('.') || name.starts_with('-') {
        return Err("project `name` must not start with `.` or `-`".to_string());
    }
    if !name
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
    {
        return Err(
            "project `name` may contain only ASCII letters, digits, `_`, `-`, and `.`".to_string(),
        );
    }
    Ok(())
}

fn validate_version(version: &str) -> Result<(), String> {
    if version.is_empty() || version.len() > 64 {
        return Err("project `version` must contain 1 to 64 bytes".to_string());
    }
    if !version
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'+' | b'-'))
    {
        return Err(
            "project `version` may contain only ASCII letters, digits, `.`, `+`, and `-`"
                .to_string(),
        );
    }
    Ok(())
}

fn validate_entry(entry: &str) -> Result<(), String> {
    if entry.is_empty() {
        return Err("project `entry` must not be empty".to_string());
    }
    if entry.contains('\\') {
        return Err("project `entry` must use `/` separators".to_string());
    }
    if !entry.ends_with(".vtx") {
        return Err("project `entry` must end with `.vtx`".to_string());
    }
    let path = Path::new(entry);
    if path.is_absolute() {
        return Err("project `entry` must be relative to the project directory".to_string());
    }
    for component in path.components() {
        match component {
            Component::Normal(_) => {}
            Component::CurDir
            | Component::ParentDir
            | Component::RootDir
            | Component::Prefix(_) => {
                return Err(
                    "project `entry` must not contain `.`, `..`, a root, or a drive prefix"
                        .to_string(),
                );
            }
        }
    }
    Ok(())
}

/// The lockfile name written inside a project directory.
pub const LOCK_NAME: &str = "vantyx.lock";
/// The lockfile format this Vantyx writes and accepts.
pub const LOCK_FORMAT: &str = "1";
/// A directory with this name is build output and is excluded from dependency
/// digests (ADR-0062 puts build output in `target/`).
const BUILD_OUTPUT_DIRECTORY: &str = "target";
/// Per-file cap while digesting a dependency tree.
const MAX_DEPENDENCY_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// Total-entry cap while digesting a dependency tree.
const MAX_DEPENDENCY_ENTRIES: usize = 10_000;
/// Depth cap while digesting a dependency tree.
const MAX_DEPENDENCY_DEPTH: usize = 64;

/// One resolved dependency recorded in `vantyx.lock`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LockedDependency {
    pub name: String,
    /// The project-relative path the manifest declared (kept verbatim so the
    /// lock stays portable between machines).
    pub path: String,
    /// The dependency's own manifest version.
    pub version: String,
    /// `sha256:` + 64 lowercase hex digits over the dependency's file tree.
    pub digest: String,
}

/// A parsed or generated `vantyx.lock`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lock {
    /// Sorted by dependency name for deterministic files.
    pub dependencies: Vec<LockedDependency>,
}

/// The outcome of a [`sync`] run.
#[derive(Clone, Debug)]
pub struct SyncReport {
    /// The freshly resolved dependency set.
    pub lock: Lock,
    /// Human-readable drift descriptions (empty when the lock was current).
    pub drift: Vec<String>,
    /// Whether the lockfile bytes changed on disk.
    pub changed: bool,
}

/// Parses the supported lockfile subset.
///
/// ```text
/// [lock]
/// format = "1"
///
/// [dependency]
/// name = "greeter"
/// path = "vendor/greeter"
/// version = "0.2.0"
/// digest = "sha256:<64 hex>"
/// ```
///
/// Repeated `[dependency]` sections are the point of the format; unknown
/// sections, keys, formats, and missing fields are rejected.
pub fn parse_lock(text: &str) -> Result<Lock, String> {
    let mut section = String::new();
    let mut format = None;
    let mut dependencies: Vec<LockedDependency> = Vec::new();
    let mut name = None;
    let mut path = None;
    let mut version = None;
    let mut digest = None;
    let mut saw_lock = false;

    for (index, raw) in text.lines().enumerate() {
        let line_number = index + 1;
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            let Some(inner) = line
                .strip_prefix('[')
                .and_then(|line| line.strip_suffix(']'))
            else {
                return Err(format!("line {line_number}: malformed section header"));
            };
            let header = inner.trim();
            if section == "dependency" {
                dependencies.push(finish_locked_dependency(
                    name.take(),
                    path.take(),
                    version.take(),
                    digest.take(),
                    line_number,
                )?);
            }
            match header {
                "lock" => {
                    if saw_lock {
                        return Err(format!("line {line_number}: duplicate `[lock]` section"));
                    }
                    saw_lock = true;
                }
                "dependency" => {}
                _ => {
                    return Err(format!(
                        "line {line_number}: unsupported section `{header}`; only `[lock]` and `[dependency]` are supported"
                    ));
                }
            }
            section = header.to_string();
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            return Err(format!(
                "line {line_number}: expected `key = \"value\"` in `[{section}]`"
            ));
        };
        let key = key.trim();
        let value = value.trim();
        let Some(value) = value
            .strip_prefix('"')
            .and_then(|value| value.strip_suffix('"'))
        else {
            return Err(format!(
                "line {line_number}: `{key}` in `[{section}]` must be a double-quoted string"
            ));
        };
        if value.contains('"') {
            return Err(format!(
                "line {line_number}: `{key}` in `[{section}]` must not contain an unescaped quote"
            ));
        }
        if section == "lock" {
            if key != "format" {
                return Err(format!(
                    "line {line_number}: unsupported key `{key}` in `[lock]`; only `format` is supported"
                ));
            }
            if format.replace(value.to_string()).is_some() {
                return Err(format!("line {line_number}: duplicate `format`"));
            }
            continue;
        }
        if section != "dependency" {
            return Err(format!(
                "line {line_number}: keys must appear under `[lock]` or `[dependency]`"
            ));
        }
        let slot = match key {
            "name" => &mut name,
            "path" => &mut path,
            "version" => &mut version,
            "digest" => &mut digest,
            _ => {
                return Err(format!(
                    "line {line_number}: unsupported key `{key}` in `[dependency]`; expected `name`, `path`, `version`, or `digest`"
                ));
            }
        };
        if slot.replace(value.to_string()).is_some() {
            return Err(format!(
                "line {line_number}: duplicate `{key}` in `[dependency]`"
            ));
        }
    }

    if section == "dependency" {
        dependencies.push(finish_locked_dependency(
            name,
            path,
            version,
            digest,
            text.lines().count() + 1,
        )?);
    }
    if !saw_lock {
        return Err("missing `[lock]` section".to_string());
    }
    let format = format.ok_or_else(|| "missing `format` in `[lock]`".to_string())?;
    if format != LOCK_FORMAT {
        return Err(format!(
            "unsupported lock format `{format}`; this Vantyx writes format {LOCK_FORMAT}"
        ));
    }
    let mut seen = std::collections::HashSet::new();
    for dependency in &dependencies {
        if !seen.insert(dependency.name.as_str()) {
            return Err(format!("duplicate locked dependency `{}`", dependency.name));
        }
    }
    Ok(Lock { dependencies })
}

fn finish_locked_dependency(
    name: Option<String>,
    path: Option<String>,
    version: Option<String>,
    digest: Option<String>,
    line_number: usize,
) -> Result<LockedDependency, String> {
    let name =
        name.ok_or_else(|| format!("line {line_number}: `[dependency]` is missing `name`"))?;
    let path =
        path.ok_or_else(|| format!("line {line_number}: dependency `{name}` is missing `path`"))?;
    let version = version
        .ok_or_else(|| format!("line {line_number}: dependency `{name}` is missing `version`"))?;
    let digest = digest
        .ok_or_else(|| format!("line {line_number}: dependency `{name}` is missing `digest`"))?;
    validate_digest(&digest).map_err(|error| format!("dependency `{name}`: {error}"))?;
    validate_version(&version).map_err(|error| format!("dependency `{name}`: {error}"))?;
    Ok(LockedDependency {
        name,
        path,
        version,
        digest,
    })
}

/// Validates a `sha256:<64 lowercase hex>` digest.
fn validate_digest(digest: &str) -> Result<(), String> {
    let Some(hex) = digest.strip_prefix("sha256:") else {
        return Err("digest must start with `sha256:`".to_string());
    };
    if hex.len() != 64
        || !hex
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err("digest must be 64 lowercase hex digits after `sha256:`".to_string());
    }
    Ok(())
}

/// Renders a lockfile. Sorted by name; every field is quoted; the output is
/// stable across runs so `changed` comparisons are byte-exact.
pub fn render_lock(lock: &Lock) -> String {
    let mut text = String::from("# Generated by `vantyx project sync`. Do not edit by hand.\n");
    text.push_str(&format!("[lock]\nformat = \"{LOCK_FORMAT}\"\n"));
    for dependency in &lock.dependencies {
        text.push_str("\n[dependency]\n");
        text.push_str(&format!("name = \"{}\"\n", dependency.name));
        text.push_str(&format!("path = \"{}\"\n", dependency.path));
        text.push_str(&format!("version = \"{}\"\n", dependency.version));
        text.push_str(&format!("digest = \"{}\"\n", dependency.digest));
    }
    text
}

/// Resolves every manifest dependency against `project_directory` and digests
/// its file tree.
///
/// A dependency must be a directory inside the project that itself contains a
/// valid `vantyx.toml` whose `name` equals the declared name, must declare no
/// dependencies of its own (transitive resolution is deliberately not
/// implemented), and must contain no symlinks or special files.
pub fn resolve(project_directory: &Path, manifest: &Manifest) -> Result<Lock, String> {
    let mut dependencies = Vec::new();
    for spec in manifest.dependencies.values() {
        let directory = project_directory.join(&spec.path);
        let metadata = fs::metadata(&directory).map_err(|_| {
            format!(
                "dependency `{}` path `{}` does not exist",
                spec.name, spec.path
            )
        })?;
        if !metadata.is_dir() {
            return Err(format!(
                "dependency `{}` path `{}` is not a directory",
                spec.name, spec.path
            ));
        }
        let dependency_manifest = discover(&directory).map_err(|error| {
            format!(
                "dependency `{}` at `{}` is not a Vantyx project: {error}",
                spec.name, spec.path
            )
        })?;
        if dependency_manifest.name != spec.name {
            return Err(format!(
                "dependency `{}` resolves to a project named `{}`",
                spec.name, dependency_manifest.name
            ));
        }
        if !dependency_manifest.dependencies.is_empty() {
            return Err(format!(
                "dependency `{}` declares its own dependencies; transitive resolution is not implemented",
                spec.name
            ));
        }
        let digest = digest_tree(&directory)
            .map_err(|error| format!("dependency `{}`: {error}", spec.name))?;
        dependencies.push(LockedDependency {
            name: spec.name.clone(),
            path: spec.path.clone(),
            version: dependency_manifest.version,
            digest: format!("sha256:{digest}"),
        });
    }
    Ok(Lock { dependencies })
}

/// Digests a directory tree deterministically: entries are visited in sorted
/// order, every file contributes its relative POSIX path and bytes, `target/`
/// build output is excluded, and symlinks or special files are refused.
fn digest_tree(root: &Path) -> Result<String, String> {
    let mut hasher = crate::ai::model::Sha256::new();
    let mut entries = 0_usize;
    digest_directory(root, root, &mut hasher, &mut entries, 0)?;
    Ok(hasher.finalize_hex())
}

fn digest_directory(
    root: &Path,
    directory: &Path,
    hasher: &mut crate::ai::model::Sha256,
    entries: &mut usize,
    depth: usize,
) -> Result<(), String> {
    if depth > MAX_DEPENDENCY_DEPTH {
        return Err(format!(
            "`{}` nests deeper than {MAX_DEPENDENCY_DEPTH} directories",
            root.display()
        ));
    }
    let mut children: Vec<PathBuf> = fs::read_dir(directory)
        .map_err(|error| format!("cannot read `{}`: {error}", directory.display()))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("cannot read `{}`: {error}", directory.display()))?;
    children.sort_by(|left, right| left.as_os_str().cmp(right.as_os_str()));
    for child in children {
        *entries += 1;
        if *entries > MAX_DEPENDENCY_ENTRIES {
            return Err(format!(
                "`{}` contains more than {MAX_DEPENDENCY_ENTRIES} entries",
                root.display()
            ));
        }
        let metadata = fs::symlink_metadata(&child)
            .map_err(|error| format!("cannot read `{}`: {error}", child.display()))?;
        let name = child
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        if metadata.is_symlink() {
            return Err(format!(
                "`{}` is a symlink; symlinks are not supported inside a dependency",
                child.display()
            ));
        }
        if metadata.is_dir() {
            if name == BUILD_OUTPUT_DIRECTORY {
                continue;
            }
            let relative = relative_posix(root, &child)?;
            hasher.update(b"dir\0");
            hasher.update(relative.as_bytes());
            hasher.update(b"\0");
            digest_directory(root, &child, hasher, entries, depth + 1)?;
            continue;
        }
        if !metadata.is_file() {
            return Err(format!(
                "`{}` is not a regular file; special files are not supported inside a dependency",
                child.display()
            ));
        }
        if metadata.len() > MAX_DEPENDENCY_FILE_BYTES {
            return Err(format!(
                "`{}` is larger than the {MAX_DEPENDENCY_FILE_BYTES}-byte dependency digest cap",
                child.display()
            ));
        }
        let bytes = fs::read(&child)
            .map_err(|error| format!("cannot read `{}`: {error}", child.display()))?;
        let relative = relative_posix(root, &child)?;
        hasher.update(b"file\0");
        hasher.update(relative.as_bytes());
        hasher.update(b"\0");
        hasher.update(&(bytes.len() as u64).to_be_bytes());
        hasher.update(&bytes);
    }
    Ok(())
}

fn relative_posix(root: &Path, path: &Path) -> Result<String, String> {
    let relative = path
        .strip_prefix(root)
        .map_err(|_| format!("`{}` escapes `{}`", path.display(), root.display()))?;
    Ok(relative.to_string_lossy().replace('\\', "/"))
}

/// Resolves the project's dependencies and writes (or, with `check_only`,
/// verifies) `vantyx.lock`.
///
/// Without `check_only` the lock is rewritten atomically whenever it differs
/// from the resolved state, and any drift is reported for the operator. With
/// `check_only` any drift — a missing lock, a changed digest, an added or
/// removed dependency — is an error and nothing is written.
pub fn sync(project_directory: &Path, check_only: bool) -> Result<SyncReport, String> {
    let manifest = discover(project_directory)?;
    let resolved = resolve(project_directory, &manifest)?;
    let lock_path = project_directory.join(LOCK_NAME);
    let existing = match fs::read_to_string(&lock_path) {
        Ok(text) => Some(
            parse_lock(&text)
                .map_err(|error| format!("invalid `{}`: {error}", lock_path.display()))?,
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(format!("cannot read `{}`: {error}", lock_path.display()));
        }
    };

    let mut drift = Vec::new();
    match &existing {
        None => {
            if !resolved.dependencies.is_empty() {
                drift.push(format!(
                    "no `{LOCK_NAME}` exists; it will be created with {} dependencies",
                    resolved.dependencies.len()
                ));
            }
        }
        Some(lock) => {
            for locked in &lock.dependencies {
                match resolved
                    .dependencies
                    .iter()
                    .find(|now| now.name == locked.name)
                {
                    None => drift.push(format!(
                        "`{}` is locked but no longer declared",
                        locked.name
                    )),
                    Some(now) => {
                        if now.path != locked.path {
                            drift.push(format!(
                                "`{}` path changed from `{}` to `{}`",
                                now.name, locked.path, now.path
                            ));
                        }
                        if now.version != locked.version {
                            drift.push(format!(
                                "`{}` version changed from `{}` to `{}`",
                                now.name, locked.version, now.version
                            ));
                        }
                        if now.digest != locked.digest {
                            drift.push(format!(
                                "`{}` content changed since it was locked ({} -> {})",
                                now.name, locked.digest, now.digest
                            ));
                        }
                    }
                }
            }
            for now in &resolved.dependencies {
                if !lock
                    .dependencies
                    .iter()
                    .any(|locked| locked.name == now.name)
                {
                    drift.push(format!("`{}` is declared but not locked", now.name));
                }
            }
        }
    }

    if check_only {
        if !drift.is_empty() {
            return Err(format!(
                "`{LOCK_NAME}` is out of date:\n  - {}",
                drift.join("\n  - ")
            ));
        }
        return Ok(SyncReport {
            lock: resolved,
            drift,
            changed: false,
        });
    }

    let rendered = render_lock(&resolved);
    let changed = match &existing {
        None => true,
        Some(lock) => render_lock(lock) != rendered,
    };
    if changed {
        write_atomic(&lock_path, rendered.as_bytes())?;
    }
    Ok(SyncReport {
        lock: resolved,
        drift,
        changed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn workspace(name: &str) -> PathBuf {
        let directory = std::env::temp_dir().join(format!(
            "vantyx-project-unit-{}-{}-{name}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).expect("create workspace");
        directory
    }

    #[test]
    fn parses_the_supported_manifest() {
        let manifest = parse_manifest(
            "# comment\n[project]\nname = \"hello\"\nversion = \"1.2.3\"\nentry = \"src/main.vtx\"\n",
        )
        .expect("manifest");
        assert_eq!(manifest.name, "hello");
        assert_eq!(manifest.version, "1.2.3");
        assert_eq!(manifest.entry, "src/main.vtx");
    }

    #[test]
    fn defaults_version_and_entry() {
        let manifest = parse_manifest("[project]\nname = \"hello\"\n").expect("manifest");
        assert_eq!(manifest.version, DEFAULT_VERSION);
        assert_eq!(manifest.entry, DEFAULT_ENTRY);
    }

    #[test]
    fn rejects_unsupported_sections_and_keys() {
        assert!(
            parse_manifest("[project]\nname = \"x\"\n[dependencies]\nserde = \"1\"\n").is_err()
        );
        assert!(parse_manifest("[project]\nname = \"x\"\ndependencies = \"y\"\n").is_err());
        assert!(parse_manifest("name = \"x\"\n").is_err());
        assert!(parse_manifest("[project]\nname = \"x\"\nname = \"y\"\n").is_err());
    }

    #[test]
    fn rejects_unsafe_entry_paths() {
        for entry in [
            "../outside.vtx",
            "/abs/main.vtx",
            "src/../../main.vtx",
            "src\\main.vtx",
            "src/main.txt",
            "",
        ] {
            let text = format!("[project]\nname = \"x\"\nentry = \"{entry}\"\n");
            assert!(parse_manifest(&text).is_err(), "accepted `{entry}`");
        }
    }

    #[test]
    fn rejects_invalid_names_and_versions() {
        for name in ["", ".hidden", "-bad", "with space", "a/b"] {
            let text = format!("[project]\nname = \"{name}\"\n");
            assert!(parse_manifest(&text).is_err(), "accepted `{name}`");
        }
        for version in ["", "1 0", "1/0"] {
            let text = format!("[project]\nname = \"x\"\nversion = \"{version}\"\n");
            assert!(parse_manifest(&text).is_err(), "accepted `{version}`");
        }
    }

    #[test]
    fn scaffold_creates_and_never_overwrites() {
        let directory = workspace("scaffold");
        let created = scaffold(&directory, Some("demo")).expect("scaffold");
        assert_eq!(created.len(), 2);
        let manifest = discover(&directory).expect("discover");
        assert_eq!(manifest.name, "demo");
        assert!(directory.join(DEFAULT_ENTRY).is_file());
        assert!(scaffold(&directory, Some("other")).is_err());
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn scaffold_rejects_an_existing_entry_file() {
        let directory = workspace("existing-entry");
        fs::create_dir_all(directory.join("src")).expect("src");
        fs::write(directory.join(DEFAULT_ENTRY), "keep me").expect("entry");
        assert!(scaffold(&directory, Some("demo")).is_err());
        assert_eq!(
            fs::read_to_string(directory.join(DEFAULT_ENTRY)).expect("entry"),
            "keep me"
        );
        assert!(!directory.join(MANIFEST_NAME).exists());
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn discover_reports_a_missing_manifest() {
        let directory = workspace("missing");
        let error = discover(&directory).expect_err("missing manifest");
        assert!(error.contains(MANIFEST_NAME), "{error}");
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn parses_local_path_dependencies() {
        let manifest = parse_manifest(
            "[project]\nname = \"hello\"\n\n[dependencies]\ngreeter = { path = \"vendor/greeter\" }\nhelper = { path = \"libs/helper\" }\n",
        )
        .expect("manifest");
        assert_eq!(manifest.dependencies.len(), 2);
        let greeter = manifest.dependencies.get("greeter").expect("greeter");
        assert_eq!(greeter.path, "vendor/greeter");
        assert_eq!(greeter.name, "greeter");
        // BTreeMap iteration is sorted, so resolution order is deterministic.
        let names: Vec<&str> = manifest.dependencies.keys().map(String::as_str).collect();
        assert_eq!(names, ["greeter", "helper"]);
    }

    #[test]
    fn rejects_unsupported_dependency_shapes() {
        // A bare string is the registry/version-requirement shape TOML users
        // expect; it is rejected because nothing resolves or downloads it.
        assert!(
            parse_manifest("[project]\nname = \"x\"\n[dependencies]\nserde = \"1\"\n").is_err()
        );
        for field in ["version", "registry", "git", "url", "digest"] {
            let text =
                format!("[project]\nname = \"x\"\n[dependencies]\nserde = {{ {field} = \"1\" }}\n");
            let error = parse_manifest(&text).expect_err(field);
            assert!(error.contains(field), "{error}");
        }
        assert!(parse_manifest("[project]\nname = \"x\"\n[dependencies]\nserde = { }\n").is_err());
        assert!(
            parse_manifest(
                "[project]\nname = \"x\"\n[dependencies]\nserde = { path = \"a\", path = \"b\" }\n"
            )
            .is_err()
        );
        assert!(
            parse_manifest(
                "[project]\nname = \"x\"\n[dependencies]\nserde = { path = \"a\" }\nserde = { path = \"b\" }\n"
            )
            .is_err()
        );
    }

    #[test]
    fn rejects_unsafe_dependency_paths() {
        for path in ["../outside", "/absolute", "src/../../x", "src\\lib", ""] {
            let text =
                format!("[project]\nname = \"x\"\n[dependencies]\ndep = {{ path = \"{path}\" }}\n");
            assert!(parse_manifest(&text).is_err(), "accepted `{path}`");
        }
    }

    #[test]
    fn rejects_dependency_entries_outside_a_section() {
        assert!(parse_manifest("dep = { path = \"a\" }\n").is_err());
    }

    #[test]
    fn add_dependency_entry_preserves_the_rest_of_the_manifest() {
        let directory = workspace("add-entry");
        let manifest_path = directory.join(MANIFEST_NAME);
        fs::write(
            &manifest_path,
            "# leading comment\n[project]\nname = \"hello\"\nversion = \"0.2.0\"\nentry = \"src/main.vtx\"\n# trailing comment\n",
        )
        .expect("write manifest");
        add_dependency_entry(&manifest_path, "greeter", "vendor/greeter").expect("add");
        let text = fs::read_to_string(&manifest_path).expect("read");
        assert!(text.contains("# leading comment"), "{text}");
        assert!(text.contains("# trailing comment"), "{text}");
        assert!(!manifest_path.with_extension("toml.tmp").exists());
        let manifest = parse_manifest(&text).expect("parse");
        assert_eq!(manifest.dependencies.len(), 1);
        assert_eq!(
            manifest
                .dependencies
                .get("greeter")
                .map(|dep| dep.path.as_str()),
            Some("vendor/greeter")
        );

        add_dependency_entry(&manifest_path, "helper", "vendor/helper").expect("add second");
        let text = fs::read_to_string(&manifest_path).expect("read");
        assert_eq!(text.matches("[dependencies]").count(), 1, "{text}");
        assert_eq!(parse_manifest(&text).expect("parse").dependencies.len(), 2);

        assert!(add_dependency_entry(&manifest_path, "greeter", "vendor/other").is_err());
        assert!(add_dependency_entry(&manifest_path, "bad name", "vendor/x").is_err());
        assert!(add_dependency_entry(&manifest_path, "ok", "../escape").is_err());
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn add_dependency_entry_appends_a_section_without_a_trailing_newline() {
        let directory = workspace("add-entry-no-newline");
        let manifest_path = directory.join(MANIFEST_NAME);
        fs::write(
            &manifest_path,
            "[project]\nname = \"hello\"\nentry = \"src/main.vtx\"",
        )
        .expect("write manifest");
        add_dependency_entry(&manifest_path, "greeter", "vendor/greeter").expect("add");
        let text = fs::read_to_string(&manifest_path).expect("read");
        assert!(
            text.contains("[project]\nname = \"hello\"\nentry = \"src/main.vtx\"\n"),
            "{text}"
        );
        assert_eq!(parse_manifest(&text).expect("parse").dependencies.len(), 1);
        let _ = fs::remove_dir_all(directory);
    }

    /// Writes a dependency project (`vantyx.toml` + entry) below `path`.
    fn write_dependency(project: &Path, name: &str, path: &str, version: &str) {
        let directory = project.join(path);
        fs::create_dir_all(directory.join("src")).expect("dependency src");
        fs::write(
            directory.join("src/main.vtx"),
            format!("fn main():\n    print(\"{name}\")\n"),
        )
        .expect("dependency entry");
        fs::write(
            directory.join(MANIFEST_NAME),
            format!("[project]\nname = \"{name}\"\nversion = \"{version}\"\n"),
        )
        .expect("dependency manifest");
    }

    /// Writes a project whose manifest declares `greeter` at `vendor/greeter`.
    fn write_project_with_one_dependency(root: &Path, name: &str) -> PathBuf {
        let project = root.join(name);
        fs::create_dir_all(project.join("src")).expect("project src");
        fs::write(
            project.join("src/main.vtx"),
            "fn main():\n    print(\"hi\")\n",
        )
        .expect("project entry");
        fs::write(
            project.join(MANIFEST_NAME),
            "[project]\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"src/main.vtx\"\n\n[dependencies]\ngreeter = { path = \"vendor/greeter\" }\n",
        )
        .expect("project manifest");
        write_dependency(&project, "greeter", "vendor/greeter", "0.2.0");
        project
    }

    #[test]
    fn sync_locks_and_detects_drift() {
        let root = workspace("sync");
        let project = write_project_with_one_dependency(&root, "app");

        let report = sync(&project, false).expect("sync");
        assert!(report.changed);
        assert_eq!(report.lock.dependencies.len(), 1);
        let locked = &report.lock.dependencies[0];
        assert_eq!(locked.name, "greeter");
        assert_eq!(locked.path, "vendor/greeter");
        assert_eq!(locked.version, "0.2.0");
        assert!(locked.digest.starts_with("sha256:"), "{}", locked.digest);
        assert_eq!(locked.digest.len(), "sha256:".len() + 64);

        let report = sync(&project, true).expect("check");
        assert!(report.drift.is_empty());
        assert!(!report.changed);

        fs::write(
            project.join("vendor/greeter/src/main.vtx"),
            "fn main():\n    print(\"tampered\")\n",
        )
        .expect("tamper");
        let error = sync(&project, true).expect_err("content drift");
        assert!(error.contains("content changed"), "{error}");
        assert!(error.contains(LOCK_NAME), "{error}");

        let report = sync(&project, false).expect("resync");
        assert!(report.changed);
        assert!(sync(&project, true).is_ok());

        add_dependency_entry(&project.join(MANIFEST_NAME), "helper", "vendor/helper")
            .expect("add helper");
        write_dependency(&project, "helper", "vendor/helper", "0.1.0");
        let error = sync(&project, true).expect_err("unlocked dependency");
        assert!(error.contains("not locked"), "{error}");
        sync(&project, false).expect("resync with helper");
        assert_eq!(
            sync(&project, true).expect("check").lock.dependencies.len(),
            2
        );

        fs::remove_file(project.join(LOCK_NAME)).expect("remove lock");
        let error = sync(&project, true).expect_err("missing lock");
        assert!(error.contains("no `vantyx.lock` exists"), "{error}");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn parse_lock_rejects_malformed_locks() {
        let digest = format!("sha256:{}", "a".repeat(64));
        let base = "[lock]\nformat = \"1\"\n";
        let good = format!(
            "{base}\n[dependency]\nname = \"a\"\npath = \"p\"\nversion = \"1.0.0\"\ndigest = \"{digest}\"\n"
        );
        assert_eq!(parse_lock(&good).expect("good").dependencies.len(), 1);
        assert!(parse_lock("[lock]\nformat = \"2\"\n").is_err());
        assert!(parse_lock("[dependency]\nname = \"a\"\n").is_err());
        assert!(parse_lock(&format!("{base}[workspace]\n")).is_err());
        assert!(parse_lock(&format!("{base}format = \"1\"\n")).is_err());
        for broken in [
            format!("{base}\n[dependency]\nname = \"a\"\npath = \"p\"\nversion = \"1.0.0\"\n"),
            format!(
                "{base}\n[dependency]\nname = \"a\"\npath = \"p\"\nversion = \"1.0.0\"\ndigest = \"md5:{}\"\n",
                "a".repeat(64)
            ),
            format!(
                "{base}\n[dependency]\nname = \"a\"\npath = \"p\"\nversion = \"1.0.0\"\ndigest = \"sha256:abc\"\n"
            ),
            format!(
                "{base}\n[dependency]\nname = \"a\"\npath = \"p\"\nversion = \"1.0.0\"\ndigest = \"sha256:{}\"\nname = \"a\"\n",
                "a".repeat(64)
            ),
            format!(
                "{base}\n[dependency]\nname = \"a\"\npath = \"p\"\nversion = \"1.0.0\"\ndigest = \"sha256:{}\"\nurl = \"x\"\n",
                "a".repeat(64)
            ),
        ] {
            assert!(parse_lock(&broken).is_err(), "accepted:\n{broken}");
        }
    }

    #[test]
    fn render_lock_round_trips_deterministically() {
        let lock = Lock {
            dependencies: vec![
                LockedDependency {
                    name: "b".to_string(),
                    path: "vendor/b".to_string(),
                    version: "1.0.0".to_string(),
                    digest: format!("sha256:{}", "a".repeat(64)),
                },
                LockedDependency {
                    name: "a".to_string(),
                    path: "vendor/a".to_string(),
                    version: "2.0.0".to_string(),
                    digest: format!("sha256:{}", "b".repeat(64)),
                },
            ],
        };
        let text = render_lock(&lock);
        assert_eq!(parse_lock(&text).expect("round trip"), lock);
        assert_eq!(render_lock(&parse_lock(&text).expect("parse")), text);
        assert!(text.starts_with("# Generated by"), "{text}");
    }

    #[test]
    fn resolve_rejects_broken_dependency_layouts() {
        let root = workspace("resolve");
        let project = write_project_with_one_dependency(&root, "app");
        fs::remove_dir_all(project.join("vendor")).expect("remove dep");

        let manifest = discover(&project).expect("discover");
        let error = resolve(&project, &manifest).expect_err("missing directory");
        assert!(error.contains("does not exist"), "{error}");

        fs::create_dir_all(project.join("vendor/greeter")).expect("dep dir");
        let error = resolve(&project, &manifest).expect_err("missing manifest");
        assert!(error.contains("is not a Vantyx project"), "{error}");

        fs::write(
            project.join("vendor/greeter").join(MANIFEST_NAME),
            "[project]\nname = \"other\"\n",
        )
        .expect("wrong manifest");
        let error = resolve(&project, &manifest).expect_err("name mismatch");
        assert!(
            error.contains("resolves to a project named `other`"),
            "{error}"
        );

        fs::write(
            project.join("vendor/greeter").join(MANIFEST_NAME),
            "[project]\nname = \"greeter\"\n\n[dependencies]\ninner = { path = \"inner\" }\n",
        )
        .expect("transitive manifest");
        let error = resolve(&project, &manifest).expect_err("transitive");
        assert!(error.contains("transitive"), "{error}");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn dependency_digests_exclude_build_output() {
        let root = workspace("digest-target");
        let project = write_project_with_one_dependency(&root, "app");
        let first = sync(&project, false).expect("sync").lock.dependencies[0]
            .digest
            .clone();

        fs::create_dir_all(project.join("vendor/greeter/target")).expect("target dir");
        fs::write(project.join("vendor/greeter/target/greeter"), "binary").expect("binary");
        let second = sync(&project, false).expect("resync").lock.dependencies[0]
            .digest
            .clone();
        assert_eq!(first, second, "build output must not move the digest");

        fs::write(
            project.join("vendor/greeter/src/main.vtx"),
            "fn main():\n    print(\"changed\")\n",
        )
        .expect("change source");
        let third = sync(&project, false).expect("resync").lock.dependencies[0]
            .digest
            .clone();
        assert_ne!(first, third, "a source change must move the digest");
        let _ = fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn resolve_refuses_symlinks_inside_a_dependency() {
        use std::os::unix::fs::symlink;
        let root = workspace("digest-symlink");
        let project = write_project_with_one_dependency(&root, "app");
        symlink("src", project.join("vendor/greeter/link")).expect("symlink");
        let manifest = discover(&project).expect("discover");
        let error = resolve(&project, &manifest).expect_err("symlink");
        assert!(error.contains("symlink"), "{error}");
        let _ = fs::remove_dir_all(root);
    }
}
