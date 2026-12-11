//! Minimal, dependency-free project manifests and scaffolding.
//!
//! A project is a directory containing `vantyx.toml`:
//!
//! ```toml
//! [project]
//! name = "hello"
//! version = "0.1.0"
//! entry = "src/main.vtx"
//! ```
//!
//! The parser is deliberately a small, strict subset of TOML. It accepts one
//! `[project]` section with `name`, `version`, and `entry` string keys. Unknown
//! sections or keys are rejected rather than ignored, so a manifest that asks
//! for an unsupported dependency feature cannot silently appear to work.
//!
//! There is no registry, dependency resolution, lockfile, download, or package
//! execution in this module. `scaffold` only creates a manifest and an entry
//! file and never overwrites an existing path.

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
            if inner.trim() != "project" {
                return Err(format!(
                    "line {line_number}: unsupported section `{}`; only `[project]` is supported",
                    inner.trim()
                ));
            }
            if saw_project {
                return Err(format!("line {line_number}: duplicate `[project]` section"));
            }
            saw_project = true;
            section = inner.trim().to_string();
            continue;
        }
        if section != "project" {
            return Err(format!(
                "line {line_number}: keys must appear under `[project]`"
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
}
