//! Dependency-free AI host foundation.
//!
//! The compiler stays small and predictable. AI providers, retrieval, tools,
//! and agents live behind an explicit host API and HTTP boundary. See
//! `docs/ai/AI_ARCHITECTURE.md` and ADR-0015.
//!
//! Invariants:
//!
//! - No implicit network access or model downloads.
//! - Unsupported parameters are rejected, not silently dropped.
//! - Model output is untrusted input and is validated before use.
//! - Token counts from [`tokens`] are labelled estimates, not model tokenizers.
//! - Tool calls require explicit capabilities and policy approval.
//! - Agent loops always have step, tool, token, and optional wall-clock limits.

pub mod agent;
mod atomic;
pub mod bm25;
mod bounded_io;
pub mod budget;
pub mod config;
pub mod dataset;
pub mod embedding;
pub mod embedding_provider;
pub mod extract;
pub mod grounded;
pub mod http;
pub mod json;
pub mod metrics;
pub mod mock;
pub mod model;
pub mod model_store;
pub mod openai;
pub mod provider;
pub mod rag;
pub mod redact;
pub mod retry;
pub mod schema;
pub mod sse;
pub mod stream;
pub mod tokens;
pub mod tools;

pub use agent::{
    AGENT_STATE_VERSION, Agent, AgentConfig, AgentResult, AgentState, AgentTraceEvent,
    AgentTraceKind, AgentTraceOutcome, MAX_AGENT_STATE_BYTES,
};
pub use bm25::{Bm25Hit, Bm25Index};
pub use budget::Budget;
pub use config::AiConfig;
pub use dataset::{
    DEFAULT_TRAIN_RATIO, DatasetSummary, DedupSummary, FieldSummary, InvalidLine, SchemaSummary,
    SchemaViolation, ShuffleSummary, SplitPart, SplitSummary, StratumSummary, TypeCount,
    deduplicate as deduplicate_dataset, deduplicate_with_schema as deduplicate_dataset_with_schema,
    inspect as inspect_dataset, inspect_with_schema as inspect_dataset_with_schema,
    shuffle as shuffle_dataset, shuffle_with_schema as shuffle_dataset_with_schema,
    split as split_dataset, split_stratified as split_dataset_stratified,
    split_stratified_with_schema as split_dataset_stratified_with_schema,
    split_with_schema as split_dataset_with_schema,
};
pub use embedding::{SearchHit, Vector, VectorEntry, VectorIndex};
pub use embedding_provider::{
    CachingEmbeddingProvider, DEFAULT_CACHE_BYTES, DEFAULT_CACHE_ENTRIES, DEFAULT_HASH_DIMENSIONS,
    EmbeddingCacheStats, HashEmbeddingProvider,
};
pub use extract::{Extraction, MAX_REPAIR_ATTEMPTS, extract};
pub use grounded::{
    GroundedAnswer, GroundedCitation, GroundingPrompt, GroundingStatus, MAX_GROUNDING_ANSWER_BYTES,
    MAX_GROUNDING_CITATIONS, MAX_GROUNDING_PROMPT_BYTES, MAX_GROUNDING_QUOTE_BYTES,
    MAX_GROUNDING_QUOTES, MAX_GROUNDING_SOURCES, MAX_UNCITED_SEGMENTS, MIN_GROUNDING_QUOTE_BYTES,
    MIN_UNCITED_WORDS, NOT_FOUND_ANSWER, QuoteCheck, answer_is_complete, build_grounding_messages,
    verify_grounded_answer, verify_grounded_answer_with_cap,
};
pub use http::{
    ChunkCallback, HttpResponse, HttpTransport, NetworkPolicy, StartCallback, StreamHandlers,
    Transport,
};
pub use json::{Json, JsonNumber, parse};
pub use metrics::{MetricEvent, MetricsSink};
pub use mock::{EchoProvider, MockProvider};
pub use model::{
    ModelFormat, ModelSummary, Sha256, ShardSummary, TensorTypeSummary, inspect as inspect_model,
};
pub use model_store::{
    DEFAULT_MAX_DOWNLOAD_BYTES, INSTALL_SCHEMA, INSTALLED_MANIFEST, InstalledFile, InstalledModel,
    MANIFEST_SCHEMA, MAX_DOWNLOAD_BYTES, MAX_MANIFEST_BYTES, MAX_MODEL_FILES, ManifestFile,
    ModelManifest, PullOptions, PullOutcome, PulledFile, RemoveOutcome, VerifiedFile,
    VerifyOutcome, pull as pull_model, remove as remove_model, verify as verify_model,
};
pub use openai::OpenAiProvider;
pub use provider::{
    AiError, ChatRequest, ChatResponse, ContentPart, EmbeddingRequest, EmbeddingResponse,
    EmbeddingUsage, FinishReason, MAX_EMBEDDING_DIMENSIONS, MAX_EMBEDDING_INPUTS,
    MAX_EMBEDDING_ITEM_BYTES, MAX_EMBEDDING_REQUEST_BYTES, Message, Provider, ProviderCapabilities,
    ResponseFormat, Role, ToolCall, ToolSpec, Usage,
};
pub use rag::{
    Chunk, ChunkOptions, DEFAULT_MMR_LAMBDA, Document, EvalQuery, EvalReport, IncrementalPlan,
    IngestOptions, MAX_FILTER_EXTENSION_BYTES, MAX_FILTER_EXTENSIONS, RagIndex, RetrievalHit,
    ReuseStats, SearchFilter, SearchMode, chunk_document, collect_documents, embed_chunks,
    embed_query, evaluate, parse_eval_queries,
};
pub use retry::{
    DEFAULT_MAX_RETRIES, MAX_RETRIES, RetryPolicy, RetryingProvider, retry_after_from_header,
    retry_call,
};
pub use schema::{SchemaError, validate as validate_schema};
pub use sse::{SseEvent, SseParser};
pub use stream::{
    CancellationToken, MAX_STREAM_TOOL_ARGUMENT_BYTES, MAX_STREAM_TOOL_ARGUMENTS_TOTAL_BYTES,
    MAX_STREAM_TOOL_CALLS, MAX_STREAM_TOOL_DELTAS, MAX_STREAM_TOOL_ID_BYTES,
    MAX_STREAM_TOOL_NAME_BYTES, StreamEvent, ToolCallAssembler, ToolCallDelta,
};
pub use tokens::{
    check_context_limit, estimate_embedding_tokens, estimate_request_tokens, estimate_tokens,
};
pub use tools::{
    Approval, Capability, CapabilitySet, EchoTool, ReadTextFileTool, Tool, ToolContext, ToolError,
    ToolPolicy, ToolRegistry, WordCountTool,
};
