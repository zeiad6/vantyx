//! Opt-in, integrity-checked model downloads and a local model cache.
//!
//! This module never executes model code, never extracts archives, and never
//! downloads anything implicitly. A pull requires an explicit manifest that
//! names every file, its URL, its exact byte size, and its SHA-256. The
//! download uses the bounded HTTP transport, verifies the bytes, inspects the
//! model format, and installs the entry with an atomic directory rename.
//!
//! The cache layout is:
//!
//! ```text
//! <cache>/<name>/manifest.json
//! <cache>/<name>/<file path from the manifest>
//! ```
//!
//! `verify` re-hashes an installed entry and reports mismatches. `remove`
//! deletes only an entry that has a valid installed manifest and is a direct,
//! non-symbolic-link child of the cache root.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::http::{HttpTransport, NetworkPolicy, StreamHandlers, parse_url};
use super::json::{self, Json};
use super::model::{self, ModelFormat, Sha256};
use super::provider::{
    AI_E_CONFIG, AI_E_INTEGRITY, AI_E_IO, AI_E_JSON, AI_E_PROVIDER, AI_E_RESPONSE_TOO_LARGE,
    AiError,
};

/// The only accepted input-manifest schema identifier.
pub const MANIFEST_SCHEMA: &str = "vantyx.model-manifest.v1";

/// The schema written into an installed entry's `manifest.json`.
pub const INSTALL_SCHEMA: &str = "vantyx.model-install.v1";

/// Name of the installed metadata file inside a cache entry.
pub const INSTALLED_MANIFEST: &str = "manifest.json";

/// Maximum size of an input or installed manifest.
pub const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;

/// Maximum number of files in one model entry.
pub const MAX_MODEL_FILES: usize = 64;

/// Maximum bytes in a model name.
pub const MAX_MODEL_NAME_BYTES: usize = 64;

/// Maximum bytes in one manifest-relative file path.
pub const MAX_MODEL_PATH_BYTES: usize = 256;

/// Maximum number of slash-separated components in a model file path.
pub const MAX_MODEL_PATH_DEPTH: usize = 4;

/// Maximum bytes in a license identifier.
pub const MAX_LICENSE_BYTES: usize = 256;

/// Maximum bytes in a provenance source or license URL.
pub const MAX_SOURCE_BYTES: usize = 2048;

/// Default total download cap: 32 GiB.
pub const DEFAULT_MAX_DOWNLOAD_BYTES: u64 = 32 * 1024 * 1024 * 1024;

/// Hard total download cap: 64 GiB.
pub const MAX_DOWNLOAD_BYTES: u64 = 64 * 1024 * 1024 * 1024;

const VERIFY_CHUNK_BYTES: usize = 64 * 1024;

/// One file listed by an input model manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestFile {
    pub path: String,
    pub url: String,
    pub bytes: u64,
    pub sha256: String,
}

/// A validated input manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelManifest {
    pub name: String,
    pub license: String,
    pub license_url: Option<String>,
    pub source: String,
    pub files: Vec<ManifestFile>,
}

/// One installed file with its inspected model metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledFile {
    pub path: String,
    pub url: String,
    pub bytes: u64,
    pub sha256: String,
    pub format: String,
    pub format_version: Option<u32>,
    pub architecture: Option<String>,
    pub parameter_count: u64,
}

/// The installed metadata written to `<cache>/<name>/manifest.json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledModel {
    pub name: String,
    pub license: String,
    pub license_url: Option<String>,
    pub source: String,
    pub manifest_sha256: String,
    pub files: Vec<InstalledFile>,
}

/// Options for [`pull`].
#[derive(Clone, Debug)]
pub struct PullOptions {
    pub cache_root: PathBuf,
    pub allow_network: bool,
    pub timeout: Duration,
    pub max_bytes: u64,
}

impl PullOptions {
    pub fn new(cache_root: impl Into<PathBuf>) -> Self {
        Self {
            cache_root: cache_root.into(),
            allow_network: false,
            timeout: Duration::from_secs(120),
            max_bytes: DEFAULT_MAX_DOWNLOAD_BYTES,
        }
    }
}

/// One file installed by a successful pull.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PulledFile {
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
    pub format: String,
    pub format_version: Option<u32>,
    pub architecture: Option<String>,
    pub parameter_count: u64,
}

/// The result of a successful pull.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullOutcome {
    pub name: String,
    pub cache_path: String,
    pub license: String,
    pub license_url: Option<String>,
    pub source: String,
    pub files: Vec<PulledFile>,
    pub bytes: u64,
}

impl PullOutcome {
    pub fn to_json(&self) -> Json {
        Json::object([
            ("ok", Json::Bool(true)),
            ("name", Json::from(self.name.as_str())),
            ("cache_path", Json::from(self.cache_path.as_str())),
            ("license", Json::from(self.license.as_str())),
            ("license_url", optional_json(&self.license_url)),
            ("source", Json::from(self.source.as_str())),
            (
                "files",
                Json::Array(
                    self.files
                        .iter()
                        .map(|file| {
                            Json::object([
                                ("path", Json::from(file.path.as_str())),
                                ("bytes", Json::from(file.bytes)),
                                ("sha256", Json::from(file.sha256.as_str())),
                                ("format", Json::from(file.format.as_str())),
                                ("format_version", optional_u32(file.format_version)),
                                ("architecture", optional_json(&file.architecture)),
                                ("parameter_count", Json::from(file.parameter_count)),
                            ])
                        })
                        .collect(),
                ),
            ),
            ("bytes", Json::from(self.bytes)),
        ])
    }
}

/// One file checked by [`verify`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedFile {
    pub path: String,
    pub expected_bytes: u64,
    pub actual_bytes: Option<u64>,
    pub expected_sha256: String,
    pub actual_sha256: Option<String>,
    pub ok: bool,
    pub reason: Option<String>,
}

/// The result of verifying an installed entry. A mismatch is reported in
/// `ok`/`files`, not as an `Err`, so callers can print every failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifyOutcome {
    pub name: String,
    pub cache_path: String,
    pub license: String,
    pub files: Vec<VerifiedFile>,
    pub ok: bool,
}

impl VerifyOutcome {
    pub fn to_json(&self) -> Json {
        Json::object([
            ("ok", Json::Bool(self.ok)),
            ("name", Json::from(self.name.as_str())),
            ("cache_path", Json::from(self.cache_path.as_str())),
            ("license", Json::from(self.license.as_str())),
            (
                "files",
                Json::Array(
                    self.files
                        .iter()
                        .map(|file| {
                            Json::object([
                                ("path", Json::from(file.path.as_str())),
                                ("expected_bytes", Json::from(file.expected_bytes)),
                                (
                                    "actual_bytes",
                                    file.actual_bytes.map(Json::from).unwrap_or(Json::Null),
                                ),
                                ("expected_sha256", Json::from(file.expected_sha256.as_str())),
                                ("actual_sha256", optional_json(&file.actual_sha256)),
                                ("ok", Json::Bool(file.ok)),
                                ("reason", optional_json(&file.reason)),
                            ])
                        })
                        .collect(),
                ),
            ),
        ])
    }
}

/// The result of removing an installed entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoveOutcome {
    pub name: String,
    pub cache_path: String,
    pub license: String,
    pub files: usize,
    pub bytes: u64,
}

impl RemoveOutcome {
    pub fn to_json(&self) -> Json {
        Json::object([
            ("ok", Json::Bool(true)),
            ("name", Json::from(self.name.as_str())),
            ("cache_path", Json::from(self.cache_path.as_str())),
            ("license", Json::from(self.license.as_str())),
            ("files", Json::from(self.files as u64)),
            ("bytes", Json::from(self.bytes)),
        ])
    }
}

impl ModelManifest {
    /// Parses and structurally validates a manifest. Download caps are checked
    /// separately by [`ModelManifest::validate_with_limit`].
    pub fn from_json(value: &Json) -> Result<Self, AiError> {
        reject_unknown_fields(
            value,
            &[
                "schema",
                "name",
                "license",
                "license_url",
                "source",
                "files",
            ],
            "manifest",
        )?;
        let schema = required_string(value, "schema", "manifest")?;
        if schema != MANIFEST_SCHEMA {
            return Err(manifest_error(format!(
                "unsupported schema `{schema}`; expected `{MANIFEST_SCHEMA}`"
            )));
        }
        let name = required_string(value, "name", "manifest")?;
        let license = required_string(value, "license", "manifest")?;
        let license_url = optional_string(value, "license_url", "manifest")?;
        let source = required_string(value, "source", "manifest")?;
        let files_value = value
            .get("files")
            .and_then(Json::as_array)
            .ok_or_else(|| manifest_error("missing `files` array"))?;
        let files = files_value
            .iter()
            .enumerate()
            .map(|(index, file)| ManifestFile::from_json(file, index))
            .collect::<Result<Vec<_>, _>>()?;
        let manifest = Self {
            name,
            license,
            license_url,
            source,
            files,
        };
        manifest.validate_structure()?;
        Ok(manifest)
    }

    pub fn to_json(&self) -> Json {
        Json::object([
            ("schema", Json::from(MANIFEST_SCHEMA)),
            ("name", Json::from(self.name.as_str())),
            ("license", Json::from(self.license.as_str())),
            ("license_url", optional_json(&self.license_url)),
            ("source", Json::from(self.source.as_str())),
            (
                "files",
                Json::Array(
                    self.files
                        .iter()
                        .map(|file| {
                            Json::object([
                                ("path", Json::from(file.path.as_str())),
                                ("url", Json::from(file.url.as_str())),
                                ("bytes", Json::from(file.bytes)),
                                ("sha256", Json::from(file.sha256.as_str())),
                            ])
                        })
                        .collect(),
                ),
            ),
        ])
    }

    /// Checks every field, including the total declared size against `limit`.
    pub fn validate_with_limit(&self, limit: u64) -> Result<(), AiError> {
        self.validate_structure()?;
        if limit == 0 || limit > MAX_DOWNLOAD_BYTES {
            return Err(manifest_error(format!(
                "download limit must be from 1 to {MAX_DOWNLOAD_BYTES} bytes"
            )));
        }
        let mut total = 0u64;
        for file in &self.files {
            if file.bytes > limit {
                return Err(manifest_error(format!(
                    "file `{}` declares {} bytes, above the {} byte limit",
                    file.path, file.bytes, limit
                )));
            }
            total = total
                .checked_add(file.bytes)
                .ok_or_else(|| manifest_error("declared file sizes overflow the byte counter"))?;
        }
        if total > limit {
            return Err(manifest_error(format!(
                "model declares {total} bytes, above the {limit} byte limit"
            )));
        }
        Ok(())
    }

    fn validate_structure(&self) -> Result<(), AiError> {
        validate_name(&self.name)?;
        validate_text("license", &self.license, MAX_LICENSE_BYTES)?;
        validate_text("source", &self.source, MAX_SOURCE_BYTES)?;
        validate_url("source", &self.source)?;
        if let Some(url) = &self.license_url {
            validate_text("license_url", url, MAX_SOURCE_BYTES)?;
            validate_url("license_url", url)?;
        }
        if self.files.is_empty() {
            return Err(manifest_error("at least one file is required"));
        }
        if self.files.len() > MAX_MODEL_FILES {
            return Err(manifest_error(format!(
                "at most {MAX_MODEL_FILES} files are supported"
            )));
        }
        let mut paths = Vec::with_capacity(self.files.len());
        for file in &self.files {
            file.validate()?;
            if paths.contains(&file.path) {
                return Err(manifest_error(format!(
                    "duplicate file path `{}`",
                    file.path
                )));
            }
            paths.push(file.path.clone());
        }
        Ok(())
    }
}

impl ManifestFile {
    fn from_json(value: &Json, index: usize) -> Result<Self, AiError> {
        let context = format!("file {index}");
        reject_unknown_fields(value, &["path", "url", "bytes", "sha256"], &context)?;
        let path = required_string(value, "path", &context)?;
        let url = required_string(value, "url", &context)?;
        let bytes = value
            .get("bytes")
            .and_then(Json::as_u64)
            .ok_or_else(|| manifest_error(format!("{context} is missing integer `bytes`")))?;
        let sha256 = required_string(value, "sha256", &context)?;
        Ok(Self {
            path,
            url,
            bytes,
            sha256: sha256.to_ascii_lowercase(),
        })
    }

    fn validate(&self) -> Result<(), AiError> {
        validate_relative_path(&self.path)?;
        validate_url("file", &self.url)?;
        if self.bytes == 0 {
            return Err(manifest_error(format!(
                "file `{}` must declare at least one byte",
                self.path
            )));
        }
        validate_sha256(&self.sha256, &format!("file `{}`", self.path))?;
        Ok(())
    }
}

impl InstalledModel {
    pub fn from_json(value: &Json) -> Result<Self, AiError> {
        reject_unknown_fields(
            value,
            &[
                "schema",
                "name",
                "license",
                "license_url",
                "source",
                "manifest_sha256",
                "files",
            ],
            "installed manifest",
        )?;
        let schema = required_string(value, "schema", "installed manifest")?;
        if schema != INSTALL_SCHEMA {
            return Err(installed_error(format!(
                "unsupported schema `{schema}`; expected `{INSTALL_SCHEMA}`"
            )));
        }
        let name = required_string(value, "name", "installed manifest")?;
        let license = required_string(value, "license", "installed manifest")?;
        let license_url = optional_string(value, "license_url", "installed manifest")?;
        let source = required_string(value, "source", "installed manifest")?;
        let manifest_sha256 =
            required_string(value, "manifest_sha256", "installed manifest")?.to_ascii_lowercase();
        let files_value = value
            .get("files")
            .and_then(Json::as_array)
            .ok_or_else(|| installed_error("missing `files` array"))?;
        let files = files_value
            .iter()
            .enumerate()
            .map(|(index, file)| InstalledFile::from_json(file, index))
            .collect::<Result<Vec<_>, _>>()?;
        let model = Self {
            name,
            license,
            license_url,
            source,
            manifest_sha256,
            files,
        };
        model.validate()?;
        Ok(model)
    }

    pub fn to_json(&self) -> Json {
        Json::object([
            ("schema", Json::from(INSTALL_SCHEMA)),
            ("name", Json::from(self.name.as_str())),
            ("license", Json::from(self.license.as_str())),
            ("license_url", optional_json(&self.license_url)),
            ("source", Json::from(self.source.as_str())),
            ("manifest_sha256", Json::from(self.manifest_sha256.as_str())),
            (
                "files",
                Json::Array(
                    self.files
                        .iter()
                        .map(|file| {
                            Json::object([
                                ("path", Json::from(file.path.as_str())),
                                ("url", Json::from(file.url.as_str())),
                                ("bytes", Json::from(file.bytes)),
                                ("sha256", Json::from(file.sha256.as_str())),
                                ("format", Json::from(file.format.as_str())),
                                ("format_version", optional_u32(file.format_version)),
                                ("architecture", optional_json(&file.architecture)),
                                ("parameter_count", Json::from(file.parameter_count)),
                            ])
                        })
                        .collect(),
                ),
            ),
        ])
    }

    fn validate(&self) -> Result<(), AiError> {
        validate_name(&self.name)?;
        validate_text("license", &self.license, MAX_LICENSE_BYTES)?;
        validate_text("source", &self.source, MAX_SOURCE_BYTES)?;
        validate_url("source", &self.source)?;
        if let Some(url) = &self.license_url {
            validate_text("license_url", url, MAX_SOURCE_BYTES)?;
            validate_url("license_url", url)?;
        }
        validate_sha256(&self.manifest_sha256, "manifest_sha256")?;
        if self.files.is_empty() {
            return Err(installed_error("at least one file is required"));
        }
        if self.files.len() > MAX_MODEL_FILES {
            return Err(installed_error(format!(
                "at most {MAX_MODEL_FILES} files are supported"
            )));
        }
        let mut paths = Vec::with_capacity(self.files.len());
        for file in &self.files {
            file.validate()?;
            if paths.contains(&file.path) {
                return Err(installed_error(format!(
                    "duplicate file path `{}`",
                    file.path
                )));
            }
            paths.push(file.path.clone());
        }
        Ok(())
    }

    /// Loads and validates `<directory>/manifest.json` without executing
    /// anything. A symbolic-link manifest is rejected.
    pub fn load(directory: &Path) -> Result<Self, AiError> {
        let path = directory.join(INSTALLED_MANIFEST);
        let metadata =
            fs::symlink_metadata(&path).map_err(|error| io_error("read", &path, error))?;
        if metadata.file_type().is_symlink() {
            return Err(installed_error(format!(
                "`{}` must not be a symbolic link",
                path.display()
            )));
        }
        if !metadata.is_file() {
            return Err(installed_error(format!(
                "`{}` is not a regular file",
                path.display()
            )));
        }
        if metadata.len() > MAX_MANIFEST_BYTES {
            return Err(installed_error(format!(
                "`{}` is {} bytes; the limit is {MAX_MANIFEST_BYTES}",
                path.display(),
                metadata.len()
            )));
        }
        let text = super::bounded_io::read_to_string_bounded(
            &path,
            usize::try_from(MAX_MANIFEST_BYTES).unwrap_or(usize::MAX),
        )
        .map_err(|error| io_error("read", &path, error))?
        .ok_or_else(|| {
            installed_error(format!(
                "`{}` exceeds the {MAX_MANIFEST_BYTES} byte limit",
                path.display()
            ))
        })?;
        let value = json::parse(&text).map_err(|error| {
            AiError::new(
                AI_E_JSON,
                format!("invalid installed manifest `{}`: {error}", path.display()),
            )
        })?;
        Self::from_json(&value)
    }
}

impl InstalledFile {
    fn from_json(value: &Json, index: usize) -> Result<Self, AiError> {
        let context = format!("installed file {index}");
        reject_unknown_fields(
            value,
            &[
                "path",
                "url",
                "bytes",
                "sha256",
                "format",
                "format_version",
                "architecture",
                "parameter_count",
            ],
            &context,
        )?;
        let path = required_string(value, "path", &context)?;
        let url = required_string(value, "url", &context)?;
        let bytes = value
            .get("bytes")
            .and_then(Json::as_u64)
            .ok_or_else(|| installed_error(format!("{context} is missing integer `bytes`")))?;
        let sha256 = required_string(value, "sha256", &context)?.to_ascii_lowercase();
        let format = required_string(value, "format", &context)?;
        let format_version = match value.get("format_version") {
            None | Some(Json::Null) => None,
            Some(value) => Some(
                value
                    .as_u64()
                    .and_then(|value| u32::try_from(value).ok())
                    .ok_or_else(|| {
                        installed_error(format!(
                            "{context} `format_version` must be a 32-bit unsigned integer"
                        ))
                    })?,
            ),
        };
        let architecture = optional_string(value, "architecture", &context)?;
        let parameter_count = value
            .get("parameter_count")
            .and_then(Json::as_u64)
            .ok_or_else(|| {
                installed_error(format!("{context} is missing integer `parameter_count`"))
            })?;
        Ok(Self {
            path,
            url,
            bytes,
            sha256,
            format,
            format_version,
            architecture,
            parameter_count,
        })
    }

    fn validate(&self) -> Result<(), AiError> {
        validate_relative_path(&self.path)?;
        validate_url("file", &self.url)?;
        if self.bytes == 0 {
            return Err(installed_error(format!(
                "file `{}` must declare at least one byte",
                self.path
            )));
        }
        validate_sha256(&self.sha256, &format!("file `{}`", self.path))?;
        if !matches!(self.format.as_str(), "gguf" | "safetensors") {
            return Err(installed_error(format!(
                "file `{}` has unsupported format `{}`",
                self.path, self.format
            )));
        }
        if let Some(architecture) = &self.architecture {
            validate_text(
                &format!("file `{}` architecture", self.path),
                architecture,
                128,
            )?;
        }
        Ok(())
    }
}

/// Downloads, verifies, inspects, and installs one model entry.
///
/// The entry is built in a private staging directory. Any failure removes the
/// staging directory; the final directory only appears after every file has
/// passed size, SHA-256, and model-format inspection.
pub fn pull(manifest_path: &Path, options: &PullOptions) -> Result<PullOutcome, AiError> {
    if options.max_bytes == 0 || options.max_bytes > MAX_DOWNLOAD_BYTES {
        return Err(AiError::new(
            AI_E_CONFIG,
            format!("download limit must be from 1 to {MAX_DOWNLOAD_BYTES} bytes"),
        ));
    }
    let transport_limit = usize::try_from(options.max_bytes).unwrap_or(usize::MAX);
    if u64::try_from(transport_limit).unwrap_or(u64::MAX) < options.max_bytes {
        return Err(AiError::new(
            AI_E_CONFIG,
            format!(
                "downloads larger than {transport_limit} bytes are not supported on this platform"
            ),
        ));
    }

    let (manifest, manifest_sha256) = load_manifest(manifest_path)?;
    manifest.validate_with_limit(options.max_bytes)?;

    let cache_root = prepare_cache_root(&options.cache_root)?;
    let target = cache_root.join(&manifest.name);
    match fs::symlink_metadata(&target) {
        Ok(_) => {
            return Err(AiError::new(
                AI_E_CONFIG,
                format!(
                    "model `{}` is already installed at `{}`; run `vantyx ai remove --name {}` first",
                    manifest.name,
                    target.display(),
                    manifest.name
                ),
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(io_error("read", &target, error)),
    }

    let staging = create_staging_dir(&cache_root)?;
    let result = (|| {
        let policy = if options.allow_network {
            NetworkPolicy::with_network()
        } else {
            NetworkPolicy::local_only()
        };
        let transport = HttpTransport::new(policy)
            .with_timeout(options.timeout)
            .with_max_response_bytes(transport_limit);
        let mut installed_files = Vec::with_capacity(manifest.files.len());
        let mut pulled_files = Vec::with_capacity(manifest.files.len());
        let mut total_bytes = 0u64;

        for file in &manifest.files {
            let destination = staging.join(&file.path);
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent).map_err(|error| io_error("create", parent, error))?;
            }
            download_file(&transport, file, &destination, options.max_bytes)?;
            let summary = model::inspect(&destination)?;
            let expected_format = if file.path.to_ascii_lowercase().ends_with(".gguf") {
                ModelFormat::Gguf
            } else {
                ModelFormat::Safetensors
            };
            if summary.format != expected_format {
                return Err(integrity_error(format!(
                    "file `{}` is a {} file but its extension requires {}",
                    file.path,
                    summary.format.as_str(),
                    expected_format.as_str()
                )));
            }
            if summary.file_bytes != file.bytes || summary.sha256 != file.sha256 {
                return Err(integrity_error(format!(
                    "file `{}` changed between download and inspection",
                    file.path
                )));
            }
            total_bytes = total_bytes
                .checked_add(file.bytes)
                .ok_or_else(|| integrity_error("installed file sizes overflow the byte counter"))?;
            installed_files.push(InstalledFile {
                path: file.path.clone(),
                url: file.url.clone(),
                bytes: file.bytes,
                sha256: file.sha256.clone(),
                format: summary.format.as_str().to_string(),
                format_version: summary.format_version,
                architecture: summary.architecture.clone(),
                parameter_count: summary.parameter_count,
            });
            pulled_files.push(PulledFile {
                path: file.path.clone(),
                bytes: file.bytes,
                sha256: file.sha256.clone(),
                format: summary.format.as_str().to_string(),
                format_version: summary.format_version,
                architecture: summary.architecture,
                parameter_count: summary.parameter_count,
            });
        }

        let installed = InstalledModel {
            name: manifest.name.clone(),
            license: manifest.license.clone(),
            license_url: manifest.license_url.clone(),
            source: manifest.source.clone(),
            manifest_sha256,
            files: installed_files,
        };
        write_installed_manifest(&staging, &installed)?;
        fs::rename(&staging, &target).map_err(|error| io_error("install", &target, error))?;
        Ok(PullOutcome {
            name: installed.name,
            cache_path: target.display().to_string(),
            license: installed.license,
            license_url: installed.license_url,
            source: installed.source,
            files: pulled_files,
            bytes: total_bytes,
        })
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    result
}

/// Re-hashes an installed entry and reports every mismatch. This is offline:
/// it reads only the cache directory.
pub fn verify(cache_root: &Path, name: &str) -> Result<VerifyOutcome, AiError> {
    validate_name(name)?;
    let root = existing_cache_root(cache_root)?;
    let target = installed_directory(&root, name)?;
    let installed = InstalledModel::load(&target)?;
    if installed.name != name {
        return Err(installed_error(format!(
            "installed manifest names `{}` but the directory is `{name}`",
            installed.name
        )));
    }
    let mut files = Vec::with_capacity(installed.files.len());
    let mut ok = true;
    for file in &installed.files {
        let path = target.join(&file.path);
        let mut verified = verify_file(&path, file)?;
        if verified.ok && verified.actual_sha256.as_deref() != Some(file.sha256.as_str()) {
            verified.ok = false;
            verified.reason = Some("sha256 mismatch".to_string());
        }
        ok &= verified.ok;
        files.push(verified);
    }
    Ok(VerifyOutcome {
        name: installed.name,
        cache_path: target.display().to_string(),
        license: installed.license,
        files,
        ok,
    })
}

/// Removes a validated cache entry. Unknown directories, symbolic links, and
/// entries without a matching installed manifest are refused.
pub fn remove(cache_root: &Path, name: &str) -> Result<RemoveOutcome, AiError> {
    validate_name(name)?;
    let root = existing_cache_root(cache_root)?;
    let target = installed_directory(&root, name)?;
    let installed = InstalledModel::load(&target)?;
    if installed.name != name {
        return Err(installed_error(format!(
            "installed manifest names `{}` but the directory is `{name}`",
            installed.name
        )));
    }
    let bytes = installed
        .files
        .iter()
        .try_fold(0u64, |total, file| total.checked_add(file.bytes))
        .ok_or_else(|| installed_error("installed file sizes overflow the byte counter"))?;
    let file_count = installed.files.len();
    fs::remove_dir_all(&target).map_err(|error| io_error("remove", &target, error))?;
    Ok(RemoveOutcome {
        name: installed.name,
        cache_path: target.display().to_string(),
        license: installed.license,
        files: file_count,
        bytes,
    })
}

fn load_manifest(path: &Path) -> Result<(ModelManifest, String), AiError> {
    let metadata = fs::metadata(path).map_err(|error| io_error("read", path, error))?;
    if !metadata.is_file() {
        return Err(AiError::new(
            AI_E_CONFIG,
            format!("manifest `{}` is not a regular file", path.display()),
        ));
    }
    if metadata.len() > MAX_MANIFEST_BYTES {
        return Err(AiError::new(
            AI_E_CONFIG,
            format!(
                "manifest `{}` is {} bytes; the limit is {MAX_MANIFEST_BYTES}",
                path.display(),
                metadata.len()
            ),
        ));
    }
    let text = super::bounded_io::read_to_string_bounded(
        path,
        usize::try_from(MAX_MANIFEST_BYTES).unwrap_or(usize::MAX),
    )
    .map_err(|error| io_error("read", path, error))?
    .ok_or_else(|| {
        AiError::new(
            AI_E_CONFIG,
            format!(
                "manifest `{}` exceeds the {MAX_MANIFEST_BYTES} byte limit",
                path.display()
            ),
        )
    })?;
    let value = json::parse(&text).map_err(|error| {
        AiError::new(
            AI_E_JSON,
            format!("invalid model manifest `{}`: {error}", path.display()),
        )
    })?;
    let manifest = ModelManifest::from_json(&value)?;
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    Ok((manifest, hasher.finalize_hex()))
}

fn prepare_cache_root(path: &Path) -> Result<PathBuf, AiError> {
    if path.as_os_str().is_empty() {
        return Err(AiError::new(
            AI_E_CONFIG,
            "cache directory must not be empty",
        ));
    }
    fs::create_dir_all(path).map_err(|error| io_error("create", path, error))?;
    let canonical = fs::canonicalize(path).map_err(|error| io_error("resolve", path, error))?;
    if !canonical.is_dir() {
        return Err(AiError::new(
            AI_E_CONFIG,
            format!("cache path `{}` is not a directory", canonical.display()),
        ));
    }
    Ok(canonical)
}

fn existing_cache_root(path: &Path) -> Result<PathBuf, AiError> {
    if path.as_os_str().is_empty() {
        return Err(AiError::new(
            AI_E_CONFIG,
            "cache directory must not be empty",
        ));
    }
    let canonical = fs::canonicalize(path).map_err(|error| io_error("resolve", path, error))?;
    if !canonical.is_dir() {
        return Err(AiError::new(
            AI_E_CONFIG,
            format!("cache path `{}` is not a directory", canonical.display()),
        ));
    }
    Ok(canonical)
}

fn installed_directory(root: &Path, name: &str) -> Result<PathBuf, AiError> {
    let target = root.join(name);
    let metadata =
        fs::symlink_metadata(&target).map_err(|error| io_error("read", &target, error))?;
    if metadata.file_type().is_symlink() {
        return Err(AiError::new(
            AI_E_CONFIG,
            format!(
                "refusing to use `{}`: cache entries must not be symbolic links",
                target.display()
            ),
        ));
    }
    if !metadata.is_dir() {
        return Err(AiError::new(
            AI_E_CONFIG,
            format!("`{}` is not a directory", target.display()),
        ));
    }
    Ok(target)
}

fn create_staging_dir(root: &Path) -> Result<PathBuf, AiError> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    for attempt in 0..32 {
        let path = root.join(format!(".tmp-{}-{stamp}-{attempt}", std::process::id()));
        match fs::create_dir(&path) {
            Ok(()) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o700));
                }
                return Ok(path);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(io_error("create", &path, error)),
        }
    }
    Err(AiError::new(
        AI_E_IO,
        format!(
            "cannot create a unique staging directory under `{}`",
            root.display()
        ),
    ))
}

fn download_file(
    transport: &HttpTransport,
    file: &ManifestFile,
    destination: &Path,
    max_bytes: u64,
) -> Result<(), AiError> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut output = options
        .open(destination)
        .map_err(|error| io_error("create", destination, error))?;
    let mut hasher = Sha256::new();
    let mut written = 0u64;
    let stream_result = {
        let mut on_start = |status: u16, _headers: &[(String, String)]| -> Result<(), AiError> {
            if status == 200 {
                Ok(())
            } else {
                Err(AiError::new(
                    AI_E_PROVIDER,
                    format!("download for `{}` returned HTTP {status}", file.path),
                ))
            }
        };
        let mut on_chunk = |chunk: &[u8]| -> Result<(), AiError> {
            let next = written
                .checked_add(chunk.len() as u64)
                .ok_or_else(|| integrity_error("download size overflowed the byte counter"))?;
            if next > file.bytes {
                return Err(AiError::new(
                    AI_E_RESPONSE_TOO_LARGE,
                    format!(
                        "download for `{}` exceeded its declared {} bytes",
                        file.path, file.bytes
                    ),
                ));
            }
            if next > max_bytes {
                return Err(AiError::new(
                    AI_E_RESPONSE_TOO_LARGE,
                    format!(
                        "download for `{}` exceeded the {max_bytes} byte limit",
                        file.path
                    ),
                ));
            }
            hasher.update(chunk);
            output
                .write_all(chunk)
                .map_err(|error| io_error("write", destination, error))?;
            written = next;
            Ok(())
        };
        let mut handlers = StreamHandlers {
            on_start: &mut on_start,
            on_chunk: &mut on_chunk,
        };
        transport.stream_request(
            "GET",
            &file.url,
            &[("Accept".to_string(), "application/octet-stream".to_string())],
            None,
            None,
            &mut handlers,
        )
    };
    if let Err(error) = stream_result {
        drop(output);
        let _ = fs::remove_file(destination);
        return Err(error);
    }
    output
        .sync_all()
        .map_err(|error| io_error("sync", destination, error))?;
    drop(output);
    if written != file.bytes {
        let _ = fs::remove_file(destination);
        return Err(integrity_error(format!(
            "file `{}` downloaded {written} bytes; the manifest declares {}",
            file.path, file.bytes
        )));
    }
    let actual = hasher.finalize_hex();
    if actual != file.sha256 {
        let _ = fs::remove_file(destination);
        return Err(integrity_error(format!(
            "file `{}` has SHA-256 `{actual}`; the manifest expects `{}`",
            file.path, file.sha256
        )));
    }
    Ok(())
}

fn write_installed_manifest(directory: &Path, model: &InstalledModel) -> Result<(), AiError> {
    let text = format!("{}\n", model.to_json().to_compact_string());
    if text.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(installed_error(format!(
            "installed manifest is {} bytes; the limit is {MAX_MANIFEST_BYTES}",
            text.len()
        )));
    }
    let path = directory.join(INSTALLED_MANIFEST);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&path)
        .map_err(|error| io_error("create", &path, error))?;
    file.write_all(text.as_bytes())
        .map_err(|error| io_error("write", &path, error))?;
    file.sync_all()
        .map_err(|error| io_error("sync", &path, error))?;
    Ok(())
}

fn verify_file(path: &Path, file: &InstalledFile) -> Result<VerifiedFile, AiError> {
    let mut result = VerifiedFile {
        path: file.path.clone(),
        expected_bytes: file.bytes,
        actual_bytes: None,
        expected_sha256: file.sha256.clone(),
        actual_sha256: None,
        ok: false,
        reason: None,
    };
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            result.reason = Some("missing".to_string());
            return Ok(result);
        }
        Err(error) => return Err(io_error("read", path, error)),
    };
    if metadata.file_type().is_symlink() {
        result.reason = Some("symbolic link".to_string());
        return Ok(result);
    }
    if !metadata.is_file() {
        result.reason = Some("not a regular file".to_string());
        return Ok(result);
    }
    result.actual_bytes = Some(metadata.len());
    if metadata.len() != file.bytes {
        result.reason = Some(format!(
            "size mismatch: expected {} bytes, found {}",
            file.bytes,
            metadata.len()
        ));
        return Ok(result);
    }
    let mut input = File::open(path).map_err(|error| io_error("open", path, error))?;
    let mut hasher = Sha256::new();
    let mut read = 0u64;
    let mut buffer = [0u8; VERIFY_CHUNK_BYTES];
    loop {
        let count = input
            .read(&mut buffer)
            .map_err(|error| io_error("read", path, error))?;
        if count == 0 {
            break;
        }
        read = read
            .checked_add(count as u64)
            .ok_or_else(|| integrity_error("verified file size overflowed the byte counter"))?;
        if read > file.bytes {
            result.actual_bytes = Some(read);
            result.reason = Some("file grew during verification".to_string());
            return Ok(result);
        }
        hasher.update(&buffer[..count]);
    }
    result.actual_bytes = Some(read);
    result.actual_sha256 = Some(hasher.finalize_hex());
    if read != file.bytes {
        result.reason = Some(format!(
            "size changed during verification: expected {} bytes, read {read}",
            file.bytes
        ));
    } else {
        result.ok = true;
    }
    Ok(result)
}

fn validate_name(name: &str) -> Result<(), AiError> {
    if name.is_empty() {
        return Err(config_error("model name must not be empty"));
    }
    if name.len() > MAX_MODEL_NAME_BYTES {
        return Err(config_error(format!(
            "model name exceeds {MAX_MODEL_NAME_BYTES} bytes"
        )));
    }
    if name.starts_with('.') || name == "." || name == ".." {
        return Err(config_error(
            "model name must not start with `.` or be a dot component",
        ));
    }
    if !name
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        return Err(config_error(
            "model name may contain only ASCII letters, digits, `.`, `_`, and `-`",
        ));
    }
    Ok(())
}

fn validate_relative_path(path: &str) -> Result<(), AiError> {
    if path.is_empty() {
        return Err(config_error("model file path must not be empty"));
    }
    if path.len() > MAX_MODEL_PATH_BYTES {
        return Err(config_error(format!(
            "model file path exceeds {MAX_MODEL_PATH_BYTES} bytes"
        )));
    }
    if path.starts_with('/') || path.contains('\\') || path.contains('\0') {
        return Err(config_error(format!(
            "model file path `{path}` must be a relative slash-separated path"
        )));
    }
    let mut depth = 0usize;
    for component in path.split('/') {
        depth += 1;
        if component.is_empty() || component == "." || component == ".." {
            return Err(config_error(format!(
                "model file path `{path}` contains an empty or dot component"
            )));
        }
        if !component
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
        {
            return Err(config_error(format!(
                "model file path `{path}` contains a character outside ASCII letters, digits, `.`, `_`, and `-`"
            )));
        }
    }
    if depth > MAX_MODEL_PATH_DEPTH {
        return Err(config_error(format!(
            "model file path `{path}` is deeper than {MAX_MODEL_PATH_DEPTH} components"
        )));
    }
    let lower = path.to_ascii_lowercase();
    if !(lower.ends_with(".gguf") || lower.ends_with(".safetensors")) {
        return Err(config_error(format!(
            "model file path `{path}` must end in `.gguf` or `.safetensors`"
        )));
    }
    Ok(())
}

fn validate_text(field: &str, value: &str, max_bytes: usize) -> Result<(), AiError> {
    if value.is_empty() {
        return Err(config_error(format!("`{field}` must not be empty")));
    }
    if value.len() > max_bytes {
        return Err(config_error(format!("`{field}` exceeds {max_bytes} bytes")));
    }
    if value
        .chars()
        .any(|character| character.is_control() || character == '\u{7f}')
    {
        return Err(config_error(format!(
            "`{field}` must not contain control characters"
        )));
    }
    Ok(())
}

fn validate_url(field: &str, value: &str) -> Result<(), AiError> {
    parse_url(value)
        .map_err(|error| config_error(format!("`{field}` URL is invalid: {}", error.message)))?;
    Ok(())
}

fn validate_sha256(value: &str, context: &str) -> Result<(), AiError> {
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(config_error(format!(
            "{context} must be a 64-character hexadecimal SHA-256"
        )));
    }
    Ok(())
}

fn required_string(value: &Json, key: &str, context: &str) -> Result<String, AiError> {
    value
        .get(key)
        .and_then(Json::as_str)
        .map(str::to_string)
        .ok_or_else(|| manifest_error(format!("{context} is missing string `{key}`")))
}

fn optional_string(value: &Json, key: &str, context: &str) -> Result<Option<String>, AiError> {
    match value.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(manifest_error(format!(
            "{context} field `{key}` must be a string or null"
        ))),
    }
}

fn reject_unknown_fields(value: &Json, allowed: &[&str], context: &str) -> Result<(), AiError> {
    let entries = value
        .as_object()
        .ok_or_else(|| manifest_error(format!("{context} must be a JSON object")))?;
    for (key, _) in entries {
        if !allowed.contains(&key.as_str()) {
            return Err(manifest_error(format!(
                "{context} has unknown field `{key}`"
            )));
        }
    }
    Ok(())
}

fn optional_json(value: &Option<String>) -> Json {
    value
        .as_ref()
        .map(|text| Json::from(text.as_str()))
        .unwrap_or(Json::Null)
}

fn optional_u32(value: Option<u32>) -> Json {
    value
        .map(|value| Json::from(u64::from(value)))
        .unwrap_or(Json::Null)
}

fn config_error(message: impl Into<String>) -> AiError {
    AiError::new(AI_E_CONFIG, message)
}

fn manifest_error(message: impl Into<String>) -> AiError {
    AiError::new(
        AI_E_CONFIG,
        format!("invalid model manifest: {}", message.into()),
    )
}

fn installed_error(message: impl Into<String>) -> AiError {
    AiError::new(
        AI_E_CONFIG,
        format!("invalid installed model manifest: {}", message.into()),
    )
}

fn integrity_error(message: impl Into<String>) -> AiError {
    AiError::new(AI_E_INTEGRITY, message)
}

fn io_error(action: &str, path: &Path, error: std::io::Error) -> AiError {
    AiError::new(
        AI_E_IO,
        format!("failed to {action} `{}`: {error}", path.display()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_manifest() -> Json {
        Json::object([
            ("schema", Json::from(MANIFEST_SCHEMA)),
            ("name", Json::from("tiny-llama")),
            ("license", Json::from("Apache-2.0")),
            (
                "license_url",
                Json::from("https://www.apache.org/licenses/LICENSE-2.0"),
            ),
            ("source", Json::from("https://example.com/tiny-llama")),
            (
                "files",
                Json::Array(vec![Json::object([
                    ("path", Json::from("tiny.gguf")),
                    ("url", Json::from("https://example.com/tiny.gguf")),
                    ("bytes", Json::from(16u64)),
                    ("sha256", Json::from("a".repeat(64))),
                ])]),
            ),
        ])
    }

    #[test]
    fn manifest_accepts_a_valid_model() {
        let manifest = ModelManifest::from_json(&valid_manifest()).expect("valid manifest");
        assert_eq!(manifest.name, "tiny-llama");
        assert_eq!(manifest.files.len(), 1);
        manifest
            .validate_with_limit(DEFAULT_MAX_DOWNLOAD_BYTES)
            .unwrap();
        let round_trip = ModelManifest::from_json(&manifest.to_json()).unwrap();
        assert_eq!(round_trip, manifest);
    }

    fn file_field_mut<'a>(value: &'a mut Json, key: &str) -> &'a mut Json {
        let Json::Object(entries) = value else {
            panic!("manifest must be an object");
        };
        let files = entries
            .iter_mut()
            .find(|(name, _)| name.as_str() == "files")
            .map(|(_, value)| value)
            .expect("files field");
        let Json::Array(files) = files else {
            panic!("files must be an array");
        };
        let Json::Object(file) = &mut files[0] else {
            panic!("file must be an object");
        };
        file.iter_mut()
            .find(|(name, _)| name.as_str() == key)
            .map(|(_, value)| value)
            .expect("file field")
    }

    #[test]
    fn manifest_rejects_path_traversal_and_bad_hashes() {
        let mut value = valid_manifest();
        *file_field_mut(&mut value, "path") = Json::from("../escape.gguf");
        assert!(ModelManifest::from_json(&value).is_err());

        let mut bad_hash = valid_manifest();
        *file_field_mut(&mut bad_hash, "sha256") = Json::from("xyz");
        assert!(ModelManifest::from_json(&bad_hash).is_err());
    }

    #[test]
    fn manifest_rejects_duplicates_and_unknown_fields() {
        let mut duplicate = valid_manifest();
        if let Json::Object(entries) = &mut duplicate {
            let files = entries
                .iter_mut()
                .find(|(key, _)| key == "files")
                .map(|(_, value)| value)
                .unwrap();
            if let Json::Array(files) = files {
                let extra = files[0].clone();
                files.push(extra);
            }
        }
        assert!(ModelManifest::from_json(&duplicate).is_err());

        let mut unknown = valid_manifest();
        if let Json::Object(entries) = &mut unknown {
            entries.push(("sha265".to_string(), Json::from("typo")));
        }
        assert!(ModelManifest::from_json(&unknown).is_err());
    }

    #[test]
    fn manifest_rejects_oversized_and_unsupported_files() {
        let manifest = ModelManifest::from_json(&valid_manifest()).unwrap();
        assert!(manifest.validate_with_limit(8).is_err());
        assert!(manifest.validate_with_limit(0).is_err());
        assert!(
            manifest
                .validate_with_limit(MAX_DOWNLOAD_BYTES + 1)
                .is_err()
        );

        let mut json_file = valid_manifest();
        *file_field_mut(&mut json_file, "path") = Json::from("tokenizer.json");
        assert!(ModelManifest::from_json(&json_file).is_err());
    }

    #[test]
    fn installed_manifest_round_trips_and_rejects_symlinks() {
        let directory = std::env::temp_dir().join(format!(
            "vantyx-model-store-unit-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&directory).unwrap();
        let model = InstalledModel {
            name: "tiny-llama".to_string(),
            license: "Apache-2.0".to_string(),
            license_url: Some("https://www.apache.org/licenses/LICENSE-2.0".to_string()),
            source: "https://example.com/tiny-llama".to_string(),
            manifest_sha256: "b".repeat(64),
            files: vec![InstalledFile {
                path: "tiny.gguf".to_string(),
                url: "https://example.com/tiny.gguf".to_string(),
                bytes: 16,
                sha256: "a".repeat(64),
                format: "gguf".to_string(),
                format_version: Some(3),
                architecture: Some("llama".to_string()),
                parameter_count: 8,
            }],
        };
        write_installed_manifest(&directory, &model).unwrap();
        let loaded = InstalledModel::load(&directory).unwrap();
        assert_eq!(loaded, model);

        #[cfg(unix)]
        {
            let linked = directory.join("linked");
            fs::create_dir_all(&linked).unwrap();
            let link = linked.join(INSTALLED_MANIFEST);
            std::os::unix::fs::symlink(directory.join(INSTALLED_MANIFEST), &link).unwrap();
            let error = InstalledModel::load(&linked).expect_err("symlink manifest must fail");
            assert_eq!(error.code, AI_E_CONFIG);
        }
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn verify_detects_tampering_and_remove_is_validated() {
        let root = std::env::temp_dir().join(format!(
            "vantyx-model-store-cache-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let target = root.join("tiny-llama");
        fs::create_dir_all(&target).unwrap();
        let payload = b"GGUF-not-really-a-model";
        fs::write(target.join("tiny.gguf"), payload).unwrap();
        let mut hasher = Sha256::new();
        hasher.update(payload);
        let digest = hasher.finalize_hex();
        let model = InstalledModel {
            name: "tiny-llama".to_string(),
            license: "Apache-2.0".to_string(),
            license_url: None,
            source: "https://example.com/tiny-llama".to_string(),
            manifest_sha256: "b".repeat(64),
            files: vec![InstalledFile {
                path: "tiny.gguf".to_string(),
                url: "https://example.com/tiny.gguf".to_string(),
                bytes: payload.len() as u64,
                sha256: digest,
                format: "gguf".to_string(),
                format_version: Some(3),
                architecture: Some("llama".to_string()),
                parameter_count: 8,
            }],
        };
        write_installed_manifest(&target, &model).unwrap();

        let verified = verify(&root, "tiny-llama").unwrap();
        assert!(verified.ok);

        fs::write(target.join("tiny.gguf"), b"tampered").unwrap();
        let tampered = verify(&root, "tiny-llama").unwrap();
        assert!(!tampered.ok);
        assert_eq!(
            tampered.files[0].reason.as_deref(),
            Some("size mismatch: expected 23 bytes, found 8")
        );

        let removed = remove(&root, "tiny-llama").unwrap();
        assert_eq!(removed.files, 1);
        assert!(!target.exists());

        let unknown = root.join("unknown");
        fs::create_dir_all(&unknown).unwrap();
        assert!(remove(&root, "unknown").is_err());
        assert!(unknown.exists());

        #[cfg(unix)]
        {
            let link = root.join("linked");
            std::os::unix::fs::symlink(&unknown, &link).unwrap();
            assert!(remove(&root, "linked").is_err());
            assert!(link.exists());
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn names_and_paths_are_single_safe_components() {
        for name in ["a", "tiny-llama", "model.v1"] {
            validate_name(name).unwrap();
        }
        for name in ["", ".hidden", "..", "a/b", "a\\b", "a b", "a\0b"] {
            assert!(validate_name(name).is_err(), "name `{name}` must fail");
        }
        for path in ["a.gguf", "shards/a.safetensors"] {
            validate_relative_path(path).unwrap();
        }
        for path in [
            "",
            "/a.gguf",
            "../a.gguf",
            "a//b.gguf",
            "a/./b.gguf",
            "a\\b.gguf",
            "a.json",
            "a/b/c/d/e.gguf",
        ] {
            assert!(
                validate_relative_path(path).is_err(),
                "path `{path}` must fail"
            );
        }
    }
}
