//! Local-first retrieval-augmented generation foundations.
//!
//! This module deliberately stops before generation. It ingests text documents,
//! chunks them with stable ids and line citations, embeds chunks through the
//! provider boundary, builds a hybrid lexical/vector index, persists that index
//! as strict JSON, and evaluates retrieval quality. It never downloads a model,
//! calls a network by itself, or claims that a generated answer is grounded.
//!
//! Security boundaries:
//!
//! - Ingestion is confined to one canonical root, skips symlinks and hidden
//!   paths, and enforces per-file, total-byte, file-count, and depth limits.
//! - The index loader validates every field, vector dimension, id, and size
//!   before rebuilding the lexical index. A malformed or hostile index is
//!   rejected rather than partially accepted.
//! - Saved indexes are written atomically with owner-only permissions on Unix,
//!   because document text is frequently private.

use super::bm25::{Bm25Index, tokenize};
use super::budget::Budget;
use super::embedding::Vector;
use super::json::Json;
use super::provider::{
    AI_E_CAPABILITY, AI_E_INVALID_REQUEST, AI_E_IO, AI_E_JSON, AiError, EmbeddingRequest,
    EmbeddingUsage, MAX_EMBEDDING_DIMENSIONS, MAX_EMBEDDING_ITEM_BYTES, Provider,
};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

/// Version of the persisted index schema.
pub const INDEX_FORMAT_VERSION: u64 = 1;

pub const MAX_FILES: usize = 4_096;
pub const MAX_FILE_BYTES: usize = 1024 * 1024;
pub const MAX_TOTAL_SOURCE_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_TOTAL_CHUNK_BYTES: usize = 48 * 1024 * 1024;
pub const MAX_CHUNKS: usize = 10_000;
pub const MAX_CHUNK_CHARS: usize = 4_096;
pub const MIN_CHUNK_CHARS: usize = 64;
pub const MAX_OVERLAP_CHARS: usize = 2_048;
pub const DEFAULT_CHUNK_CHARS: usize = 900;
pub const DEFAULT_OVERLAP_CHARS: usize = 120;
pub const MAX_QUERY_BYTES: usize = 8 * 1024;
pub const MAX_TOP_K: usize = 100;
pub const MAX_INDEX_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_EVAL_QUERIES: usize = 1_000;
pub const MAX_RELEVANT_PER_QUERY: usize = 64;
pub const MAX_SOURCE_BYTES: usize = 1_024;
pub const MAX_MODEL_BYTES: usize = 256;
/// Maximum number of extension filters accepted by one search.
pub const MAX_FILTER_EXTENSIONS: usize = 16;
/// Maximum bytes in one search extension filter.
pub const MAX_FILTER_EXTENSION_BYTES: usize = 16;
const MAX_WALK_DEPTH: usize = 32;
const MAX_EMBED_BATCH_INPUTS: usize = 64;
const MAX_EMBED_BATCH_BYTES: usize = 24 * 1024;
const RRF_K: f32 = 60.0;

/// Default relevance weight for deterministic MMR diversity reranking.
///
/// Higher values favor the original relevance ranking; lower values favor
/// chunks that are dissimilar to those already selected.
pub const DEFAULT_MMR_LAMBDA: f32 = 0.7;

/// Extensions accepted by the recursive ingester unless overridden.
pub const DEFAULT_EXTENSIONS: &[&str] = &[
    "c", "cc", "cpp", "css", "go", "h", "hpp", "html", "java", "js", "json", "jsx", "kt", "md",
    "markdown", "org", "php", "py", "rb", "rst", "rs", "sh", "sql", "toml", "ts", "tsx", "txt",
    "vtx", "yaml", "yml",
];

const SKIPPED_DIRECTORIES: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    "node_modules",
    "target",
    "__pycache__",
    ".venv",
    "venv",
    "dist",
    "build",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChunkOptions {
    pub max_chars: usize,
    pub overlap_chars: usize,
}

impl Default for ChunkOptions {
    fn default() -> Self {
        Self {
            max_chars: DEFAULT_CHUNK_CHARS,
            overlap_chars: DEFAULT_OVERLAP_CHARS,
        }
    }
}

impl ChunkOptions {
    pub fn new(max_chars: usize, overlap_chars: usize) -> Result<Self, AiError> {
        let options = Self {
            max_chars,
            overlap_chars,
        };
        options.validate()?;
        Ok(options)
    }

    pub fn validate(&self) -> Result<(), AiError> {
        if !(MIN_CHUNK_CHARS..=MAX_CHUNK_CHARS).contains(&self.max_chars) {
            return Err(AiError::new(
                AI_E_INVALID_REQUEST,
                format!(
                    "chunk size must be between {MIN_CHUNK_CHARS} and {MAX_CHUNK_CHARS} characters"
                ),
            ));
        }
        if self.overlap_chars > MAX_OVERLAP_CHARS || self.overlap_chars >= self.max_chars {
            return Err(AiError::new(
                AI_E_INVALID_REQUEST,
                format!(
                    "chunk overlap must be at most {MAX_OVERLAP_CHARS} characters and smaller than the chunk size"
                ),
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chunk {
    pub id: String,
    pub source: String,
    pub start_line: usize,
    pub end_line: usize,
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct IngestOptions {
    pub extensions: Vec<String>,
    pub max_files: usize,
    pub max_file_bytes: usize,
    pub max_total_bytes: usize,
    pub follow_symlinks: bool,
}

impl Default for IngestOptions {
    fn default() -> Self {
        Self {
            extensions: DEFAULT_EXTENSIONS
                .iter()
                .map(|ext| ext.to_string())
                .collect(),
            max_files: MAX_FILES,
            max_file_bytes: MAX_FILE_BYTES,
            max_total_bytes: MAX_TOTAL_SOURCE_BYTES,
            // Kept as an explicit field so callers can see that following
            // symlinks is denied; it is not configurable to true today.
            follow_symlinks: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Document {
    /// Path relative to the ingestion root, using `/` separators.
    pub source: String,
    pub text: String,
}

/// Splits one document into stable, line-cited chunks.
pub fn chunk_document(
    source: &str,
    text: &str,
    options: &ChunkOptions,
) -> Result<Vec<Chunk>, AiError> {
    options.validate()?;
    if source.trim().is_empty() {
        return Err(AiError::new(
            AI_E_INVALID_REQUEST,
            "chunk source must not be empty",
        ));
    }
    if source.len() > MAX_SOURCE_BYTES || source.chars().any(char::is_control) {
        return Err(AiError::new(
            AI_E_INVALID_REQUEST,
            format!(
                "chunk source must be at most {MAX_SOURCE_BYTES} bytes without control characters"
            ),
        ));
    }
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return Ok(Vec::new());
    }

    let mut chunks = Vec::new();
    let mut current: Vec<(usize, &str)> = Vec::new();
    let mut current_chars = 0usize;

    for (index, line) in lines.iter().enumerate() {
        let line_number = index + 1;
        let line_chars = line.chars().count();

        // A single pathological line is split at character boundaries so the
        // index never silently drops data.
        if line_chars > options.max_chars {
            push_lines(&mut chunks, source, &current)?;
            current.clear();
            current_chars = 0;
            let mut byte_start = 0usize;
            while byte_start < line.len() {
                let mut byte_end = byte_start;
                for (count, (offset, character)) in line[byte_start..].char_indices().enumerate() {
                    if count == options.max_chars {
                        break;
                    }
                    byte_end = byte_start + offset + character.len_utf8();
                }
                if byte_end == byte_start {
                    break;
                }
                let piece = &line[byte_start..byte_end];
                push_lines(&mut chunks, source, &[(line_number, piece)])?;
                byte_start = byte_end;
            }
            continue;
        }

        let projected = if current.is_empty() {
            line_chars
        } else {
            current_chars.saturating_add(1).saturating_add(line_chars)
        };
        if !current.is_empty() && projected > options.max_chars {
            push_lines(&mut chunks, source, &current)?;
            // Reserve room for the separator and the line that starts the
            // next chunk. Overlap must not push a chunk past max_chars, which
            // the CLI documents as the maximum characters per chunk.
            let tail_budget = options
                .max_chars
                .saturating_sub(line_chars)
                .saturating_sub(1);
            let tail = overlap_tail(&current, options.overlap_chars.min(tail_budget));
            current = tail;
            current_chars = current
                .iter()
                .map(|(_, text)| text.chars().count())
                .sum::<usize>()
                .saturating_add(current.len().saturating_sub(1));
        }
        current.push((line_number, line));
        current_chars = current_chars.saturating_add(line_chars);
        if current.len() > 1 {
            current_chars = current_chars.saturating_add(1);
        }
    }
    push_lines(&mut chunks, source, &current)?;

    if chunks.len() > MAX_CHUNKS {
        return Err(AiError::new(
            AI_E_INVALID_REQUEST,
            format!(
                "document `{source}` produced {} chunks; the limit is {MAX_CHUNKS}",
                chunks.len()
            ),
        ));
    }
    Ok(chunks)
}

fn overlap_tail<'a>(lines: &[(usize, &'a str)], overlap_chars: usize) -> Vec<(usize, &'a str)> {
    if overlap_chars == 0 || lines.len() < 2 {
        return Vec::new();
    }
    let mut tail = Vec::new();
    let mut chars = 0usize;
    for &(number, line) in lines.iter().rev() {
        // Always leave at least one line in the previous chunk and never copy
        // the whole chunk, which guarantees forward progress.
        if tail.len() + 1 >= lines.len() {
            break;
        }
        let cost = line.chars().count().saturating_add(1);
        if chars.saturating_add(cost) > overlap_chars {
            break;
        }
        chars = chars.saturating_add(cost);
        tail.push((number, line));
    }
    tail.reverse();
    tail
}

fn push_lines(
    chunks: &mut Vec<Chunk>,
    source: &str,
    lines: &[(usize, &str)],
) -> Result<(), AiError> {
    let Some(&(start_line, _)) = lines.first() else {
        return Ok(());
    };
    let end_line = lines
        .last()
        .map(|(number, _)| *number)
        .unwrap_or(start_line);
    let text = lines
        .iter()
        .map(|(_, line)| *line)
        .collect::<Vec<_>>()
        .join("\n");
    if text.trim().is_empty() {
        return Ok(());
    }
    if text.len() > MAX_EMBEDDING_ITEM_BYTES {
        return Err(AiError::new(
            AI_E_INVALID_REQUEST,
            format!(
                "chunk at `{source}` lines {start_line}-{end_line} is {} bytes; the embedding input limit is {MAX_EMBEDDING_ITEM_BYTES}; reduce --chunk-chars",
                text.len()
            ),
        ));
    }
    if chunks.len() >= MAX_CHUNKS {
        return Err(AiError::new(
            AI_E_INVALID_REQUEST,
            format!("chunk count exceeds the limit of {MAX_CHUNKS}"),
        ));
    }
    let id = stable_chunk_id(source, start_line, end_line, &text);
    chunks.push(Chunk {
        id,
        source: source.to_string(),
        start_line,
        end_line,
        text,
    });
    Ok(())
}

/// Stable FNV-1a id over source, line range, and text. Not a cryptographic hash.
pub fn stable_chunk_id(source: &str, start_line: usize, end_line: usize, text: &str) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in source
        .bytes()
        .chain(std::iter::once(0))
        .chain(start_line.to_le_bytes())
        .chain(end_line.to_le_bytes())
        .chain(text.as_bytes().iter().copied())
    {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{source}#L{start_line}-L{end_line}#{hash:016x}")
}

/// Recursively ingests text documents under `root`.
///
/// Hidden files and directories, symlinks, VCS/build directories, and files
/// whose extension is not allowlisted are skipped. Sorted traversal makes the
/// result deterministic across platforms.
pub fn collect_documents(root: &Path, options: &IngestOptions) -> Result<Vec<Document>, AiError> {
    if options.max_files == 0 || options.max_file_bytes == 0 || options.max_total_bytes == 0 {
        return Err(AiError::new(
            AI_E_INVALID_REQUEST,
            "ingestion limits must be greater than zero",
        ));
    }
    if options.extensions.is_empty() {
        return Err(AiError::new(
            AI_E_INVALID_REQUEST,
            "ingestion requires at least one allowed extension",
        ));
    }
    let extensions: HashSet<String> = options
        .extensions
        .iter()
        .map(|extension| extension.trim_start_matches('.').to_ascii_lowercase())
        .collect();
    let canonical = fs::canonicalize(root).map_err(|error| io_error(root, error))?;
    let metadata = fs::symlink_metadata(&canonical).map_err(|error| io_error(root, error))?;
    if metadata.file_type().is_symlink() {
        return Err(AiError::new(
            AI_E_INVALID_REQUEST,
            format!("ingestion root `{}` is a symlink", root.display()),
        ));
    }
    if metadata.is_file() {
        let name = canonical
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        if name.starts_with('.') || !allowed_extension(&canonical, &extensions) {
            return Err(AiError::new(
                AI_E_INVALID_REQUEST,
                format!(
                    "document `{}` is hidden or has an extension outside the allowlist",
                    root.display()
                ),
            ));
        }
        let mut total = 0usize;
        let document = read_document(&canonical, &name, options, &mut total)?;
        return Ok(document.into_iter().collect());
    }
    if !metadata.is_dir() {
        return Err(AiError::new(
            AI_E_INVALID_REQUEST,
            format!(
                "ingestion root `{}` is not a file or directory",
                root.display()
            ),
        ));
    }

    let mut documents = Vec::new();
    let mut total_bytes = 0usize;
    let mut stack = vec![(canonical.clone(), 0usize)];
    while let Some((directory, depth)) = stack.pop() {
        let mut entries = Vec::new();
        for entry in fs::read_dir(&directory).map_err(|error| io_error(&directory, error))? {
            let entry = entry.map_err(|error| io_error(&directory, error))?;
            entries.push(entry);
        }
        entries.sort_by_key(|entry| entry.file_name());
        let mut directories = Vec::new();
        for entry in entries {
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path).map_err(|error| io_error(&path, error))?;
            let file_name = entry.file_name();
            let name = file_name.to_string_lossy();
            if name.starts_with('.') {
                continue;
            }
            if metadata.file_type().is_symlink() {
                continue;
            }
            if metadata.is_dir() {
                if depth < MAX_WALK_DEPTH && !SKIPPED_DIRECTORIES.contains(&name.as_ref()) {
                    directories.push((path, depth + 1));
                }
                continue;
            }
            if !metadata.is_file() || !allowed_extension(&path, &extensions) {
                continue;
            }
            if documents.len() >= options.max_files {
                return Err(AiError::new(
                    AI_E_INVALID_REQUEST,
                    format!("document count exceeds the limit of {}", options.max_files),
                ));
            }
            let relative = path
                .strip_prefix(&canonical)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            if let Some(document) = read_document(&path, &relative, options, &mut total_bytes)? {
                documents.push(document);
            }
        }
        // Push in reverse so LIFO traversal visits sibling directories in
        // alphabetical order after the current directory's files.
        for directory in directories.into_iter().rev() {
            stack.push(directory);
        }
    }
    Ok(documents)
}

fn allowed_extension(path: &Path, extensions: &HashSet<String>) -> bool {
    path.extension()
        .and_then(|value| value.to_str())
        .map(|value| extensions.contains(&value.to_ascii_lowercase()))
        .unwrap_or(false)
}

fn read_document(
    path: &Path,
    source: &str,
    options: &IngestOptions,
    total_bytes: &mut usize,
) -> Result<Option<Document>, AiError> {
    let metadata = fs::symlink_metadata(path).map_err(|error| io_error(path, error))?;
    if metadata.file_type().is_symlink() {
        return Ok(None);
    }
    if metadata.len() > options.max_file_bytes as u64 {
        return Err(AiError::new(
            AI_E_INVALID_REQUEST,
            format!(
                "document `{}` is {} bytes; the per-file limit is {}",
                path.display(),
                metadata.len(),
                options.max_file_bytes
            ),
        ));
    }
    let next_total = total_bytes.saturating_add(metadata.len() as usize);
    if next_total > options.max_total_bytes {
        return Err(AiError::new(
            AI_E_INVALID_REQUEST,
            format!(
                "document corpus exceeds the {} byte source limit",
                options.max_total_bytes
            ),
        ));
    }
    // The metadata check above is only a fast path. Enforce the same limits on
    // the bytes actually read so a file that grows after `symlink_metadata`
    // cannot exceed the per-file or corpus cap.
    let remaining_total = options.max_total_bytes.saturating_sub(*total_bytes);
    let limit = options.max_file_bytes.min(remaining_total);
    let bytes = super::bounded_io::read_bytes_bounded(path, limit)
        .map_err(|error| io_error(path, error))?
        .ok_or_else(|| {
            if limit == options.max_file_bytes {
                AiError::new(
                    AI_E_INVALID_REQUEST,
                    format!(
                        "document `{}` exceeds the {} byte per-file limit",
                        path.display(),
                        options.max_file_bytes
                    ),
                )
            } else {
                AiError::new(
                    AI_E_INVALID_REQUEST,
                    format!(
                        "document corpus exceeds the {} byte source limit",
                        options.max_total_bytes
                    ),
                )
            }
        })?;
    if bytes.contains(&0) {
        return Err(AiError::new(
            AI_E_INVALID_REQUEST,
            format!("document `{}` contains NUL bytes", path.display()),
        ));
    }
    let text = String::from_utf8(bytes).map_err(|_| {
        AiError::new(
            AI_E_INVALID_REQUEST,
            format!("document `{}` is not valid UTF-8", path.display()),
        )
    })?;
    *total_bytes = total_bytes.saturating_add(text.len());
    if text.trim().is_empty() {
        return Ok(None);
    }
    Ok(Some(Document {
        source: source.to_string(),
        text,
    }))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchMode {
    Lexical,
    Semantic,
    Hybrid,
}

impl SearchMode {
    pub fn parse(value: &str) -> Result<Self, AiError> {
        match value {
            "lexical" => Ok(Self::Lexical),
            "semantic" => Ok(Self::Semantic),
            "hybrid" => Ok(Self::Hybrid),
            other => Err(AiError::new(
                AI_E_INVALID_REQUEST,
                format!("unknown search mode `{other}`; expected lexical, semantic, or hybrid"),
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lexical => "lexical",
            Self::Semantic => "semantic",
            Self::Hybrid => "hybrid",
        }
    }
}

/// Structured metadata filter for retrieval.
///
/// Filters are applied to ranked candidates before truncation, so a narrow
/// filter can still fill the requested `limit` when enough chunks match. They
/// select chunks by relative source path and extension; they are not a
/// security boundary, because ingestion confinement is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchFilter {
    /// Keep only chunks whose relative source path starts with this prefix.
    pub source_prefix: Option<String>,
    /// Drop chunks whose relative source path starts with this prefix.
    pub exclude_source_prefix: Option<String>,
    /// Keep only chunks whose source extension is listed here.
    ///
    /// Entries are case-insensitive and may include a leading dot. An empty
    /// list disables extension filtering.
    pub extensions: Vec<String>,
}

impl SearchFilter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether any filter is set.
    pub fn is_active(&self) -> bool {
        self.source_prefix.is_some()
            || self.exclude_source_prefix.is_some()
            || !self.extensions.is_empty()
    }

    /// Validates filter bounds and extension syntax.
    pub fn validate(&self) -> Result<(), AiError> {
        validate_source_filter("source prefix", self.source_prefix.as_deref())?;
        validate_source_filter(
            "excluded source prefix",
            self.exclude_source_prefix.as_deref(),
        )?;
        if self.extensions.len() > MAX_FILTER_EXTENSIONS {
            return Err(invalid(format!(
                "search filter has {} extensions; the limit is {MAX_FILTER_EXTENSIONS}",
                self.extensions.len()
            )));
        }
        for extension in &self.extensions {
            let normalized = normalize_filter_extension(extension);
            if normalized.is_empty()
                || normalized.len() > MAX_FILTER_EXTENSION_BYTES
                || !normalized.chars().all(|c| c.is_ascii_alphanumeric())
            {
                return Err(invalid(format!(
                    "search extension filters must be 1-{MAX_FILTER_EXTENSION_BYTES} alphanumeric bytes"
                )));
            }
        }
        Ok(())
    }

    fn compile(&self) -> Result<CompiledFilter, AiError> {
        self.validate()?;
        Ok(CompiledFilter {
            source_prefix: self.source_prefix.clone(),
            exclude_source_prefix: self.exclude_source_prefix.clone(),
            extensions: self
                .extensions
                .iter()
                .map(|extension| normalize_filter_extension(extension))
                .collect(),
        })
    }
}

struct CompiledFilter {
    source_prefix: Option<String>,
    exclude_source_prefix: Option<String>,
    extensions: Vec<String>,
}

impl CompiledFilter {
    fn is_active(&self) -> bool {
        self.source_prefix.is_some()
            || self.exclude_source_prefix.is_some()
            || !self.extensions.is_empty()
    }

    fn matches(&self, source: &str) -> bool {
        if let Some(prefix) = &self.source_prefix
            && !source.starts_with(prefix)
        {
            return false;
        }
        if let Some(prefix) = &self.exclude_source_prefix
            && source.starts_with(prefix)
        {
            return false;
        }
        if self.extensions.is_empty() {
            return true;
        }
        source_extension(source)
            .is_some_and(|extension| self.extensions.iter().any(|allowed| allowed == &extension))
    }
}

fn validate_source_filter(label: &str, value: Option<&str>) -> Result<(), AiError> {
    let Some(value) = value else {
        return Ok(());
    };
    if value.is_empty() {
        return Err(invalid(format!("search {label} must not be empty")));
    }
    if value.len() > MAX_SOURCE_BYTES {
        return Err(invalid(format!(
            "search {label} exceeds the {MAX_SOURCE_BYTES} byte limit"
        )));
    }
    if value.chars().any(char::is_control) {
        return Err(invalid(format!(
            "search {label} must not contain control characters"
        )));
    }
    Ok(())
}

fn normalize_filter_extension(value: &str) -> String {
    value.trim().trim_start_matches('.').to_ascii_lowercase()
}

fn source_extension(source: &str) -> Option<String> {
    let file = source.rsplit(['/', '\\']).next()?;
    let (stem, extension) = file.rsplit_once('.')?;
    if stem.is_empty() || extension.is_empty() {
        return None;
    }
    Some(extension.to_ascii_lowercase())
}

#[derive(Clone, Debug, PartialEq)]
pub struct RetrievalHit {
    pub id: String,
    pub source: String,
    pub start_line: usize,
    pub end_line: usize,
    pub text: String,
    /// Mode-specific score. Hybrid uses reciprocal-rank fusion.
    pub score: f32,
    pub lexical_score: Option<f32>,
    pub semantic_score: Option<f32>,
    pub lexical_rank: Option<usize>,
    pub semantic_rank: Option<usize>,
}

#[derive(Clone, Debug)]
struct IndexedChunk {
    chunk: Chunk,
    vector: Option<Vector>,
}

/// Chunk-level accounting for an incremental re-index.
///
/// `pending_chunks` counts chunks that are new or changed and therefore need an
/// embedding call. `removed_chunks` counts chunks present in the previous index
/// but absent from the current corpus; they are pruned. Source counts are path
/// sets, so an edited document counts as retained rather than added.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReuseStats {
    pub previous_chunks: usize,
    pub reused_chunks: usize,
    pub pending_chunks: usize,
    pub removed_chunks: usize,
    pub previous_sources: usize,
    pub current_sources: usize,
    pub removed_sources: usize,
    pub added_sources: usize,
}

/// A validated plan for updating an existing vector index without re-embedding
/// unchanged chunks.
///
/// The plan reuses vectors by stable chunk id. Callers embed only
/// [`IncrementalPlan::pending_chunks`] and finish with [`IncrementalPlan::finish`].
#[derive(Clone, Debug)]
pub struct IncrementalPlan {
    provider: String,
    model: String,
    dimensions: usize,
    chunks: Vec<Chunk>,
    vectors: Vec<Option<Vector>>,
    stats: ReuseStats,
}

impl IncrementalPlan {
    pub fn stats(&self) -> &ReuseStats {
        &self.stats
    }

    pub fn chunks(&self) -> &[Chunk] {
        &self.chunks
    }

    /// Chunks that have no reusable vector and must be embedded, in index order.
    pub fn pending_chunks(&self) -> impl Iterator<Item = &Chunk> + '_ {
        self.chunks
            .iter()
            .zip(self.vectors.iter())
            .filter_map(|(chunk, vector)| vector.is_none().then_some(chunk))
    }

    pub fn pending_chunks_owned(&self) -> Vec<Chunk> {
        self.pending_chunks().cloned().collect()
    }

    /// Completes the plan with vectors for `pending_chunks`, in the same order.
    pub fn finish(self, embedded: Vec<Vector>) -> Result<RagIndex, AiError> {
        if embedded.len() != self.stats.pending_chunks {
            return Err(invalid(format!(
                "incremental plan expected {} embedded vectors but received {}",
                self.stats.pending_chunks,
                embedded.len()
            )));
        }
        let mut embedded = embedded.into_iter();
        let mut vectors = Vec::with_capacity(self.chunks.len());
        for vector in self.vectors {
            match vector {
                Some(vector) => vectors.push(vector),
                None => vectors.push(
                    embedded
                        .next()
                        .ok_or_else(|| invalid("incremental plan is missing an embedded vector"))?,
                ),
            }
        }
        RagIndex::new(
            self.provider,
            self.model,
            self.dimensions,
            self.chunks,
            vectors,
        )
    }
}

/// A persisted retrieval index. Search is linear in the number of chunks and is
/// honest about that cost; it is not a production vector database.
#[derive(Clone, Debug)]
pub struct RagIndex {
    provider: String,
    model: String,
    dimensions: usize,
    chunks: Vec<IndexedChunk>,
    bm25: Bm25Index,
}

/// Reranking controls shared by the search entry points.
#[derive(Clone, Copy, Debug, Default)]
struct SearchRerank {
    diversity: Option<f32>,
    deduplicate: bool,
}

impl RagIndex {
    pub fn new(
        provider: impl Into<String>,
        model: impl Into<String>,
        dimensions: usize,
        chunks: Vec<Chunk>,
        vectors: Vec<Vector>,
    ) -> Result<Self, AiError> {
        let provider = provider.into();
        let model = model.into();
        validate_names(&provider, &model)?;
        if !(1..=MAX_EMBEDDING_DIMENSIONS).contains(&dimensions) {
            return Err(AiError::new(
                AI_E_INVALID_REQUEST,
                format!("index dimensions must be between 1 and {MAX_EMBEDDING_DIMENSIONS}"),
            ));
        }
        if chunks.len() != vectors.len() {
            return Err(AiError::new(
                AI_E_INVALID_REQUEST,
                format!(
                    "index has {} chunks but {} vectors",
                    chunks.len(),
                    vectors.len()
                ),
            ));
        }
        if chunks.len() > MAX_CHUNKS {
            return Err(AiError::new(
                AI_E_INVALID_REQUEST,
                format!(
                    "index has {} chunks; the limit is {MAX_CHUNKS}",
                    chunks.len()
                ),
            ));
        }
        let mut ids = HashSet::new();
        let mut bm25 = Bm25Index::new();
        let mut total_bytes = 0usize;
        let mut indexed = Vec::with_capacity(chunks.len());
        for (chunk, vector) in chunks.into_iter().zip(vectors) {
            validate_chunk(&chunk)?;
            if vector.len() != dimensions {
                return Err(AiError::new(
                    AI_E_INVALID_REQUEST,
                    format!(
                        "chunk `{}` vector has {} dimensions; the index declares {dimensions}",
                        chunk.id,
                        vector.len()
                    ),
                ));
            }
            if !ids.insert(chunk.id.clone()) {
                return Err(AiError::new(
                    AI_E_INVALID_REQUEST,
                    format!("duplicate chunk id `{}`", chunk.id),
                ));
            }
            total_bytes = total_bytes.saturating_add(chunk.text.len());
            if total_bytes > MAX_TOTAL_CHUNK_BYTES {
                return Err(AiError::new(
                    AI_E_INVALID_REQUEST,
                    format!(
                        "index text exceeds the {} byte limit",
                        MAX_TOTAL_CHUNK_BYTES
                    ),
                ));
            }
            bm25.insert(chunk.id.clone(), chunk.text.clone());
            indexed.push(IndexedChunk {
                chunk,
                vector: Some(vector),
            });
        }
        Ok(Self {
            provider,
            model,
            dimensions,
            chunks: indexed,
            bm25,
        })
    }

    /// Builds a lexical-only index with no stored vectors.
    pub fn lexical(
        provider: impl Into<String>,
        model: impl Into<String>,
        chunks: Vec<Chunk>,
    ) -> Result<Self, AiError> {
        let provider = provider.into();
        let model = model.into();
        validate_names(&provider, &model)?;
        if chunks.len() > MAX_CHUNKS {
            return Err(AiError::new(
                AI_E_INVALID_REQUEST,
                format!(
                    "index has {} chunks; the limit is {MAX_CHUNKS}",
                    chunks.len()
                ),
            ));
        }
        let mut ids = HashSet::new();
        let mut bm25 = Bm25Index::new();
        let mut total_bytes = 0usize;
        let mut indexed = Vec::with_capacity(chunks.len());
        for chunk in chunks {
            validate_chunk(&chunk)?;
            if !ids.insert(chunk.id.clone()) {
                return Err(AiError::new(
                    AI_E_INVALID_REQUEST,
                    format!("duplicate chunk id `{}`", chunk.id),
                ));
            }
            total_bytes = total_bytes.saturating_add(chunk.text.len());
            if total_bytes > MAX_TOTAL_CHUNK_BYTES {
                return Err(AiError::new(
                    AI_E_INVALID_REQUEST,
                    format!(
                        "index text exceeds the {} byte limit",
                        MAX_TOTAL_CHUNK_BYTES
                    ),
                ));
            }
            bm25.insert(chunk.id.clone(), chunk.text.clone());
            indexed.push(IndexedChunk {
                chunk,
                vector: None,
            });
        }
        Ok(Self {
            provider,
            model,
            dimensions: 0,
            chunks: indexed,
            bm25,
        })
    }

    pub fn provider(&self) -> &str {
        &self.provider
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn dimensions(&self) -> usize {
        self.dimensions
    }

    pub fn len(&self) -> usize {
        self.chunks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    pub fn has_vectors(&self) -> bool {
        self.dimensions > 0
            && !self.chunks.is_empty()
            && self.chunks.iter().all(|chunk| chunk.vector.is_some())
    }

    /// Plans an incremental update from this index to a new chunk set.
    ///
    /// Vectors are reused only when the provider, model, dimensions, and stable
    /// chunk id all match. A matching id commits the same source, line range, and
    /// text, so reusing its vector is equivalent to re-embedding it. Removed
    /// chunks are pruned from the new index.
    pub fn plan_incremental(
        &self,
        provider: impl Into<String>,
        model: impl Into<String>,
        dimensions: usize,
        chunks: Vec<Chunk>,
    ) -> Result<IncrementalPlan, AiError> {
        let provider = provider.into();
        let model = model.into();
        validate_names(&provider, &model)?;
        if self.dimensions == 0 {
            return Err(invalid(
                "incremental re-indexing requires a semantic index with stored vectors; rebuild with --mode semantic",
            ));
        }
        if provider != self.provider || model != self.model || dimensions != self.dimensions {
            return Err(invalid(format!(
                "incremental re-indexing requires the same provider, model, and dimensions as the existing index (provider `{}`, model `{}`, {} dimensions); rebuild without --incremental to change them",
                self.provider, self.model, self.dimensions
            )));
        }
        validate_chunk_set(&chunks)?;

        let mut previous: HashMap<&str, &Vector> = HashMap::with_capacity(self.chunks.len());
        let mut previous_sources: HashSet<&str> = HashSet::new();
        for indexed in &self.chunks {
            previous_sources.insert(indexed.chunk.source.as_str());
            if let Some(vector) = indexed.vector.as_ref() {
                previous.insert(indexed.chunk.id.as_str(), vector);
            }
        }

        let mut current_ids: HashSet<&str> = HashSet::with_capacity(chunks.len());
        let mut current_sources: HashSet<&str> = HashSet::new();
        let mut vectors = Vec::with_capacity(chunks.len());
        let mut reused_chunks = 0usize;
        let mut pending_chunks = 0usize;
        for chunk in &chunks {
            current_ids.insert(chunk.id.as_str());
            current_sources.insert(chunk.source.as_str());
            match previous.get(chunk.id.as_str()) {
                Some(vector) => {
                    vectors.push(Some((*vector).clone()));
                    reused_chunks += 1;
                }
                None => {
                    vectors.push(None);
                    pending_chunks += 1;
                }
            }
        }
        let removed_chunks = self
            .chunks
            .iter()
            .filter(|indexed| !current_ids.contains(indexed.chunk.id.as_str()))
            .count();
        let removed_sources = previous_sources
            .iter()
            .filter(|source| !current_sources.contains(*source))
            .count();
        let added_sources = current_sources
            .iter()
            .filter(|source| !previous_sources.contains(*source))
            .count();
        let stats = ReuseStats {
            previous_chunks: self.chunks.len(),
            reused_chunks,
            pending_chunks,
            removed_chunks,
            previous_sources: previous_sources.len(),
            current_sources: current_sources.len(),
            removed_sources,
            added_sources,
        };
        Ok(IncrementalPlan {
            provider,
            model,
            dimensions,
            chunks,
            vectors,
            stats,
        })
    }

    pub fn chunks(&self) -> impl Iterator<Item = &Chunk> {
        self.chunks.iter().map(|indexed| &indexed.chunk)
    }

    pub fn chunk(&self, id: &str) -> Option<&Chunk> {
        self.chunks
            .iter()
            .find(|indexed| indexed.chunk.id == id)
            .map(|indexed| &indexed.chunk)
    }

    pub fn search(
        &self,
        query: &str,
        query_vector: Option<&Vector>,
        mode: SearchMode,
        limit: usize,
    ) -> Result<Vec<RetrievalHit>, AiError> {
        self.search_with_filter(query, query_vector, mode, limit, &SearchFilter::default())
    }

    /// Search only chunks whose relative source path starts with `source_prefix`.
    /// The prefix is metadata, not a security boundary; ingestion confinement is.
    pub fn search_with_source(
        &self,
        query: &str,
        query_vector: Option<&Vector>,
        mode: SearchMode,
        limit: usize,
        source_prefix: Option<&str>,
    ) -> Result<Vec<RetrievalHit>, AiError> {
        let filter = SearchFilter {
            source_prefix: source_prefix.map(str::to_string),
            ..SearchFilter::default()
        };
        self.search_with_filter(query, query_vector, mode, limit, &filter)
    }

    /// Search with structured source and extension filters.
    pub fn search_with_filter(
        &self,
        query: &str,
        query_vector: Option<&Vector>,
        mode: SearchMode,
        limit: usize,
        filter: &SearchFilter,
    ) -> Result<Vec<RetrievalHit>, AiError> {
        self.search_inner(
            query,
            query_vector,
            mode,
            limit,
            filter,
            SearchRerank::default(),
        )
    }

    /// Search with exact-text deduplication across the ranked candidate pool.
    ///
    /// Chunks whose trimmed text is identical are suppressed before truncation,
    /// keeping the highest-ranked copy. The candidate pool is widened so a
    /// duplicate-heavy corpus can still fill `limit`. Deduplication is exact
    /// text matching only: it does not detect near-duplicates, paraphrases, or
    /// semantic redundancy. MMR diversity reranking already performs this
    /// suppression.
    pub fn search_dedup(
        &self,
        query: &str,
        query_vector: Option<&Vector>,
        mode: SearchMode,
        limit: usize,
    ) -> Result<Vec<RetrievalHit>, AiError> {
        self.search_with_filter_dedup(query, query_vector, mode, limit, &SearchFilter::default())
    }

    /// Filtered search with exact-text deduplication across the ranked pool.
    ///
    /// See [`RagIndex::search_dedup`] for the matching rules.
    pub fn search_with_filter_dedup(
        &self,
        query: &str,
        query_vector: Option<&Vector>,
        mode: SearchMode,
        limit: usize,
        filter: &SearchFilter,
    ) -> Result<Vec<RetrievalHit>, AiError> {
        self.search_inner(
            query,
            query_vector,
            mode,
            limit,
            filter,
            SearchRerank {
                diversity: None,
                deduplicate: true,
            },
        )
    }

    /// Search with deterministic maximal-marginal-relevance (MMR) reranking.
    ///
    /// Candidates are selected to balance relevance (`lambda`) against
    /// similarity to already-selected chunks (`1 - lambda`). Chunks with
    /// identical trimmed text are suppressed before selection. The result is
    /// deterministic: ties keep the earlier candidate, and candidate order is
    /// established by the underlying lexical or semantic ranking.
    pub fn search_with_source_diverse(
        &self,
        query: &str,
        query_vector: Option<&Vector>,
        mode: SearchMode,
        limit: usize,
        source_prefix: Option<&str>,
        lambda: f32,
    ) -> Result<Vec<RetrievalHit>, AiError> {
        let filter = SearchFilter {
            source_prefix: source_prefix.map(str::to_string),
            ..SearchFilter::default()
        };
        self.search_with_filter_diverse(query, query_vector, mode, limit, &filter, lambda)
    }

    /// Filtered search with deterministic MMR reranking.
    pub fn search_with_filter_diverse(
        &self,
        query: &str,
        query_vector: Option<&Vector>,
        mode: SearchMode,
        limit: usize,
        filter: &SearchFilter,
        lambda: f32,
    ) -> Result<Vec<RetrievalHit>, AiError> {
        self.search_inner(
            query,
            query_vector,
            mode,
            limit,
            filter,
            SearchRerank {
                diversity: Some(lambda),
                deduplicate: false,
            },
        )
    }

    fn search_inner(
        &self,
        query: &str,
        query_vector: Option<&Vector>,
        mode: SearchMode,
        limit: usize,
        filter: &SearchFilter,
        rerank: SearchRerank,
    ) -> Result<Vec<RetrievalHit>, AiError> {
        let SearchRerank {
            diversity,
            deduplicate,
        } = rerank;
        let filter = filter.compile()?;
        if let Some(lambda) = diversity
            && (!lambda.is_finite() || !(0.0..=1.0).contains(&lambda))
        {
            return Err(AiError::new(
                AI_E_INVALID_REQUEST,
                "diversity lambda must be a finite number between 0.0 and 1.0",
            ));
        }
        if query.trim().is_empty() {
            return Err(AiError::new(
                AI_E_INVALID_REQUEST,
                "search query must not be empty",
            ));
        }
        if query.len() > MAX_QUERY_BYTES {
            return Err(AiError::new(
                AI_E_INVALID_REQUEST,
                format!("search query exceeds the {MAX_QUERY_BYTES} byte limit"),
            ));
        }
        if !(1..=MAX_TOP_K).contains(&limit) {
            return Err(AiError::new(
                AI_E_INVALID_REQUEST,
                format!("top-k must be between 1 and {MAX_TOP_K}"),
            ));
        }
        if self.is_empty() {
            return Ok(Vec::new());
        }
        if mode != SearchMode::Lexical && !self.has_vectors() {
            return Err(AiError::new(
                AI_E_CAPABILITY,
                "this index has no vectors; rebuild it with an embedding provider or use --mode lexical",
            ));
        }
        if let Some(vector) = query_vector
            && self.has_vectors()
            && vector.len() != self.dimensions
        {
            return Err(AiError::new(
                AI_E_INVALID_REQUEST,
                format!(
                    "query vector has {} dimensions; the index has {}",
                    vector.len(),
                    self.dimensions
                ),
            ));
        }

        // A filter may discard most candidates, so rank the whole index before
        // truncating. Hybrid fusion must also see the complete per-mode
        // rankings: reciprocal-rank fusion is not top-k decomposable, and a
        // document just past a per-list cutoff can appear in both lists and
        // outrank every truncated result. Deduplication and diversity also
        // need the full ranking: a fixed candidate pool can be entirely
        // duplicate text, leaving fewer than `limit` unique results even when
        // the index contains enough of them. Both sub-searches already score
        // the whole index, so retaining their full rankings adds no ranking
        // work. Diversity still caps its MMR pool after deduplication.
        let candidate_limit = if filter.is_active()
            || mode == SearchMode::Hybrid
            || deduplicate
            || diversity.is_some()
        {
            self.chunks.len()
        } else {
            limit
        };
        // Look chunks up by id once. `chunk()` and `source_matches()` scan the
        // whole index, which made a full hybrid ranking quadratic.
        let chunks_by_id: HashMap<&str, &Chunk> = self
            .chunks
            .iter()
            .map(|indexed| (indexed.chunk.id.as_str(), &indexed.chunk))
            .collect();
        let lexical = if mode != SearchMode::Semantic {
            self.bm25.search(query, candidate_limit)
        } else {
            Vec::new()
        };
        let semantic = if mode != SearchMode::Lexical {
            let vector = query_vector.ok_or_else(|| {
                AiError::new(
                    AI_E_INVALID_REQUEST,
                    format!(
                        "{0} search requires a query vector; pass a provider with embeddings",
                        mode.as_str()
                    ),
                )
            })?;
            self.semantic_search(vector, candidate_limit)?
        } else {
            Vec::new()
        };

        let hits: Vec<RetrievalHit> = match mode {
            SearchMode::Lexical => lexical
                .into_iter()
                .filter(|hit| {
                    chunks_by_id
                        .get(hit.id.as_str())
                        .is_some_and(|chunk| filter.matches(&chunk.source))
                })
                .filter_map(|hit| {
                    let chunk = chunks_by_id.get(hit.id.as_str())?;
                    Some(hit_from_chunk(
                        chunk,
                        hit.score,
                        Some(hit.score),
                        None,
                        None,
                        None,
                    ))
                })
                .collect(),
            SearchMode::Semantic => semantic
                .into_iter()
                .filter(|hit| {
                    chunks_by_id
                        .get(hit.id.as_str())
                        .is_some_and(|chunk| filter.matches(&chunk.source))
                })
                .filter_map(|hit| {
                    let chunk = chunks_by_id.get(hit.id.as_str())?;
                    Some(hit_from_chunk(
                        chunk,
                        hit.score,
                        None,
                        Some(hit.score),
                        None,
                        None,
                    ))
                })
                .collect(),
            SearchMode::Hybrid => {
                let mut fused: Vec<RetrievalHit> = Vec::new();
                let mut fused_index: HashMap<&str, usize> = HashMap::new();
                for (rank, hit) in lexical
                    .iter()
                    .filter(|hit| {
                        chunks_by_id
                            .get(hit.id.as_str())
                            .is_some_and(|chunk| filter.matches(&chunk.source))
                    })
                    .enumerate()
                {
                    if let Some(chunk) = chunks_by_id.get(hit.id.as_str()) {
                        let score = reciprocal_rank(rank);
                        fused_index.insert(hit.id.as_str(), fused.len());
                        fused.push(hit_from_chunk(
                            chunk,
                            score,
                            Some(hit.score),
                            None,
                            Some(rank + 1),
                            None,
                        ));
                    }
                }
                for (rank, hit) in semantic
                    .iter()
                    .filter(|hit| {
                        chunks_by_id
                            .get(hit.id.as_str())
                            .is_some_and(|chunk| filter.matches(&chunk.source))
                    })
                    .enumerate()
                {
                    let score = reciprocal_rank(rank);
                    if let Some(&position) = fused_index.get(hit.id.as_str()) {
                        let existing = &mut fused[position];
                        existing.score += score;
                        existing.semantic_score = Some(hit.score);
                        existing.semantic_rank = Some(rank + 1);
                    } else if let Some(chunk) = chunks_by_id.get(hit.id.as_str()) {
                        fused_index.insert(hit.id.as_str(), fused.len());
                        fused.push(hit_from_chunk(
                            chunk,
                            score,
                            None,
                            Some(hit.score),
                            None,
                            Some(rank + 1),
                        ));
                    }
                }
                fused.sort_by(|left, right| {
                    right
                        .score
                        .partial_cmp(&left.score)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| left.id.cmp(&right.id))
                });
                fused
            }
        };

        let mut hits = if deduplicate || diversity.is_some() {
            deduplicate_hits(hits)
        } else {
            hits
        };
        if let Some(lambda) = diversity {
            // Deduplication already ran, so duplicates cannot consume the MMR
            // pool. The pool bounds similarity work, not ranking.
            let pool = diversity_candidates(limit);
            if hits.len() > pool {
                hits.truncate(pool);
            }
            self.diversify_hits(hits, lambda, limit)
        } else {
            hits.truncate(limit);
            Ok(hits)
        }
    }

    /// Applies deterministic MMR selection to already-deduplicated hits.
    ///
    /// Similarity uses stored vectors when every candidate has one; otherwise
    /// it uses token Jaccard similarity over the chunk text, so lexical-only
    /// indexes can also be diversified.
    fn diversify_hits(
        &self,
        hits: Vec<RetrievalHit>,
        lambda: f32,
        limit: usize,
    ) -> Result<Vec<RetrievalHit>, AiError> {
        if hits.len() <= 1 {
            return Ok(hits);
        }
        // Build the id-to-vector map once. Looking each hit up with a linear
        // scan made reranking quadratic before any similarity was computed.
        let vectors_by_id: HashMap<&str, &Vector> = self
            .chunks
            .iter()
            .filter_map(|indexed| {
                indexed
                    .vector
                    .as_ref()
                    .map(|vector| (indexed.chunk.id.as_str(), vector))
            })
            .collect();
        let vectors: Vec<Option<&Vector>> = hits
            .iter()
            .map(|hit| vectors_by_id.get(hit.id.as_str()).copied())
            .collect();
        let use_vectors = vectors.iter().all(Option::is_some);
        let token_sets: Vec<HashSet<String>> = if use_vectors {
            Vec::new()
        } else {
            hits.iter()
                .map(|hit| tokenize(&hit.text).into_iter().collect())
                .collect()
        };
        // MMR only needs the similarity between a selected hit and the
        // remaining candidates. A full n-by-n matrix allocated 4*n^2 bytes and
        // did n^2 work even when a handful of hits were requested; a filtered
        // search can rank the whole 10,000-chunk index, so that matrix reached
        // 400 MB. Compute only the pairs the selection actually needs.
        mmr_select(
            hits,
            |left, right| {
                if use_vectors {
                    let left_vector = vectors[left].expect("all candidates have vectors");
                    let right_vector = vectors[right].expect("all candidates have vectors");
                    if left_vector.norm() == 0.0 || right_vector.norm() == 0.0 {
                        Ok(0.0)
                    } else {
                        Ok(left_vector.cosine_similarity(right_vector)?.clamp(0.0, 1.0))
                    }
                } else {
                    Ok(jaccard_similarity(&token_sets[left], &token_sets[right]))
                }
            },
            lambda,
            limit,
        )
    }

    fn semantic_search(&self, query: &Vector, limit: usize) -> Result<Vec<ScoredId>, AiError> {
        let mut hits = Vec::with_capacity(self.chunks.len());
        for indexed in &self.chunks {
            let vector = indexed.vector.as_ref().ok_or_else(|| {
                AiError::new(AI_E_CAPABILITY, "index contains a chunk without a vector")
            })?;
            let score = query.cosine_similarity(vector)?;
            if score.is_finite() {
                hits.push(ScoredId {
                    id: indexed.chunk.id.clone(),
                    score,
                });
            }
        }
        hits.sort_by(|left, right| {
            right
                .score
                .partial_cmp(&left.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| left.id.cmp(&right.id))
        });
        hits.truncate(limit);
        Ok(hits)
    }

    pub fn to_json(&self) -> Json {
        let chunks = self
            .chunks
            .iter()
            .map(|indexed| {
                let vector = indexed
                    .vector
                    .as_ref()
                    .map(|vector| {
                        Json::Array(
                            vector
                                .values()
                                .iter()
                                .map(|value| Json::from(f64::from(*value)))
                                .collect(),
                        )
                    })
                    .unwrap_or(Json::Null);
                Json::object([
                    ("id", Json::from(indexed.chunk.id.clone())),
                    ("source", Json::from(indexed.chunk.source.clone())),
                    ("start_line", Json::from(indexed.chunk.start_line as u64)),
                    ("end_line", Json::from(indexed.chunk.end_line as u64)),
                    ("text", Json::from(indexed.chunk.text.clone())),
                    ("vector", vector),
                ])
            })
            .collect();
        Json::object([
            ("version", Json::from(INDEX_FORMAT_VERSION)),
            ("provider", Json::from(self.provider.clone())),
            ("model", Json::from(self.model.clone())),
            ("dimensions", Json::from(self.dimensions as u64)),
            ("chunks", Json::Array(chunks)),
        ])
    }

    pub fn from_json(value: &Json) -> Result<Self, AiError> {
        if value.get("version").and_then(Json::as_u64) != Some(INDEX_FORMAT_VERSION) {
            return Err(AiError::new(
                AI_E_INVALID_REQUEST,
                format!("unsupported RAG index version; expected {INDEX_FORMAT_VERSION}"),
            ));
        }
        let provider = required_string(value, "provider", MAX_MODEL_BYTES)?;
        let model = required_string(value, "model", MAX_MODEL_BYTES)?;
        let dimensions = required_usize(value, "dimensions")?;
        if dimensions > MAX_EMBEDDING_DIMENSIONS {
            return Err(AiError::new(
                AI_E_INVALID_REQUEST,
                format!("index dimensions exceed the {MAX_EMBEDDING_DIMENSIONS} limit"),
            ));
        }
        let entries = value
            .get("chunks")
            .and_then(Json::as_array)
            .ok_or_else(|| invalid("index is missing array `chunks`"))?;
        if entries.len() > MAX_CHUNKS {
            return Err(AiError::new(
                AI_E_INVALID_REQUEST,
                format!(
                    "index has {} chunks; the limit is {MAX_CHUNKS}",
                    entries.len()
                ),
            ));
        }
        let mut chunks = Vec::with_capacity(entries.len());
        let mut vector_count = 0usize;
        let mut total_text = 0usize;
        for entry in entries {
            if entry.as_object().is_none() {
                return Err(invalid("every index chunk must be an object"));
            }
            let id = required_string(entry, "id", MAX_SOURCE_BYTES + 128)?;
            let source = required_string(entry, "source", MAX_SOURCE_BYTES)?;
            let text = required_text(entry, "text", MAX_EMBEDDING_ITEM_BYTES)?;
            let start_line = required_usize(entry, "start_line")?;
            let end_line = required_usize(entry, "end_line")?;
            if start_line == 0 || end_line < start_line {
                return Err(invalid(format!(
                    "chunk `{id}` has an invalid line range {start_line}-{end_line}"
                )));
            }
            total_text = total_text.saturating_add(text.len());
            if total_text > MAX_TOTAL_CHUNK_BYTES {
                return Err(invalid(format!(
                    "index text exceeds the {MAX_TOTAL_CHUNK_BYTES} byte limit"
                )));
            }
            let vector = match entry.get("vector") {
                None | Some(Json::Null) => None,
                Some(Json::Array(values)) => {
                    if dimensions == 0 || values.len() != dimensions {
                        return Err(invalid(format!(
                            "chunk `{id}` has {} vector values; expected {dimensions}",
                            values.len()
                        )));
                    }
                    let values = values
                        .iter()
                        .map(|value| {
                            value
                                .as_f64()
                                .filter(|number| number.is_finite())
                                .ok_or_else(|| {
                                    invalid(format!("chunk `{id}` has a non-finite vector value"))
                                })
                        })
                        .collect::<Result<Vec<f64>, AiError>>()?;
                    vector_count += 1;
                    Some(Vector::new(
                        values.into_iter().map(|value| value as f32).collect(),
                    )?)
                }
                Some(_) => {
                    return Err(invalid(format!(
                        "chunk `{id}` vector must be an array or null"
                    )));
                }
            };
            chunks.push((
                Chunk {
                    id,
                    source,
                    start_line,
                    end_line,
                    text,
                },
                vector,
            ));
        }

        if vector_count == 0 {
            if dimensions == 0 {
                return Self::lexical(
                    provider,
                    model,
                    chunks.into_iter().map(|(chunk, _)| chunk).collect(),
                );
            }
            if !chunks.is_empty() {
                return Err(invalid(
                    "a vector index contains chunks without vectors; rebuild it",
                ));
            }
            // An empty semantic index is valid: it records the provider, model,
            // and dimensions after every document was removed.
            return Self::new(provider, model, dimensions, Vec::new(), Vec::new());
        }
        if vector_count != chunks.len() {
            return Err(invalid(
                "index mixes chunks with and without vectors; rebuild it",
            ));
        }
        if dimensions == 0 {
            return Err(invalid("vector indexes must declare non-zero dimensions"));
        }
        let (chunks, vectors): (Vec<Chunk>, Vec<Vector>) = chunks
            .into_iter()
            .map(|(chunk, vector)| {
                let vector = vector.expect("vector count was validated");
                (chunk, vector)
            })
            .unzip();
        Self::new(provider, model, dimensions, chunks, vectors)
    }

    /// Writes the index atomically with owner-only permissions on Unix.
    pub fn save(&self, path: &Path) -> Result<(), AiError> {
        let text = self.to_json().to_string();
        if text.len() > MAX_INDEX_BYTES {
            return Err(AiError::new(
                AI_E_INVALID_REQUEST,
                format!(
                    "serialized index is {} bytes; the limit is {MAX_INDEX_BYTES}",
                    text.len()
                ),
            ));
        }
        super::atomic::write_private_atomic(path, text.as_bytes())
    }

    pub fn load(path: &Path) -> Result<Self, AiError> {
        let metadata = fs::metadata(path).map_err(|error| io_error(path, error))?;
        if metadata.len() > MAX_INDEX_BYTES as u64 {
            return Err(AiError::new(
                AI_E_INVALID_REQUEST,
                format!(
                    "index `{}` is {} bytes; the limit is {MAX_INDEX_BYTES}",
                    path.display(),
                    metadata.len()
                ),
            ));
        }
        let text = super::bounded_io::read_to_string_bounded(path, MAX_INDEX_BYTES)
            .map_err(|error| io_error(path, error))?
            .ok_or_else(|| {
                AiError::new(
                    AI_E_INVALID_REQUEST,
                    format!(
                        "index `{}` exceeds the {MAX_INDEX_BYTES} byte limit",
                        path.display()
                    ),
                )
            })?;
        let value = super::json::parse(&text).map_err(|error| {
            AiError::new(
                AI_E_JSON,
                format!("invalid RAG index `{}`: {error}", path.display()),
            )
        })?;
        Self::from_json(&value)
    }
}

#[derive(Clone, Debug)]
struct ScoredId {
    id: String,
    score: f32,
}

fn reciprocal_rank(zero_based_rank: usize) -> f32 {
    1.0 / (RRF_K + (zero_based_rank as f32) + 1.0)
}

/// Candidate pool for diversity reranking: at least 20, at most `MAX_TOP_K`.
fn diversity_candidates(limit: usize) -> usize {
    limit.saturating_mul(4).clamp(20, MAX_TOP_K).max(limit)
}

/// Removes chunks whose trimmed text is identical, keeping the first one.
///
/// The input is already ordered by relevance, so the kept hit is the highest
/// ranked copy. Citations for the removed copy are not reported.
fn deduplicate_hits(hits: Vec<RetrievalHit>) -> Vec<RetrievalHit> {
    let mut seen = HashSet::new();
    let mut unique = Vec::with_capacity(hits.len());
    for hit in hits {
        let key = hit.text.trim().to_string();
        if seen.insert(key) {
            unique.push(hit);
        }
    }
    unique
}

fn jaccard_similarity(left: &HashSet<String>, right: &HashSet<String>) -> f32 {
    if left.is_empty() || right.is_empty() {
        return 0.0;
    }
    let (small, large) = if left.len() <= right.len() {
        (left, right)
    } else {
        (right, left)
    };
    let intersection = small
        .iter()
        .filter(|token| large.contains(token.as_str()))
        .count();
    let union = left.len() + right.len() - intersection;
    if union == 0 {
        0.0
    } else {
        intersection as f32 / union as f32
    }
}

/// Selects up to `limit` hits with maximal marginal relevance.
///
/// Relevance is normalized by the best candidate score, so `lambda` is
/// comparable across lexical, semantic, and hybrid modes. Similarity must be in
/// `[0, 1]`. Ties keep the earlier candidate for deterministic output.
///
/// `similarity` is called only for pairs involving an already-selected hit, so
/// selection costs O(hits * limit) similarity computations instead of building
/// an O(hits^2) matrix.
fn mmr_select(
    hits: Vec<RetrievalHit>,
    mut similarity: impl FnMut(usize, usize) -> Result<f32, AiError>,
    lambda: f32,
    limit: usize,
) -> Result<Vec<RetrievalHit>, AiError> {
    let target = limit.min(hits.len());
    let max_score = hits
        .iter()
        .map(|hit| hit.score)
        .filter(|score| score.is_finite())
        .fold(0.0_f32, f32::max);
    let relevance: Vec<f32> = hits
        .iter()
        .map(|hit| {
            if max_score > 0.0 && hit.score.is_finite() {
                (hit.score / max_score).clamp(0.0, 1.0)
            } else {
                1.0
            }
        })
        .collect();
    let mut order = Vec::with_capacity(target);
    let mut used = vec![false; hits.len()];
    let mut max_similarity = vec![0.0_f32; hits.len()];
    for _ in 0..target {
        let mut choice = None;
        let mut choice_score = f32::NEG_INFINITY;
        for index in 0..hits.len() {
            if used[index] {
                continue;
            }
            let score = lambda * relevance[index] - (1.0 - lambda) * max_similarity[index];
            if choice.is_none() || score > choice_score {
                choice = Some(index);
                choice_score = score;
            }
        }
        let Some(index) = choice else {
            break;
        };
        used[index] = true;
        order.push(index);
        for other in 0..hits.len() {
            if !used[other] {
                let value = similarity(index, other)?;
                max_similarity[other] = max_similarity[other].max(value);
            }
        }
    }
    let mut slots: Vec<Option<RetrievalHit>> = hits.into_iter().map(Some).collect();
    Ok(order
        .into_iter()
        .filter_map(|index| slots[index].take())
        .collect())
}

fn hit_from_chunk(
    chunk: &Chunk,
    score: f32,
    lexical_score: Option<f32>,
    semantic_score: Option<f32>,
    lexical_rank: Option<usize>,
    semantic_rank: Option<usize>,
) -> RetrievalHit {
    RetrievalHit {
        id: chunk.id.clone(),
        source: chunk.source.clone(),
        start_line: chunk.start_line,
        end_line: chunk.end_line,
        text: chunk.text.clone(),
        score,
        lexical_score,
        semantic_score,
        lexical_rank,
        semantic_rank,
    }
}

fn validate_chunk(chunk: &Chunk) -> Result<(), AiError> {
    if chunk.id.trim().is_empty() || chunk.id.len() > MAX_SOURCE_BYTES + 128 {
        return Err(AiError::new(
            AI_E_INVALID_REQUEST,
            "chunk id must be non-empty and bounded",
        ));
    }
    if chunk.source.trim().is_empty() || chunk.source.len() > MAX_SOURCE_BYTES {
        return Err(AiError::new(
            AI_E_INVALID_REQUEST,
            format!("chunk source must be at most {MAX_SOURCE_BYTES} bytes"),
        ));
    }
    if chunk.source.chars().any(char::is_control) || chunk.id.chars().any(char::is_control) {
        return Err(AiError::new(
            AI_E_INVALID_REQUEST,
            "chunk id and source must not contain control characters",
        ));
    }
    if chunk.start_line == 0 || chunk.end_line < chunk.start_line {
        return Err(AiError::new(
            AI_E_INVALID_REQUEST,
            format!(
                "chunk `{}` has invalid line range {}-{}",
                chunk.id, chunk.start_line, chunk.end_line
            ),
        ));
    }
    if chunk.text.trim().is_empty() {
        return Err(AiError::new(
            AI_E_INVALID_REQUEST,
            format!("chunk `{}` is empty", chunk.id),
        ));
    }
    if chunk.text.len() > MAX_EMBEDDING_ITEM_BYTES {
        return Err(AiError::new(
            AI_E_INVALID_REQUEST,
            format!(
                "chunk `{}` is {} bytes; the embedding limit is {MAX_EMBEDDING_ITEM_BYTES}",
                chunk.id,
                chunk.text.len()
            ),
        ));
    }
    Ok(())
}

fn validate_chunk_set(chunks: &[Chunk]) -> Result<(), AiError> {
    if chunks.len() > MAX_CHUNKS {
        return Err(invalid(format!(
            "index has {} chunks; the limit is {MAX_CHUNKS}",
            chunks.len()
        )));
    }
    let mut ids: HashSet<&str> = HashSet::with_capacity(chunks.len());
    let mut total_bytes = 0usize;
    for chunk in chunks {
        validate_chunk(chunk)?;
        if !ids.insert(chunk.id.as_str()) {
            return Err(invalid(format!("duplicate chunk id `{}`", chunk.id)));
        }
        total_bytes = total_bytes.saturating_add(chunk.text.len());
        if total_bytes > MAX_TOTAL_CHUNK_BYTES {
            return Err(invalid(format!(
                "index text exceeds the {MAX_TOTAL_CHUNK_BYTES} byte limit"
            )));
        }
    }
    Ok(())
}

fn required_string(value: &Json, key: &str, limit: usize) -> Result<String, AiError> {
    let text = value
        .get(key)
        .and_then(Json::as_str)
        .ok_or_else(|| invalid(format!("index is missing string `{key}`")))?;
    if text.is_empty() || text.len() > limit || text.chars().any(char::is_control) {
        return Err(invalid(format!(
            "index field `{key}` must be non-empty, at most {limit} bytes, and free of control characters"
        )));
    }
    Ok(text.to_string())
}

fn required_text(value: &Json, key: &str, limit: usize) -> Result<String, AiError> {
    let text = value
        .get(key)
        .and_then(Json::as_str)
        .ok_or_else(|| invalid(format!("index is missing string `{key}`")))?;
    if text.trim().is_empty() || text.len() > limit || text.contains('\0') {
        return Err(invalid(format!(
            "index field `{key}` must be non-empty, at most {limit} bytes, and free of NUL bytes"
        )));
    }
    Ok(text.to_string())
}

fn validate_names(provider: &str, model: &str) -> Result<(), AiError> {
    for (label, value) in [("provider", provider), ("model", model)] {
        if value.trim().is_empty()
            || value.len() > MAX_MODEL_BYTES
            || value.chars().any(char::is_control)
        {
            return Err(AiError::new(
                AI_E_INVALID_REQUEST,
                format!(
                    "index {label} name must be non-empty, at most {MAX_MODEL_BYTES} bytes, and free of control characters"
                ),
            ));
        }
    }
    Ok(())
}

fn required_usize(value: &Json, key: &str) -> Result<usize, AiError> {
    let number = value
        .get(key)
        .and_then(Json::as_u64)
        .ok_or_else(|| invalid(format!("index is missing integer `{key}`")))?;
    usize::try_from(number).map_err(|_| invalid(format!("index field `{key}` is too large")))
}

fn invalid(message: impl Into<String>) -> AiError {
    AiError::new(AI_E_INVALID_REQUEST, message)
}

fn io_error(path: &Path, error: std::io::Error) -> AiError {
    AiError::new(
        AI_E_IO,
        format!("cannot access `{}`: {error}", path.display()),
    )
}

/// Embeds chunks in bounded batches through any provider.
pub fn embed_chunks(
    provider: &dyn Provider,
    model: &str,
    chunks: &[Chunk],
    dimensions: Option<usize>,
    budget: &mut Budget,
) -> Result<(Vec<Vector>, EmbeddingUsage), AiError> {
    if !provider.capabilities().embeddings {
        return Err(AiError::new(
            AI_E_CAPABILITY,
            format!("provider `{}` does not support embeddings", provider.id()),
        ));
    }
    if chunks.is_empty() {
        return Err(AiError::new(
            AI_E_INVALID_REQUEST,
            "at least one chunk is required",
        ));
    }
    let mut vectors = Vec::with_capacity(chunks.len());
    let mut usage = EmbeddingUsage::default();
    let mut batch: Vec<&Chunk> = Vec::new();
    let mut batch_bytes = 0usize;

    let mut flush = |batch: &mut Vec<&Chunk>,
                     batch_bytes: &mut usize,
                     vectors: &mut Vec<Vector>,
                     usage: &mut EmbeddingUsage|
     -> Result<(), AiError> {
        if batch.is_empty() {
            return Ok(());
        }
        let request = EmbeddingRequest {
            model: model.to_string(),
            input: batch.iter().map(|chunk| chunk.text.clone()).collect(),
            dimensions,
            timeout_ms: None,
        };
        let response = provider.embed(&request, budget)?;
        if response.vectors.len() != batch.len() {
            return Err(AiError::new(
                AI_E_INVALID_REQUEST,
                format!(
                    "provider `{}` returned {} vectors for {} inputs",
                    provider.id(),
                    response.vectors.len(),
                    batch.len()
                ),
            ));
        }
        vectors.extend(response.vectors);
        usage.prompt_tokens = usage
            .prompt_tokens
            .saturating_add(response.usage.prompt_tokens);
        usage.total_tokens = usage
            .total_tokens
            .saturating_add(response.usage.total_tokens);
        batch.clear();
        *batch_bytes = 0;
        Ok(())
    };

    for chunk in chunks {
        let bytes = chunk.text.len();
        if !batch.is_empty()
            && (batch.len() >= MAX_EMBED_BATCH_INPUTS
                || batch_bytes.saturating_add(bytes) > MAX_EMBED_BATCH_BYTES)
        {
            flush(&mut batch, &mut batch_bytes, &mut vectors, &mut usage)?;
        }
        if bytes > MAX_EMBEDDING_ITEM_BYTES {
            return Err(AiError::new(
                AI_E_INVALID_REQUEST,
                format!(
                    "chunk `{}` is {bytes} bytes; the per-input limit is {MAX_EMBEDDING_ITEM_BYTES}",
                    chunk.id
                ),
            ));
        }
        batch_bytes = batch_bytes.saturating_add(bytes);
        batch.push(chunk);
    }
    flush(&mut batch, &mut batch_bytes, &mut vectors, &mut usage)?;
    if vectors.len() != chunks.len() {
        return Err(AiError::new(
            AI_E_INVALID_REQUEST,
            "embedding provider returned an unexpected vector count",
        ));
    }
    if let Some(dimensions) = dimensions {
        for vector in &vectors {
            if vector.len() != dimensions {
                return Err(AiError::new(
                    AI_E_INVALID_REQUEST,
                    format!(
                        "embedding provider returned {} dimensions; expected {dimensions}",
                        vector.len()
                    ),
                ));
            }
        }
    }
    Ok((vectors, usage))
}

/// Embeds one query string.
pub fn embed_query(
    provider: &dyn Provider,
    model: &str,
    query: &str,
    dimensions: Option<usize>,
    budget: &mut Budget,
) -> Result<Vector, AiError> {
    let request = EmbeddingRequest {
        model: model.to_string(),
        input: vec![query.to_string()],
        dimensions,
        timeout_ms: None,
    };
    let response = provider.embed(&request, budget)?;
    let vector = response.vectors.into_iter().next().ok_or_else(|| {
        AiError::new(
            AI_E_INVALID_REQUEST,
            "embedding provider returned no query vector",
        )
    })?;
    if let Some(dimensions) = dimensions
        && vector.len() != dimensions
    {
        return Err(AiError::new(
            AI_E_INVALID_REQUEST,
            format!(
                "query vector has {} dimensions; expected {dimensions}",
                vector.len()
            ),
        ));
    }
    Ok(vector)
}

#[derive(Clone, Debug, PartialEq)]
pub struct EvalQuery {
    pub query: String,
    /// Exact chunk ids or source paths. A hit matches when either is equal.
    pub relevant: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EvalQueryResult {
    pub query: String,
    pub recall_at_k: f32,
    pub precision_at_k: f32,
    pub reciprocal_rank: f32,
    pub ndcg_at_k: f32,
    pub retrieved: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EvalReport {
    pub mode: SearchMode,
    pub k: usize,
    pub queries: usize,
    pub recall_at_k: f32,
    pub precision_at_k: f32,
    pub mrr: f32,
    pub ndcg_at_k: f32,
    pub per_query: Vec<EvalQueryResult>,
}

impl EvalReport {
    pub fn to_json(&self) -> Json {
        Json::object([
            ("mode", Json::from(self.mode.as_str())),
            ("k", Json::from(self.k as u64)),
            ("queries", Json::from(self.queries as u64)),
            ("recall_at_k", Json::from(f64::from(self.recall_at_k))),
            ("precision_at_k", Json::from(f64::from(self.precision_at_k))),
            ("mrr", Json::from(f64::from(self.mrr))),
            ("ndcg_at_k", Json::from(f64::from(self.ndcg_at_k))),
            (
                "per_query",
                Json::Array(
                    self.per_query
                        .iter()
                        .map(|result| {
                            Json::object([
                                ("query", Json::from(result.query.clone())),
                                ("recall_at_k", Json::from(f64::from(result.recall_at_k))),
                                (
                                    "precision_at_k",
                                    Json::from(f64::from(result.precision_at_k)),
                                ),
                                (
                                    "reciprocal_rank",
                                    Json::from(f64::from(result.reciprocal_rank)),
                                ),
                                ("ndcg_at_k", Json::from(f64::from(result.ndcg_at_k))),
                                (
                                    "retrieved",
                                    Json::Array(
                                        result.retrieved.iter().cloned().map(Json::from).collect(),
                                    ),
                                ),
                            ])
                        })
                        .collect(),
                ),
            ),
        ])
    }
}

/// Binary NDCG@k over relevance labels.
///
/// Each label contributes at most one gain, at the rank where it first matches.
/// `matched_ranks` are one-based. A source-path label that matches several
/// chunks is therefore credited once, so NDCG stays in `[0, 1]` and agrees with
/// label-based recall.
fn binary_ndcg_at_k(matched_ranks: &[usize], relevant: usize, k: usize) -> f32 {
    let dcg: f32 = matched_ranks
        .iter()
        .filter(|rank| **rank <= k)
        .map(|rank| 1.0 / ((*rank + 1) as f32).log2())
        .sum();
    let ideal: f32 = (1..=relevant.min(k))
        .map(|rank| 1.0 / ((rank + 1) as f32).log2())
        .sum();
    if ideal > 0.0 {
        (dcg / ideal).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Evaluates retrieval against exact-id or source-path relevance labels.
///
/// Reports recall@k, precision@k, MRR, and binary NDCG@k. Each label is counted
/// once for recall and NDCG, so a source-path label that matches several chunks
/// cannot push those metrics above `1`. `encoder` is only called for semantic or
/// hybrid modes. Lexical evaluation stays fully offline even when an index has
/// vectors.
pub fn evaluate(
    index: &RagIndex,
    queries: &[EvalQuery],
    mode: SearchMode,
    k: usize,
    encoder: &mut dyn FnMut(&str) -> Result<Vector, AiError>,
) -> Result<EvalReport, AiError> {
    if queries.is_empty() || queries.len() > MAX_EVAL_QUERIES {
        return Err(AiError::new(
            AI_E_INVALID_REQUEST,
            format!("evaluation requires between 1 and {MAX_EVAL_QUERIES} queries"),
        ));
    }
    if !(1..=MAX_TOP_K).contains(&k) {
        return Err(AiError::new(
            AI_E_INVALID_REQUEST,
            format!("top-k must be between 1 and {MAX_TOP_K}"),
        ));
    }
    let mut results = Vec::with_capacity(queries.len());
    let mut recall_total = 0.0_f32;
    let mut precision_total = 0.0_f32;
    let mut reciprocal_total = 0.0_f32;
    let mut ndcg_total = 0.0_f32;
    for query in queries {
        if query.query.trim().is_empty() || query.query.len() > MAX_QUERY_BYTES {
            return Err(AiError::new(
                AI_E_INVALID_REQUEST,
                "evaluation query must be non-empty and bounded",
            ));
        }
        if query.relevant.is_empty() || query.relevant.len() > MAX_RELEVANT_PER_QUERY {
            return Err(AiError::new(
                AI_E_INVALID_REQUEST,
                format!(
                    "each evaluation query needs between 1 and {MAX_RELEVANT_PER_QUERY} relevant ids"
                ),
            ));
        }
        let vector = if mode == SearchMode::Lexical {
            None
        } else {
            Some(encoder(&query.query)?)
        };
        let hits = index.search(&query.query, vector.as_ref(), mode, k)?;
        let retrieved: Vec<String> = hits.iter().map(|hit| hit.id.clone()).collect();
        let mut matched_labels = vec![false; query.relevant.len()];
        let mut relevant_hits = 0usize;
        let mut first_rank = None;
        let mut matched_ranks = Vec::new();
        for (rank, hit) in hits.iter().enumerate() {
            let mut matched_any = false;
            let mut newly_matched = false;
            for (label_index, relevant) in query.relevant.iter().enumerate() {
                if relevant == &hit.id || relevant == &hit.source {
                    matched_any = true;
                    if !matched_labels[label_index] {
                        matched_labels[label_index] = true;
                        newly_matched = true;
                    }
                }
            }
            if matched_any {
                relevant_hits += 1;
                if first_rank.is_none() {
                    first_rank = Some(rank + 1);
                }
            }
            if newly_matched {
                matched_ranks.push(rank + 1);
            }
        }
        let matched = matched_labels.iter().filter(|matched| **matched).count();
        let recall = matched as f32 / query.relevant.len() as f32;
        let precision = relevant_hits as f32 / k as f32;
        let reciprocal = first_rank.map_or(0.0, |rank| 1.0 / rank as f32);
        let ndcg = binary_ndcg_at_k(&matched_ranks, query.relevant.len(), k);
        recall_total += recall;
        precision_total += precision;
        reciprocal_total += reciprocal;
        ndcg_total += ndcg;
        results.push(EvalQueryResult {
            query: query.query.clone(),
            recall_at_k: recall,
            precision_at_k: precision,
            reciprocal_rank: reciprocal,
            ndcg_at_k: ndcg,
            retrieved,
        });
    }
    let count = results.len() as f32;
    Ok(EvalReport {
        mode,
        k,
        queries: results.len(),
        recall_at_k: recall_total / count,
        precision_at_k: precision_total / count,
        mrr: reciprocal_total / count,
        ndcg_at_k: ndcg_total / count,
        per_query: results,
    })
}

/// Parses an evaluation fixture:
///
/// ```json
/// {"queries":[{"query":"...","relevant":["path.md","chunk-id"]}]}
/// ```
pub fn parse_eval_queries(value: &Json) -> Result<Vec<EvalQuery>, AiError> {
    let entries = match value.get("queries").and_then(Json::as_array) {
        Some(entries) => entries,
        None => value
            .as_array()
            .ok_or_else(|| invalid("evaluation fixture must contain `queries` or be an array"))?,
    };
    if entries.is_empty() || entries.len() > MAX_EVAL_QUERIES {
        return Err(invalid(format!(
            "evaluation fixture must contain between 1 and {MAX_EVAL_QUERIES} queries"
        )));
    }
    let mut queries = Vec::with_capacity(entries.len());
    for entry in entries {
        let query = entry
            .get("query")
            .and_then(Json::as_str)
            .ok_or_else(|| invalid("evaluation query is missing string `query`"))?;
        if query.trim().is_empty() || query.len() > MAX_QUERY_BYTES {
            return Err(invalid("evaluation query is empty or too long"));
        }
        let relevant = entry
            .get("relevant")
            .and_then(Json::as_array)
            .ok_or_else(|| invalid("evaluation query is missing array `relevant`"))?;
        if relevant.is_empty() || relevant.len() > MAX_RELEVANT_PER_QUERY {
            return Err(invalid(format!(
                "evaluation `relevant` must contain 1-{MAX_RELEVANT_PER_QUERY} entries"
            )));
        }
        let mut labels = Vec::with_capacity(relevant.len());
        for label in relevant {
            let label = label
                .as_str()
                .ok_or_else(|| invalid("evaluation relevance labels must be strings"))?;
            if label.is_empty() || label.len() > MAX_SOURCE_BYTES + 128 {
                return Err(invalid("evaluation relevance label is empty or too long"));
            }
            labels.push(label.to_string());
        }
        queries.push(EvalQuery {
            query: query.to_string(),
            relevant: labels,
        });
    }
    Ok(queries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::{Budget, HashEmbeddingProvider};

    fn sample_chunks() -> Vec<Chunk> {
        vec![
            Chunk {
                id: "a.md#L1-L2#a".into(),
                source: "a.md".into(),
                start_line: 1,
                end_line: 2,
                text: "Rust enforces memory safety without a garbage collector.".into(),
            },
            Chunk {
                id: "b.md#L1-L2#b".into(),
                source: "b.md".into(),
                start_line: 1,
                end_line: 2,
                text: "Python is popular for data science and automation.".into(),
            },
            Chunk {
                id: "c.md#L1-L2#c".into(),
                source: "c.md".into(),
                start_line: 1,
                end_line: 2,
                text: "WebAssembly runs in browsers and edge runtimes.".into(),
            },
        ]
    }

    fn vector_index() -> RagIndex {
        let provider = HashEmbeddingProvider::new(32).unwrap();
        let mut budget = Budget::default();
        let chunks = sample_chunks();
        let (vectors, _) = embed_chunks(
            &provider,
            "hash-embedding-32",
            &chunks,
            Some(32),
            &mut budget,
        )
        .unwrap();
        RagIndex::new("hash", "hash-embedding-32", 32, chunks, vectors).unwrap()
    }

    #[test]
    fn chunking_tracks_lines_and_has_stable_ids() {
        let text = "first line of the document\nsecond line of the document\nthird line of the document\nfourth line of the document\n";
        let options = ChunkOptions::new(64, 16).unwrap();
        let chunks = chunk_document("doc.txt", text, &options).unwrap();
        assert!(chunks.len() >= 2);
        assert_eq!(chunks[0].start_line, 1);
        assert!(chunks[0].end_line < 4);
        for chunk in &chunks {
            assert_eq!(
                chunk.id,
                stable_chunk_id(&chunk.source, chunk.start_line, chunk.end_line, &chunk.text)
            );
            assert!(chunk.text.chars().count() <= options.max_chars);
        }
        let again = chunk_document("doc.txt", text, &options).unwrap();
        assert_eq!(chunks, again);
    }

    #[test]
    fn chunking_keeps_overlap_within_the_character_limit() {
        // Two short lines fill the first chunk, then the overlap tail is added
        // to a long line. The overlapped chunk must still respect max_chars.
        let text = format!("{}\n{}\n{}", "a".repeat(30), "b".repeat(30), "c".repeat(40));
        let options = ChunkOptions::new(64, 32).unwrap();
        let chunks = chunk_document("doc.txt", &text, &options).unwrap();
        assert!(chunks.len() >= 2);
        for chunk in &chunks {
            assert!(
                chunk.text.chars().count() <= options.max_chars,
                "chunk has {} characters, limit is {}",
                chunk.text.chars().count(),
                options.max_chars
            );
        }
    }

    #[test]
    fn chunking_splits_pathological_lines_without_loss() {
        let text = "x".repeat(300);
        let options = ChunkOptions::new(64, 0).unwrap();
        let chunks = chunk_document("long.txt", &text, &options).unwrap();
        assert!(chunks.len() > 1);
        assert_eq!(
            chunks.iter().map(|chunk| chunk.text.len()).sum::<usize>(),
            300
        );
        assert!(chunks.iter().all(|chunk| chunk.start_line == 1));
    }

    #[test]
    fn chunking_rejects_invalid_limits() {
        assert!(ChunkOptions::new(10, 1).is_err());
        assert!(ChunkOptions::new(64, 64).is_err());
        assert!(chunk_document("", "text", &ChunkOptions::default()).is_err());
    }

    #[test]
    fn ingestion_skips_hidden_files_and_honors_extensions() {
        let directory = std::env::temp_dir().join(format!(
            "vantyx-rag-ingest-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(directory.join("sub")).unwrap();
        fs::write(directory.join("a.md"), "# A\n").unwrap();
        fs::write(directory.join("sub/b.txt"), "B\n").unwrap();
        fs::write(directory.join(".secret"), "do not index\n").unwrap();
        fs::write(directory.join("image.png"), "not really an image\n").unwrap();
        let documents = collect_documents(&directory, &IngestOptions::default()).unwrap();
        assert_eq!(documents.len(), 2);
        assert_eq!(documents[0].source, "a.md");
        assert_eq!(documents[1].source, "sub/b.txt");
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn ingestion_enforces_per_file_and_corpus_byte_limits() {
        let directory = std::env::temp_dir().join(format!(
            "vantyx-rag-limits-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("a.txt"), "12345").unwrap();
        fs::write(directory.join("b.txt"), "67890").unwrap();

        let mut options = IngestOptions {
            extensions: vec!["txt".into()],
            max_file_bytes: 4,
            ..IngestOptions::default()
        };
        let error = collect_documents(&directory, &options).unwrap_err();
        assert!(
            error.message.contains("per-file limit"),
            "{}",
            error.message
        );

        options.max_file_bytes = 8;
        options.max_total_bytes = 6;
        let error = collect_documents(&directory, &options).unwrap_err();
        assert!(error.message.contains("source limit"), "{}", error.message);

        options.max_total_bytes = 10;
        let documents = collect_documents(&directory, &options).unwrap();
        assert_eq!(documents.len(), 2);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn lexical_search_returns_line_citations() {
        let index = RagIndex::lexical("hash", "lexical", sample_chunks()).unwrap();
        let hits = index
            .search("memory safety", None, SearchMode::Lexical, 2)
            .unwrap();
        assert_eq!(hits[0].source, "a.md");
        assert_eq!(hits[0].start_line, 1);
        assert!(hits[0].text.contains("memory safety"));
        assert!(hits[0].lexical_score.is_some());
        assert!(hits[0].semantic_score.is_none());
    }

    fn retrieval_hit(id: &str, score: f32, text: &str) -> RetrievalHit {
        RetrievalHit {
            id: id.into(),
            source: format!("{id}.md"),
            start_line: 1,
            end_line: 1,
            text: text.into(),
            score,
            lexical_score: Some(score),
            semantic_score: None,
            lexical_rank: None,
            semantic_rank: None,
        }
    }

    #[test]
    fn deduplication_keeps_the_first_copy_and_jaccard_is_bounded() {
        let hits = vec![
            retrieval_hit("a", 2.0, "same text\n"),
            retrieval_hit("b", 1.0, "same text"),
            retrieval_hit("c", 0.5, "different text"),
        ];
        let unique = deduplicate_hits(hits);
        assert_eq!(unique.len(), 2);
        assert_eq!(unique[0].id, "a");
        assert_eq!(unique[1].id, "c");

        let left: HashSet<String> = ["rust", "memory"]
            .iter()
            .map(|term| (*term).into())
            .collect();
        let right: HashSet<String> = ["rust", "safety"]
            .iter()
            .map(|term| (*term).into())
            .collect();
        assert_eq!(jaccard_similarity(&left, &left), 1.0);
        assert_eq!(jaccard_similarity(&left, &right), 1.0 / 3.0);
        assert_eq!(jaccard_similarity(&left, &HashSet::new()), 0.0);
    }

    #[test]
    fn deduplicated_search_keeps_the_best_copy_and_fills_top_k() {
        let duplicate = "Rust memory safety";
        let chunks = vec![
            chunk("a.md", 1, 1, duplicate),
            chunk("b.md", 1, 1, duplicate),
            chunk(
                "c.md",
                1,
                1,
                "Rust memory safety depends on ownership, borrowing rules, and a long \
                 explanation of how references work in practice.",
            ),
            chunk("d.md", 1, 1, "Python is popular for data science."),
        ];
        let index = RagIndex::lexical("lexical", "none", chunks).unwrap();

        let baseline = index
            .search("rust memory safety", None, SearchMode::Lexical, 2)
            .unwrap();
        assert_eq!(baseline.len(), 2);
        assert_eq!(baseline[0].text.trim(), baseline[1].text.trim());

        let deduped = index
            .search_dedup("rust memory safety", None, SearchMode::Lexical, 2)
            .unwrap();
        assert_eq!(deduped.len(), 2);
        let texts: HashSet<&str> = deduped.iter().map(|hit| hit.text.trim()).collect();
        assert_eq!(texts.len(), 2);
        assert_eq!(deduped[0], baseline[0]);
        assert!(deduped.iter().any(|hit| hit.source == "c.md"));

        let filtered = index
            .search_with_filter_dedup(
                "rust memory safety",
                None,
                SearchMode::Lexical,
                2,
                &SearchFilter {
                    exclude_source_prefix: Some("a.md".into()),
                    ..SearchFilter::default()
                },
            )
            .unwrap();
        assert_eq!(filtered.len(), 2);
        assert!(filtered.iter().all(|hit| hit.source != "a.md"));
        let texts: HashSet<&str> = filtered.iter().map(|hit| hit.text.trim()).collect();
        assert_eq!(texts.len(), filtered.len());

        let single = index
            .search_dedup("rust memory safety", None, SearchMode::Lexical, 1)
            .unwrap();
        assert_eq!(single.len(), 1);
        assert_eq!(single[0], baseline[0]);
    }

    #[test]
    fn duplicate_heavy_pool_cannot_starve_dedup_or_diversity() {
        // More duplicate copies than the old 20-hit candidate pool. The
        // unique chunks rank below them, so a fixed pool would suppress the
        // duplicates and return fewer than the requested limit.
        let mut chunks = Vec::new();
        let mut vectors = Vec::new();
        let unit = |cosine: f32| {
            let sine = (1.0 - cosine * cosine).sqrt();
            Vector::new(vec![cosine, sine]).unwrap()
        };
        for index in 0..30 {
            let id = format!("dup{index:02}");
            chunks.push(Chunk {
                id: format!("{id}.md#L1-L1#{id}"),
                source: format!("{id}.md"),
                start_line: 1,
                end_line: 1,
                text: "duplicate retrieval text".to_string(),
            });
            vectors.push(unit(1.0));
        }
        for (index, cosine) in [0.9, 0.8, 0.7].into_iter().enumerate() {
            let id = format!("unique{index}");
            chunks.push(Chunk {
                id: format!("{id}.md#L1-L1#{id}"),
                source: format!("{id}.md"),
                start_line: 1,
                end_line: 1,
                text: format!("unique retrieval text {index}"),
            });
            vectors.push(unit(cosine));
        }
        let index = RagIndex::new("test", "test-embedding", 2, chunks, vectors).unwrap();
        let query = Vector::new(vec![1.0, 0.0]).unwrap();

        let deduped = index
            .search_dedup("retrieval", Some(&query), SearchMode::Semantic, 3)
            .unwrap();
        assert_eq!(deduped.len(), 3);
        let texts: HashSet<&str> = deduped.iter().map(|hit| hit.text.trim()).collect();
        assert_eq!(texts.len(), 3);
        assert!(
            deduped
                .iter()
                .any(|hit| hit.text == "duplicate retrieval text")
        );

        let diverse = index
            .search_with_source_diverse(
                "retrieval",
                Some(&query),
                SearchMode::Semantic,
                3,
                None,
                0.7,
            )
            .unwrap();
        assert_eq!(diverse.len(), 3);
        let texts: HashSet<&str> = diverse.iter().map(|hit| hit.text.trim()).collect();
        assert_eq!(texts.len(), 3);
    }

    #[test]
    fn mmr_balances_relevance_and_diversity_deterministically() {
        let hits = vec![
            retrieval_hit("a", 1.0, "rust memory safety"),
            retrieval_hit("b", 0.95, "rust memory safety"),
            retrieval_hit("c", 0.6, "webassembly browsers"),
        ];
        let similarities = [[0.0, 0.9, 0.1], [0.9, 0.0, 0.1], [0.1, 0.1, 0.0]];
        let selected = mmr_select(
            hits.clone(),
            |left, right| Ok(similarities[left][right]),
            0.6,
            3,
        )
        .unwrap();
        let ids: Vec<&str> = selected.iter().map(|hit| hit.id.as_str()).collect();
        assert_eq!(ids, vec!["a", "c", "b"]);

        let relevance_only =
            mmr_select(hits, |left, right| Ok(similarities[left][right]), 1.0, 3).unwrap();
        let ids: Vec<&str> = relevance_only.iter().map(|hit| hit.id.as_str()).collect();
        assert_eq!(ids, vec!["a", "b", "c"]);
    }

    #[test]
    fn mmr_computes_similarity_only_for_selected_pairs() {
        let hits: Vec<RetrievalHit> = (0..1_000)
            .map(|index| {
                retrieval_hit(
                    &format!("h{index}"),
                    1.0 - index as f32 / 2_000.0,
                    "shared retrieval text",
                )
            })
            .collect();
        let calls = std::cell::Cell::new(0_usize);
        let selected = mmr_select(
            hits,
            |left, right| {
                calls.set(calls.get() + 1);
                Ok(if left == right { 0.0 } else { 0.5 })
            },
            0.5,
            3,
        )
        .unwrap();
        assert_eq!(selected.len(), 3);
        // Three selections compare against at most the 999 remaining hits.
        assert!(
            calls.get() <= 3 * 999,
            "{} similarity computations",
            calls.get()
        );
    }

    #[test]
    fn diverse_search_deduplicates_and_rejects_invalid_lambda() {
        let duplicate = "Rust enforces memory safety without a garbage collector.";
        let chunks = vec![
            chunk("a.md", 1, 1, duplicate),
            chunk("b.md", 1, 1, duplicate),
            chunk(
                "c.md",
                1,
                1,
                "Rust memory safety depends on ownership and borrowing rules.",
            ),
            chunk(
                "d.md",
                1,
                1,
                "Python is popular for data science and automation.",
            ),
        ];
        let index = RagIndex::lexical("lexical", "none", chunks).unwrap();
        let first = index
            .search_with_source_diverse(
                "rust memory safety",
                None,
                SearchMode::Lexical,
                3,
                None,
                DEFAULT_MMR_LAMBDA,
            )
            .unwrap();
        let second = index
            .search_with_source_diverse(
                "rust memory safety",
                None,
                SearchMode::Lexical,
                3,
                None,
                DEFAULT_MMR_LAMBDA,
            )
            .unwrap();
        assert_eq!(first, second);
        assert!(first.len() >= 2);
        let texts: HashSet<&str> = first.iter().map(|hit| hit.text.trim()).collect();
        assert_eq!(texts.len(), first.len());
        assert!(!first.iter().any(|hit| hit.source == "b.md"));

        assert!(
            index
                .search_with_source_diverse("memory", None, SearchMode::Lexical, 2, None, 1.1)
                .is_err()
        );
        assert!(
            index
                .search_with_source_diverse("memory", None, SearchMode::Lexical, 2, None, f32::NAN)
                .is_err()
        );
    }

    #[test]
    fn source_prefix_filters_lexical_and_hybrid_results() {
        let index = vector_index();
        let lexical = index
            .search_with_source("memory safety", None, SearchMode::Lexical, 10, Some("a."))
            .unwrap();
        assert!(!lexical.is_empty());
        assert!(lexical.iter().all(|hit| hit.source.starts_with("a.")));

        let provider = HashEmbeddingProvider::new(32).unwrap();
        let mut budget = Budget::default();
        let query = embed_query(
            &provider,
            "hash-embedding-32",
            "memory safety",
            Some(32),
            &mut budget,
        )
        .unwrap();
        let hybrid = index
            .search_with_source(
                "memory safety",
                Some(&query),
                SearchMode::Hybrid,
                10,
                Some("b.md"),
            )
            .unwrap();
        assert_eq!(hybrid.len(), 1);
        assert_eq!(hybrid[0].source, "b.md");

        let none = index
            .search_with_source(
                "memory safety",
                None,
                SearchMode::Lexical,
                10,
                Some("missing/"),
            )
            .unwrap();
        assert!(none.is_empty());
        assert!(
            index
                .search_with_source("x", None, SearchMode::Lexical, 1, Some(""))
                .is_err()
        );
    }

    #[test]
    fn structured_filters_select_by_extension_and_exclusion() {
        fn chunk(source: &str, text: &str) -> Chunk {
            Chunk {
                id: stable_chunk_id(source, 1, 1, text),
                source: source.into(),
                start_line: 1,
                end_line: 1,
                text: text.into(),
            }
        }
        let index = RagIndex::lexical(
            "hash",
            "lexical",
            vec![
                chunk("docs/a.md", "memory safety in rust"),
                chunk("docs/b.txt", "memory safety in python"),
                chunk("vendor/c.md", "memory safety in vendor code"),
                chunk("src/d.rs", "memory safety in systems code"),
                chunk("docs/e.MD", "memory safety in uppercase extension"),
            ],
        )
        .unwrap();

        let markdown = index
            .search_with_filter(
                "memory safety",
                None,
                SearchMode::Lexical,
                10,
                &SearchFilter {
                    extensions: vec!["MD".into()],
                    ..SearchFilter::default()
                },
            )
            .unwrap();
        assert!(!markdown.is_empty());
        assert!(
            markdown
                .iter()
                .all(|hit| hit.source.to_ascii_lowercase().ends_with(".md"))
        );
        assert!(markdown.iter().any(|hit| hit.source == "docs/e.MD"));

        let filtered = index
            .search_with_filter(
                "memory safety",
                None,
                SearchMode::Lexical,
                10,
                &SearchFilter {
                    extensions: vec![".md".into()],
                    exclude_source_prefix: Some("vendor/".into()),
                    ..SearchFilter::default()
                },
            )
            .unwrap();
        let sources: Vec<&str> = filtered.iter().map(|hit| hit.source.as_str()).collect();
        assert!(sources.contains(&"docs/a.md"));
        assert!(sources.contains(&"docs/e.MD"));
        assert!(!sources.contains(&"vendor/c.md"));
        assert!(!sources.contains(&"docs/b.txt"));

        let docs = index
            .search_with_filter(
                "memory safety",
                None,
                SearchMode::Lexical,
                10,
                &SearchFilter {
                    source_prefix: Some("docs/".into()),
                    ..SearchFilter::default()
                },
            )
            .unwrap();
        assert!(!docs.is_empty());
        assert!(docs.iter().all(|hit| hit.source.starts_with("docs/")));

        let none = index
            .search_with_filter(
                "memory safety",
                None,
                SearchMode::Lexical,
                10,
                &SearchFilter {
                    extensions: vec!["json".into()],
                    ..SearchFilter::default()
                },
            )
            .unwrap();
        assert!(none.is_empty());
    }

    #[test]
    fn filters_rank_the_whole_index_before_truncation() {
        fn chunk(source: &str, text: &str) -> Chunk {
            Chunk {
                id: stable_chunk_id(source, 1, 1, text),
                source: source.into(),
                start_line: 1,
                end_line: 1,
                text: text.into(),
            }
        }
        let index = RagIndex::lexical(
            "hash",
            "lexical",
            vec![
                chunk("vendor/top.md", "memory safety memory safety memory safety"),
                chunk("docs/keep.md", "memory safety"),
            ],
        )
        .unwrap();
        let hits = index
            .search_with_filter(
                "memory safety",
                None,
                SearchMode::Lexical,
                1,
                &SearchFilter {
                    exclude_source_prefix: Some("vendor/".into()),
                    ..SearchFilter::default()
                },
            )
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].source, "docs/keep.md");
    }

    #[test]
    fn search_filters_reject_invalid_values() {
        let index = RagIndex::lexical("hash", "lexical", sample_chunks()).unwrap();
        let invalid = |filter: SearchFilter| {
            index
                .search_with_filter("memory", None, SearchMode::Lexical, 1, &filter)
                .is_err()
        };
        assert!(invalid(SearchFilter {
            source_prefix: Some(String::new()),
            ..SearchFilter::default()
        }));
        assert!(invalid(SearchFilter {
            source_prefix: Some("x".repeat(MAX_SOURCE_BYTES + 1)),
            ..SearchFilter::default()
        }));
        assert!(invalid(SearchFilter {
            source_prefix: Some("bad\u{0}prefix".into()),
            ..SearchFilter::default()
        }));
        assert!(invalid(SearchFilter {
            exclude_source_prefix: Some(String::new()),
            ..SearchFilter::default()
        }));
        assert!(invalid(SearchFilter {
            extensions: vec![String::new()],
            ..SearchFilter::default()
        }));
        assert!(invalid(SearchFilter {
            extensions: vec!["m d".into()],
            ..SearchFilter::default()
        }));
        assert!(invalid(SearchFilter {
            extensions: vec!["x".repeat(MAX_FILTER_EXTENSION_BYTES + 1)],
            ..SearchFilter::default()
        }));
        assert!(invalid(SearchFilter {
            extensions: (0..=MAX_FILTER_EXTENSIONS)
                .map(|value| format!("e{value}"))
                .collect(),
            ..SearchFilter::default()
        }));
    }

    #[test]
    fn filtered_diverse_search_keeps_filters_and_reranking() {
        let index = vector_index();
        let filter = SearchFilter {
            source_prefix: Some("c.md".into()),
            ..SearchFilter::default()
        };
        let hits = index
            .search_with_filter_diverse(
                "WebAssembly browsers",
                None,
                SearchMode::Lexical,
                3,
                &filter,
                DEFAULT_MMR_LAMBDA,
            )
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].source, "c.md");
    }

    #[test]
    fn semantic_and_hybrid_search_require_vectors() {
        let lexical = RagIndex::lexical("hash", "lexical", sample_chunks()).unwrap();
        assert!(matches!(
            lexical.search("memory", None, SearchMode::Semantic, 1),
            Err(error) if error.code == AI_E_CAPABILITY
        ));
        let index = vector_index();
        let provider = HashEmbeddingProvider::new(32).unwrap();
        let mut budget = Budget::default();
        let query = embed_query(
            &provider,
            "hash-embedding-32",
            "memory safety",
            Some(32),
            &mut budget,
        )
        .unwrap();
        let semantic = index
            .search("memory safety", Some(&query), SearchMode::Semantic, 3)
            .unwrap();
        assert_eq!(semantic.len(), 3);
        assert!(semantic[0].semantic_score.unwrap() >= semantic[1].semantic_score.unwrap());
        let hybrid = index
            .search("memory safety", Some(&query), SearchMode::Hybrid, 3)
            .unwrap();
        assert!(hybrid.iter().all(|hit| hit.score > 0.0));
        assert!(hybrid.iter().any(|hit| hit.lexical_rank.is_some()));
        assert!(hybrid.iter().any(|hit| hit.semantic_rank.is_some()));
    }

    #[test]
    fn hybrid_fusion_sees_ranks_past_the_per_mode_cutoff() {
        // `x` is 21st in both lexical and semantic order, so a `limit * 4`
        // per-mode cutoff dropped it from both lists before fusion. Its two
        // reciprocal-rank contributions still beat every single-list result.
        let mut chunks = Vec::new();
        let mut vectors = Vec::new();
        let unit = |cosine: f32| {
            let sine = (1.0 - cosine * cosine).sqrt();
            Vector::new(vec![cosine, sine]).unwrap()
        };
        let mut push = |id: &str, text: String, cosine: f32| {
            chunks.push(Chunk {
                id: format!("{id}.md#L1-L1#{id}"),
                source: format!("{id}.md"),
                start_line: 1,
                end_line: 1,
                text,
            });
            vectors.push(unit(cosine));
        };
        // Best lexical match; its semantic rank is last, so its second
        // reciprocal-rank contribution stays small.
        push("y", "alpha ".repeat(30), -1.0);
        // Lexical ranks 2..20. Their semantic rank is near the end, after the
        // filler documents.
        for index in 0..19 {
            push(&format!("l{index:02}"), "alpha ".repeat(11 + index), -1.0);
        }
        // Semantic ranks 1..20, absent from the lexical ranking.
        for index in 0..20 {
            push(
                &format!("s{index:02}"),
                "beta".to_string(),
                0.99 - 0.01 * index as f32,
            );
        }
        // Push the lexical-only documents to the bottom of the semantic list.
        for index in 0..60 {
            push(&format!("f{index:02}"), "gamma".to_string(), -0.5);
        }
        // Rank 21 in both lists.
        push("x", "alpha beta".to_string(), 0.6);

        let index = RagIndex::new("test", "test-embedding", 2, chunks, vectors).unwrap();
        let query = Vector::new(vec![1.0, 0.0]).unwrap();
        let lexical = index
            .search("alpha", None, SearchMode::Lexical, 21)
            .unwrap();
        assert_eq!(lexical[20].id, "x.md#L1-L1#x");
        let semantic = index
            .search("alpha", Some(&query), SearchMode::Semantic, 21)
            .unwrap();
        assert_eq!(semantic[20].id, "x.md#L1-L1#x");

        let hybrid = index
            .search("alpha", Some(&query), SearchMode::Hybrid, 1)
            .unwrap();
        assert_eq!(hybrid.len(), 1);
        assert_eq!(hybrid[0].id, "x.md#L1-L1#x");
    }

    #[test]
    fn persisted_index_round_trips_and_rebuilds_lexical_state() {
        let index = vector_index();
        let directory = std::env::temp_dir().join(format!(
            "vantyx-rag-save-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("index.json");
        index.save(&path).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let loaded = RagIndex::load(&path).unwrap();
        assert_eq!(loaded.len(), index.len());
        assert_eq!(loaded.dimensions(), 32);
        assert_eq!(loaded.provider(), "hash");
        assert!(loaded.has_vectors());
        let hits = loaded
            .search("memory safety", None, SearchMode::Lexical, 2)
            .unwrap();
        assert_eq!(hits[0].source, "a.md");
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn loader_rejects_malformed_or_mixed_indexes() {
        let mut value = vector_index().to_json();
        if let Json::Object(entries) = &mut value {
            entries.retain(|(key, _)| key != "version");
        }
        assert!(RagIndex::from_json(&value).is_err());

        let mut value = vector_index().to_json();
        if let Json::Object(entries) = &mut value {
            for (key, entry) in entries {
                if key == "chunks"
                    && let Json::Array(chunks) = entry
                    && let Json::Object(chunk) = &mut chunks[0]
                {
                    chunk.retain(|(field, _)| field != "vector");
                }
            }
        }
        assert!(RagIndex::from_json(&value).is_err());
    }

    #[test]
    fn evaluation_reports_recall_precision_and_mrr() {
        let index = RagIndex::lexical("hash", "lexical", sample_chunks()).unwrap();
        let queries = vec![
            EvalQuery {
                query: "memory safety".into(),
                relevant: vec!["a.md".into()],
            },
            EvalQuery {
                query: "webassembly browsers".into(),
                relevant: vec!["c.md".into()],
            },
        ];
        let report = evaluate(&index, &queries, SearchMode::Lexical, 3, &mut |_| {
            unreachable!("lexical evaluation must not embed")
        })
        .unwrap();
        assert_eq!(report.queries, 2);
        assert_eq!(report.recall_at_k, 1.0);
        assert_eq!(report.mrr, 1.0);
        assert_eq!(report.ndcg_at_k, 1.0);
        assert_eq!(report.per_query[0].ndcg_at_k, 1.0);
        assert!(report.precision_at_k > 0.0);
        assert_eq!(report.per_query[0].retrieved[0], "a.md#L1-L2#a");
    }

    #[test]
    fn binary_ndcg_rewards_early_unique_labels() {
        assert_eq!(binary_ndcg_at_k(&[1], 1, 3), 1.0);
        let second = binary_ndcg_at_k(&[2], 1, 3);
        assert!((second - 1.0 / 3.0_f32.log2()).abs() < 1e-6);
        let partial = binary_ndcg_at_k(&[1, 3], 2, 3);
        let ideal = 1.0 + 1.0 / 3.0_f32.log2();
        assert!((partial - 1.5 / ideal).abs() < 1e-6);
        assert_eq!(binary_ndcg_at_k(&[], 1, 3), 0.0);
        assert_eq!(binary_ndcg_at_k(&[4], 1, 3), 0.0);
    }

    #[test]
    fn evaluation_counts_each_source_label_once() {
        let chunks = vec![
            chunk("doc.md", 1, 1, "rust memory safety"),
            chunk("doc.md", 2, 2, "rust memory safety advanced"),
            chunk("other.md", 1, 1, "rust memory safety unrelated"),
        ];
        let index = RagIndex::lexical("hash", "lexical", chunks).unwrap();
        let queries = vec![EvalQuery {
            query: "rust memory safety".into(),
            relevant: vec!["doc.md".into()],
        }];
        let report = evaluate(&index, &queries, SearchMode::Lexical, 3, &mut |_| {
            unreachable!("lexical evaluation must not embed")
        })
        .unwrap();
        assert_eq!(report.per_query[0].recall_at_k, 1.0);
        assert!((report.per_query[0].precision_at_k - 2.0 / 3.0).abs() < 1e-6);
        assert_eq!(report.per_query[0].reciprocal_rank, 1.0);
        assert_eq!(report.per_query[0].ndcg_at_k, 1.0);
        assert_eq!(report.ndcg_at_k, 1.0);
    }

    #[test]
    fn eval_fixture_parser_rejects_empty_queries() {
        let value = crate::ai::json::parse(r#"{"queries":[]}"#).unwrap();
        assert!(parse_eval_queries(&value).is_err());
        let value =
            crate::ai::json::parse(r#"{"queries":[{"query":"x","relevant":["a.md"]}]}"#).unwrap();
        assert_eq!(parse_eval_queries(&value).unwrap().len(), 1);
    }

    #[test]
    fn embedding_helpers_enforce_provider_capability() {
        let provider = crate::ai::EchoProvider::new();
        let mut budget = Budget::default();
        let chunks = sample_chunks();
        assert!(matches!(
            embed_chunks(&provider, "echo", &chunks, None, &mut budget),
            Err(error) if error.code == AI_E_CAPABILITY
        ));
    }

    #[test]
    fn query_limits_are_enforced() {
        let index = vector_index();
        assert!(index.search("", None, SearchMode::Lexical, 1).is_err());
        assert!(index.search("x", None, SearchMode::Lexical, 0).is_err());
        assert!(
            index
                .search("x", None, SearchMode::Lexical, MAX_TOP_K + 1)
                .is_err()
        );
        assert!(index.search("x", None, SearchMode::Hybrid, 1).is_err());
    }

    #[test]
    fn search_mode_parsing_is_explicit() {
        assert_eq!(SearchMode::parse("lexical").unwrap(), SearchMode::Lexical);
        assert_eq!(SearchMode::parse("semantic").unwrap(), SearchMode::Semantic);
        assert_eq!(SearchMode::parse("hybrid").unwrap(), SearchMode::Hybrid);
        assert!(SearchMode::parse("fuzzy").is_err());
    }

    fn chunk(source: &str, start: usize, end: usize, text: &str) -> Chunk {
        Chunk {
            id: stable_chunk_id(source, start, end, text),
            source: source.into(),
            start_line: start,
            end_line: end,
            text: text.into(),
        }
    }

    #[test]
    fn incremental_plan_reuses_unchanged_chunks_and_prunes_removed() {
        let previous = vector_index();
        let unchanged = sample_chunks()[0].clone();
        let changed = chunk("b.md", 1, 2, "Python is popular for numerical computing.");
        let added = chunk("d.md", 1, 1, "Go compiles quickly.");
        let chunks = vec![unchanged.clone(), changed.clone(), added.clone()];
        let plan = previous
            .plan_incremental("hash", "hash-embedding-32", 32, chunks)
            .unwrap();
        let stats = plan.stats();
        assert_eq!(stats.previous_chunks, 3);
        assert_eq!(stats.reused_chunks, 1);
        assert_eq!(stats.pending_chunks, 2);
        assert_eq!(stats.removed_chunks, 2);
        assert_eq!(stats.previous_sources, 3);
        assert_eq!(stats.current_sources, 3);
        assert_eq!(stats.removed_sources, 1);
        assert_eq!(stats.added_sources, 1);
        let pending = plan.pending_chunks_owned();
        assert_eq!(pending.len(), 2);
        assert_eq!(pending[0].id, changed.id);
        assert_eq!(pending[1].id, added.id);

        let provider = HashEmbeddingProvider::new(32).unwrap();
        let mut budget = Budget::default();
        let (vectors, _) = embed_chunks(
            &provider,
            "hash-embedding-32",
            &pending,
            Some(32),
            &mut budget,
        )
        .unwrap();
        let index = plan.finish(vectors).unwrap();
        assert_eq!(index.len(), 3);
        assert!(index.has_vectors());
        assert_eq!(index.provider(), "hash");
        assert_eq!(index.dimensions(), 32);
        let hits = index
            .search("numerical computing", None, SearchMode::Lexical, 1)
            .unwrap();
        assert_eq!(hits[0].source, "b.md");
    }

    #[test]
    fn incremental_plan_rejects_configuration_and_chunk_mismatches() {
        let previous = vector_index();
        let chunks = sample_chunks();
        assert!(
            previous
                .plan_incremental("other", "hash-embedding-32", 32, chunks.clone())
                .is_err()
        );
        assert!(
            previous
                .plan_incremental("hash", "hash-embedding-64", 32, chunks.clone())
                .is_err()
        );
        assert!(
            previous
                .plan_incremental("hash", "hash-embedding-32", 64, chunks.clone())
                .is_err()
        );
        let duplicate = chunks[0].clone();
        assert!(
            previous
                .plan_incremental(
                    "hash",
                    "hash-embedding-32",
                    32,
                    vec![duplicate.clone(), duplicate]
                )
                .is_err()
        );
        let lexical = RagIndex::lexical("hash", "lexical", chunks).unwrap();
        assert!(
            lexical
                .plan_incremental("hash", "lexical", 32, Vec::new())
                .is_err()
        );
    }

    #[test]
    fn incremental_plan_can_remove_every_chunk_and_round_trip() {
        let previous = vector_index();
        let plan = previous
            .plan_incremental("hash", "hash-embedding-32", 32, Vec::new())
            .unwrap();
        assert_eq!(plan.stats().pending_chunks, 0);
        assert_eq!(plan.stats().removed_chunks, 3);
        let index = plan.finish(Vec::new()).unwrap();
        assert_eq!(index.len(), 0);
        assert_eq!(index.dimensions(), 32);
        assert!(
            index
                .search("anything", None, SearchMode::Semantic, 1)
                .unwrap()
                .is_empty()
        );
        let restored = RagIndex::from_json(&index.to_json()).unwrap();
        assert_eq!(restored.len(), 0);
        assert_eq!(restored.dimensions(), 32);
        assert_eq!(restored.provider(), "hash");
    }

    #[test]
    fn incremental_finish_requires_one_vector_per_pending_chunk() {
        let previous = vector_index();
        let new_chunk = chunk("new.md", 1, 1, "A new document.");
        let plan = previous
            .plan_incremental("hash", "hash-embedding-32", 32, vec![new_chunk])
            .unwrap();
        assert_eq!(plan.stats().pending_chunks, 1);
        assert!(plan.finish(Vec::new()).is_err());
    }
}
