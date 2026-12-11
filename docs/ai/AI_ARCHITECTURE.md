# AI Architecture

Status: AI-0 design complete; AI-1 host foundation implemented and verified offline; AI-2 compatible adapters implemented and the cloud path verified live on 2026-11-24 (local-model verification still blocked), with bounded provider retries, metadata-only agent traces, checkpoint persistence/resume, and an opt-in integrity-checked model cache added on 2026-11-28; AI-3 structured output, streamed text chat, bounded streamed tool-call assembly, and cancellable streaming complete (an interactive CLI keybinding is pending); AI-4 host-side embeddings and retrieval complete with structured source/extension search filters, opt-in exact-text result deduplication, and grounded answers that verify citation targets and exact quotes (a cloud embedding model was exercised on 2026-11-24; local embedding models pending; semantic entailment is not verified); offline GGUF/Safetensors inspection and Safetensors shard-index aggregation with SHA-256 provenance implemented (no weight loading); bounded JSONL dataset validation with optional schema validation, field/type summaries, and streamed SHA-256 implemented; deterministic train/held-out dataset splitting, label-stratified splitting, and exact duplicate-record removal implemented
Date: 2026-11-28
Related: `AI_RESEARCH.md`, `AI_SECURITY.md`, `AI_ROADMAP.md`, ADR-0007,
ADR-0014, ADR-0015, ADR-0017, ADR-0018, ADR-0024, ADR-0025, ADR-0058

## Position

Vantyx should make AI applications natural without turning the compiler into an
ML framework. The compiler stays small, predictable, and dependency-free. AI
capabilities live in a host-level library and CLI first, then become language
features only when async and a standard library exist. File-based modules now
exist, so async is the remaining language prerequisite for the conceptual
`from ai import Client` surface.

This avoids two failure modes:

1. **Fake language support** — syntax that parses but cannot run.
2. **Compiler bloat** — a language core coupled to a fast-moving model runtime.

## Two tracks

| Track | Scope | Current state |
| --- | --- | --- |
| A — Core Vantyx | Lexer, parser, checker, interpreter, native backend, memory, modules, tooling | v0.1 subset verified; modules implemented; async/generics missing |
| B — AI Vantyx | Providers, local inference, structured output, embeddings, RAG, tools, agents, evaluation | Offline foundation, compatible-endpoint adapter, structured extraction, streamed text chat and tool-call assembly, cancellable streams, optional agent streaming, embedding providers/cache, local retrieval/evaluation, structured source/extension filters, opt-in exact-text result deduplication, grounded answers with verified citation targets and exact quotes, incremental vector reuse, and MMR diversity reranking implemented; a live cloud provider and embedding model were verified on 2026-11-24 and re-verified at 20:59Z with 21/21 checks, while local live providers, an interactive CLI cancellation keybinding, and semantic entailment checks remain pending; cloud access is not guaranteed |

Track B must not wait for the entire Track A roadmap. It may use the host CLI and
Rust API while language-level integration remains blocked.

## Layers

```text
┌─────────────────────────────────────────────────────────────┐
│ Language surface (future)                                   │
│   from ai import Client / await / typed tools               │
│   BLOCKED on async (T-017) and stdlib; modules (T-013) done  │
├─────────────────────────────────────────────────────────────┤
│ Host API: src/ai/                                           │
│   provider · json · sse · tokens · embedding · bm25         │
│   embedding_provider · tools · agent · budget · metrics     │
│   config · model (GGUF/Safetensors inspection + SHA-256)    │
│   dataset (bounded JSONL validation + SHA-256 + splits)      │
├─────────────────────────────────────────────────────────────┤
│ Transport boundary                                          │
│   std::net for loopback HTTP · curl for HTTPS (opt-in)      │
│   No implicit network. Downloads need an explicit manifest. │
├─────────────────────────────────────────────────────────────┤
│ External providers                                          │
│   Ollama · llama.cpp · LM Studio · OpenAI-compatible cloud  │
│   mock provider for deterministic tests                     │
└─────────────────────────────────────────────────────────────┘
```

## Module map

| Module | Responsibility | Must not do |
| --- | --- | --- |
| `ai/json.rs` | Strict JSON value, parser, writer, schema subset; linear duplicate-key detection and bounded key names in errors | Accept trailing garbage or NaN |
| `ai/provider.rs` | Typed chat and embedding requests/responses, roles, content parts, bounded request validation, usage, capabilities, errors, default `embed` | Pretend all providers support all fields |
| `ai/embedding_provider.rs` | Deterministic lexical hash embeddings and a bounded FIFO cache | Claim semantic quality or unbounded growth |
| `ai/mock.rs` | Deterministic offline chat provider | Hit the network |
| `ai/openai.rs` | OpenAI-compatible request/response mapping, strict non-streamed tool-call and usage validation | Log secrets or prompts by default, or silently drop malformed calls |
| `ai/http.rs` | Bounded HTTP transport (loopback std, HTTPS via `curl --disable` with HTTPS-only protocols), per-request timeout clamp, strict shared response framing (Content-Length, chunked trailers, close-delimited), resolved-address loopback enforcement, HTTPS status/header parsing, 1xx and proxy CONNECT skipping in buffered and streamed responses | Follow arbitrary redirects or exceed limits |
| `ai/sse.rs` | Incremental server-sent-events parser with per-event and per-line size limits | Buffer without bound |
| `ai/stream.rs` | Provider-neutral stream events, cancellation token, and bounded tool-call argument assembly | Execute a tool, truncate arguments, or accept incomplete JSON |
| `ai/tokens.rs` | Labelled token estimate and budget checks | Claim exact model tokenization |
| `ai/model.rs` | Bounded GGUF/Safetensors header inspection, Safetensors shard-index aggregation, tensor-range validation, streaming SHA-256 | Load weights, execute model code, or download anything |
| `ai/model_store.rs` | Opt-in manifest-driven model downloads, SHA-256/size verification, format inspection, atomic cache install, offline verification, and validated removal | Download implicitly, extract archives, execute model files, or remove unknown directories |
| `ai/dataset.rs` | Bounded JSONL validation, optional schema validation, top-level field/type summaries, numbered invalid lines, streaming SHA-256, deterministic train/held-out splits, label-stratified splits, exact duplicate-record removal, deterministic seeded shuffling | Tokenize, canonicalize, or modify datasets |
| `ai/extract.rs` | Strict JSON extraction, schema validation, bounded repair with UTF-8-safe context truncation, usage accounting | Return unvalidated model output or exceed the repair limit |
| `ai/embedding.rs` | Vector math with `f64`-accumulated cosine/Euclidean/normalization, zero/non-finite/range rejection, in-memory index | Hide O(n) search cost or admit NaN or infinite scores |
| `ai/bm25.rs` | Deterministic lexical retrieval with one document-frequency pass per query term and an id-to-position map for linear-time index construction | Claim semantic retrieval |
| `ai/rag.rs` | Bounded ingestion, stable line-cited chunks, persistent index, incremental vector reuse/pruning, lexical/semantic/hybrid search, source/extension filtering, exact-text result deduplication, reciprocal-rank fusion, retrieval evaluation | Claim answer grounding without retrieved sources or exceed ingestion limits |
| `ai/grounded.rs` | Numbered-source prompts, citation-marker resolution, exact-quote verification, uncited-sentence detection | Claim semantic entailment, confidence, or unverified citations |
| `ai/tools.rs` | Tool registry, JSON schemas, capabilities, allowlists, canonical-path file reads with a byte cap | Auto-grant host permissions |
| `ai/agent.rs` | Bounded plan/act loop, cancellation, provider-batch validation, repeated-batch detection, tool-result cap, checkpoint persistence and resume | Run without step/token/time limits |
| `ai/budget.rs` | Deterministic limits and errors | Silently truncate or overspend |
| `ai/metrics.rs` | Opt-in JSONL metrics, redaction | Capture prompts by default |
| `ai/retry.rs` | Provider-neutral bounded retries, `Retry-After`, streaming safety | Retry non-retryable errors or after emitted events |
| `ai/config.rs` | Environment-only configuration and secret lookup | Write secrets to disk or logs |
| `ai/schema.rs` | Bounded JSON Schema subset and instance validation | Treat schemas or model output as trusted |
| `ai/redact.rs` | Secret and bearer-token redaction | Emit credentials in diagnostics or metrics |

## Core types (conceptual)

```rust
pub struct ChatRequest {
    pub model: String,
    pub messages: Vec<Message>,
    pub temperature: Option<f64>,
    pub top_p: Option<f64>,
    pub max_tokens: Option<u32>,
    pub stop: Vec<String>,
    pub tools: Vec<ToolSpec>,
    pub response_format: Option<ResponseFormat>,
    pub timeout_ms: Option<u64>,
}

pub struct ChatResponse {
    pub id: Option<String>,
    pub model: String,
    pub message: Message,
    pub finish_reason: FinishReason,
    pub usage: Usage,
}

pub struct EmbeddingRequest {
    pub model: String,
    pub inputs: Vec<String>,
    pub dimensions: Option<usize>,
    pub timeout_ms: Option<u64>,
}

pub struct EmbeddingResponse {
    pub model: String,
    pub vectors: Vec<Vector>,
    pub usage: EmbeddingUsage,
}

pub trait Provider {
    fn id(&self) -> &str;
    fn capabilities(&self) -> &ProviderCapabilities;
    fn chat(&self, request: &ChatRequest, budget: &mut Budget) -> Result<ChatResponse, AiError>;
    fn embed(
        &self,
        request: &EmbeddingRequest,
        budget: &mut Budget,
    ) -> Result<EmbeddingResponse, AiError> {
        Err(AiError::unsupported("embeddings", self.id()))
    }
    fn chat_stream(
        &self,
        request: &ChatRequest,
        budget: &mut Budget,
        on_delta: &mut dyn FnMut(&str),
    ) -> Result<ChatResponse, AiError> {
        let _ = (request, budget, on_delta);
        Err(AiError::unsupported("streaming", self.id()))
    }
    fn chat_stream_events(
        &self,
        request: &ChatRequest,
        budget: &mut Budget,
        on_event: &mut dyn FnMut(StreamEvent),
    ) -> Result<ChatResponse, AiError> {
        let _ = (request, budget, on_event);
        Err(AiError::unsupported("streaming events", self.id()))
    }
    fn chat_stream_events_cancellable(
        &self,
        request: &ChatRequest,
        budget: &mut Budget,
        cancel: &CancellationToken,
        on_event: &mut dyn FnMut(StreamEvent),
    ) -> Result<ChatResponse, AiError> {
        let _ = (request, budget, cancel, on_event);
        Err(AiError::unsupported("streaming events", self.id()))
    }
}
```

The exact Rust signatures may evolve; the invariants may not:

- A request is validated before transport.
- Unsupported parameters produce an error, not a silent drop.
- Every call consumes budget and records a metric when enabled.
- Errors carry a stable code and a redacted message.

## Provider capability negotiation

Each provider declares:

```text
chat, streaming, tools, json_schema, json_object, embeddings,
vision, audio_in, audio_out, seed, stop, max_context_tokens
```

The caller checks capabilities before building a request. Example: if a provider
does not support `json_schema`, the caller may use `json_object` plus local
validation, or fail with a clear error. It must not claim constrained decoding.

## Request validation

`ChatRequest::validate` runs before any provider transport call and is
provider-neutral:

- 1–2,048 messages, at most 64 content parts per message, at most 1 Mi
  characters per text part or tool-call argument, and at most 16 Mi characters
  of total content per request.
- Tool calls appear only on assistant messages. Tool results carry a non-empty
  `tool_call_id`, contain no tool calls, and are text-only. Tool-call ids are
  non-empty and unique within a message.
- Media parts accept `https://`, `http://`, or `data:` URLs only. A data URL
  must be `data:<mime>;base64,<payload>` with a supported image, audio, or video
  media type and a non-empty base64 payload. Image `detail` is `auto`, `low`,
  or `high`.
- URLs may not contain whitespace or control characters and are capped at 8 Mi
  characters. Validation errors never echo a URL.

Validation is a shape and resource guard. It does not fetch a URL, decode a
payload, prove that a model accepts a modality, or replace the provider
capability check. `AI_E_INVALID_REQUEST` reports a malformed request;
`AI_E_UNSUPPORTED` reports a capability mismatch. See
[MULTIMODAL_REQUESTS.md](MULTIMODAL_REQUESTS.md).

Budget and declared-context guards use `estimate_request_tokens`, which counts
message text, message names, tool-call ids/names/arguments, tool
names/descriptions/serialized parameter schemas, the response-format schema,
and stop sequences. Non-ASCII characters count as two tokens each because CJK
and emoji text tokenizes far less efficiently than ASCII. The result is
deliberately an upper bound for resource guards, not a model tokenizer.

## Local inference path

1. The user installs and starts Ollama or llama.cpp separately.
2. The user names a model explicitly.
3. Vantyx calls `http://127.0.0.1:<port>/v1/chat/completions` or the Ollama
   native endpoint.
4. The model must already be present; Vantyx never downloads weights
   automatically. `vantyx ai pull` can install a model only from an explicit
   manifest with a SHA-256 and byte size for every file.
5. `vantyx ai doctor` reports endpoint reachability and model availability
   without printing secrets.

The same boundary supports LM Studio and any OpenAI-compatible server.

## Local model inspection path

`vantyx ai inspect` is deliberately independent of any inference server. It
reads the file, validates the header and tensor directory, and streams the
bytes through SHA-256:

```text
path
  → format detection (GGUF magic, Safetensors length + JSON, or shard index)
  → bounded metadata and tensor-directory parse
  → tensor-range, block-size, dtype, and overlap validation
  → for an index: bounded weight-map parse, lexical and canonical path checks,
    per-shard validation, and index/header tensor-name cross-checks
  → streaming SHA-256 over the whole file (and every shard), bounded by the
    size observed at open
  → text or --json summary
```

It never loads tensor payloads, executes model code, or accesses the network.
A file that grows during hashing is detected with a one-byte probe; the digest
covers the size observed at open and the summary carries a warning.
GGUF versions 2 and 3, Safetensors, and Safetensors shard indexes are supported.
The digest is suitable for recording next to prompts, evaluation fixtures, and
RAG indexes; an index summary includes each shard digest. Model
download/pull/remove, weight loading, conversion, quantization, and inference
remain separate capabilities with their own integrity and license requirements.
See [MODEL_INSPECTION.md](MODEL_INSPECTION.md),
[ADR-0041](../decisions/ADR-0041-offline-model-inspection.md), and
[ADR-0042](../decisions/ADR-0042-safetensors-shard-index-aggregation.md).

## Model cache path

`vantyx ai pull <manifest.json>` is the only path that writes model weights.
It is explicit, bounded, and provider-independent:

```text
manifest (strict JSON, 1 MiB cap)
  → schema, name, license, source, per-file URL/size/SHA-256 validation
  → network policy check (loopback HTTP allowed; remote HTTPS needs opt-in)
  → streamed download into a private staging directory with a per-file cap
  → incremental SHA-256 and exact byte-count verification
  → GGUF/Safetensors inspection and extension/format agreement
  → installed manifest with provenance and format metadata
  → atomic rename into <cache>/<name>
```

`vantyx ai verify` re-hashes an installed entry offline, and
`vantyx ai remove` deletes only an entry with a valid installed manifest that
is a direct, non-symbolic-link child of the cache root. No model file is ever
executed, no archive is extracted, and no download starts without an explicit
manifest. See [MODEL_MANAGEMENT.md](MODEL_MANAGEMENT.md).

## Dataset inspection path

`vantyx ai dataset <file>` validates the JSONL corpora that feed retrieval,
evaluation, and future training without loading the file into memory:

```text
path
  → regular-file check and 256 MiB cap
  → optional schema read, 16 MiB cap, parse, and supported-keyword preflight
  → line-by-line read with a 16 MiB line cap and a running total-byte cap
  → strip first-line BOM and CR/LF; ignore blank lines
  → parse one JSON object per non-blank line
  → validate each object against the schema when supplied
  → count records, top-level fields, and JSON types; number invalid lines
  → stream every byte through SHA-256
  → text or --json summary
```

Invalid content or an I/O failure exits `1`; usage errors exit `64`. The
command never executes dataset content, contacts a provider, or modifies the
file. The total cap is enforced on the bytes actually read, so a file that
grows after the initial metadata check cannot exceed it; inspection stops and
reports a partial summary with a warning. Splitting, deduplication, and
shuffling fail without keeping output when the input grows past the cap. It
does not tokenize or implement full JSON Schema; use
`vantyx ai dedup` to remove exact duplicate records and `vantyx ai shuffle` to
reorder them. Schema validation covers the supported subset used by
`vantyx ai extract`. See [DATASET_INSPECTION.md](DATASET_INSPECTION.md) and
[ADR-0043](../decisions/ADR-0043-bounded-jsonl-dataset-inspection.md), plus
[ADR-0044](../decisions/ADR-0044-bounded-dataset-schema-validation.md) for
schema validation.

## Dataset splitting path

`vantyx ai split <file> --out-dir <dir>` runs the same inspection gate, then
writes deterministic train and held-out files:

```text
inspect the input and, when supplied, the schema
  → reject invalid lines or schema-invalid records before creating outputs
  → scan once: validate, hash each record with the seed, count, pick fallback
  → create both outputs with create_new (never overwrite)
  → scan again: revalidate and write records assigned by the hash threshold
  → remove both files if any read, validation, or write fails
  → text or --json report with actual counts and output SHA-256 values
```

The per-record hash makes assignment independent of line order, and constant
memory keeps the 256 MiB dataset cap meaningful. Identical records always share
a split, but duplicates are not removed. A dataset with at least two records
always produces two non-empty files; one record is moved deterministically and
the report says so. See [DATASET_SPLITTING.md](DATASET_SPLITTING.md) and
[ADR-0046](../decisions/ADR-0046-deterministic-dataset-splits.md).

## Stratified splitting path

`vantyx ai split <file> --out-dir <dir> --stratify <field>` keeps the same
validation and overwrite rules but assigns by label:

```text
inspect the input and, when supplied, the schema
  → reject invalid lines or schema-invalid records before creating outputs
  → read, validate, and hash every record into a bounded in-memory list
  → group records by the compact spelling of a top-level scalar label
  → order each group by the first 64 bits of SHA-256(domain || seed || record)
  → assign floor(n * ratio) per label, clamped to 1..n-1 for n >= 2
  → send singleton labels to the majority split
  → move one extreme-hash record only if the global split would be empty
  → create both outputs with create_new (never overwrite)
  → write records in input order and remove both files on any failure
  → text or --json report with per-label counts and output SHA-256 values
```

The whole dataset is held in memory under a 64 MiB input cap, 1,000,000
records, 1,000 labels, and 1,024 bytes per compact label. The unstratified path
remains streaming under its 256 MiB cap. See
[DATASET_STRATIFICATION.md](DATASET_STRATIFICATION.md) and
[ADR-0049](../decisions/ADR-0049-label-stratified-dataset-splits.md).

## Dataset deduplication path

`vantyx ai dedup <file> --out <file>` runs the same inspection gate, then keeps
the first occurrence of each exact record:

```text
inspect the input and, when supplied, the schema
  → reject invalid lines or schema-invalid records before creating output
  → scan once: validate, digest each record, count unique records, hash input
  → create the output with create_new (never overwrite or replace the input)
  → scan again: revalidate and write the first occurrence of each digest
  → remove the output if any read, validation, write, or count check fails
  → text or --json report with input/output SHA-256 values and counts
```

Record identity is the exact normalized bytes (BOM, CRLF, and line terminator
excluded), so JSON key order, whitespace, escapes, and numeric spelling are not
canonicalized. The digest set is capped at 1,000,000 distinct records; the
input itself is streamed and remains under the 256 MiB cap. See
[DATASET_DEDUPLICATION.md](DATASET_DEDUPLICATION.md) and
[ADR-0047](../decisions/ADR-0047-exact-dataset-deduplication.md).

## Dataset shuffle path

`vantyx ai shuffle <file> --out <file> [--seed <n>]` runs the same inspection
gate, then writes a deterministic permutation:

```text
inspect the input and, when supplied, the schema
  → reject invalid lines or schema-invalid records before creating output
  → read, validate, and hash the input into a bounded in-memory record list
  → sort by SHA-256(domain || seed || record) with record bytes as tie-breaker
  → create the output with create_new (never overwrite or replace the input)
  → write every record in sorted order and remove the output on failure
  → text or --json report with seed, counts, and input/output SHA-256 values
```

The order depends only on the set of records and the seed, not on input order.
The whole dataset is held in memory under a 64 MiB input cap and a
1,000,000-record cap; the 16 MiB line cap still applies. See
[DATASET_SHUFFLING.md](DATASET_SHUFFLING.md) and
[ADR-0048](../decisions/ADR-0048-deterministic-dataset-shuffle.md).

## Cloud path

- Explicit `--allow-network`.
- API key from an explicitly named environment variable; never a project file. OS keyring storage is planned, not implemented.
- HTTPS-only for non-loopback endpoints; the transport API supports host allowlists, while the CLI exposes the explicit remote-network opt-in.
- Bounded timeout, response size, and retries with deterministic exponential
  backoff; `Retry-After` is honored in integer seconds up to a hard ceiling.
- No prompt/response logging by default.
- Provider errors are mapped to stable Vantyx codes.

## Structured output path

```text
model text
  → strict JSON parse
  → schema validation (subset)
  → typed conversion
  → on failure: bounded repair retry (default 1, max 3)
  → on repeated failure: typed error with the validation path
```

Implemented in `ai/extract.rs` and exposed as `vantyx ai extract`. Providers
without `json_schema` or `json_object` are rejected; the OpenAI-compatible
adapter currently sends `json_object`. Repair messages and invalid text are
bounded, and every attempt consumes the shared budget. A `length` or
`content_filter` finish reason is refused before parsing, even when the visible
prefix is valid JSON and satisfies the schema, because the provider cut the
response short and later fields may be missing. Server-native constrained
decoding is preferred when available but is not claimed yet; local validation
remains mandatory because server support varies and may be disabled.

## Streaming path

```text
validated ChatRequest
  → provider capability check (streaming; tools when requested)
  → POST with stream: true, stream_options.include_usage,
    Accept: text/event-stream
  → transport bytes (content-length, chunked with trailers, or close-delimited;
    ambiguous framing is rejected; HTTPS via curl --include --no-buffer)
  → SSE parser (raw bytes, UTF-8 carry, CR/LF/CRLF lines, optional BOM,
    bounded events)
  → StreamEvent::TextDelta / StreamEvent::ToolCallDelta callbacks
  → bounded tool-call assembly (id, name, argument fragments)
  → final text/tool calls/finish reason/usage
  → one budget record + optional redacted metric
```

- `Provider::chat_stream_events` defaults to `AI_E_UNSUPPORTED`; the
  OpenAI-compatible adapter implements it. `Provider::chat_stream` is the
  text-only convenience wrapper and forwards only `TextDelta` events.
- `Provider::chat_stream_events_cancellable` takes a shared
  `CancellationToken`. The default checks it before and after the call; the
  OpenAI-compatible adapter also checks it between SSE frames and aborts the
  transport, so a cancelled call stops reading instead of draining the
  response. Cancellation is never retried.
- Text deltas are forwarded as they arrive. `[DONE]` stops processing; frames
  after it are ignored. A stream that ends after a complete frame but without
  either a finish reason or `[DONE]` is rejected as truncated instead of
  returning partial text. A malformed frame is `AI_E_PROVIDER`, never a partial
  success.
- Tool-call fragments are appended by index in `ai/stream.rs` and are never
  executed there. Every call needs an id, a name, and complete JSON arguments
  before `finish()` returns it; incomplete or invalid arguments are
  `AI_E_PROVIDER`. An absent or whitespace-only argument string is normalized
  to `{}`, matching the buffered parser's handling of a tool with no arguments.
  A `tool_calls` finish reason with no assembled calls is rejected, matching
  the buffered parser. Tool schema validation and capability checks still
  happen in the agent/tool layer.
- Assembly is bounded: 8 calls, 256-byte ids, 128-byte names, 64 KiB of
  arguments per call, 256 KiB total, and 4096 delta frames per response. The
  assembler rejects instead of truncating, and error messages never echo
  argument content.
- When a provider omits usage, both buffered and streamed paths estimate
  completion tokens from the response text plus any tool-call arguments, so a
  tool-call response cannot understate the budget. A partially reported usage
  object is merged with those estimates, and `total_tokens` is raised to at
  least `prompt_tokens + completion_tokens` so the result satisfies the same
  invariant a checkpoint validates.
- Retries stop before the first event of either kind, so a tool call is never
  emitted or executed twice (see the retry section below).
- Error frames pass through secret redaction. Non-2xx bodies are bounded to
  64 KiB for status mapping, and the overall body remains bounded by the
  transport limit.
- The CLI prints text deltas with an explicit flush and rejects `--stream` with
  `--json` or a non-OpenAI provider before any request. There is no interactive
  cancellation keybinding yet. The agent uses buffered `chat` by default; with
  `AgentConfig::stream` it calls the cancellable event API and
  `Agent::run_with_events` forwards events, but tools still execute only after
  complete argument assembly and never after cancellation.
- HTTPS streaming depends on the system `curl`; the loopback path uses
  `std::net` and is covered by offline tests. Live first-token latency and
  throughput remain unmeasured until a real model is available.

## Embeddings and retrieval path

```text
documents → bounded ingest → chunk → embed → persisted index
query     → embed → cosine + BM25 → reciprocal-rank fusion → cited top-k
                                                    ↓
                                      optional MMR diversity reranking
                                                    ↓
                                      retrieval evaluation (recall/precision/MRR)
                                                    ↓
                    optional grounded answer → citation and exact-quote checks
```

- `ai/rag.rs` implements the host-side retrieval path and stops before
  generation. It never claims that an answer is grounded merely because chunks
  were retrieved. `ai/grounded.rs` adds the optional generation step and its
  bounded verification.
- Ingestion is confined to one canonical root and skips symlinks, hidden paths,
  VCS/build directories, and extensions outside an allowlist. File count,
  per-file bytes, total source bytes, chunk count, chunk size, overlap, query
  size, top-k, and embedding input sizes are bounded.
- Chunk ids are stable FNV-1a values over source, line range, and text. Every
  hit carries `source`, `start_line`, and `end_line`.
- Indexes are strict JSON (format version 1), validated before lexical state is
  rebuilt, and saved through a unique same-directory temporary file created with
  `create_new` and mode 0600 on Unix, then renamed over the target. A planted
  symlink at a predictable temporary path cannot redirect the write.
- Incremental updates (`vantyx ai index --incremental`, ADR-0024) reuse stored
  vectors when the stable chunk id, provider, model, and dimensions match,
  embed only new or changed chunks, and prune chunks absent from the current
  corpus. A no-op update constructs no provider and makes no embedding call.
  Every update still walks and chunks the complete corpus; there is no
  file-manifest shortcut, partial-prefix merge, or sub-chunk diffing.
- `Provider::embed` accepts batches of up to 128 inputs (8 KiB each, 32 KiB per
  request) and 1–4096 requested dimensions. Invalid requests fail before
  transport.
- `HashEmbeddingProvider` is a deterministic lexical baseline over tokens and
  character trigrams, L2-normalized; it is **not** a trained semantic model.
- `CachingEmbeddingProvider` is a bounded FIFO cache (default 1,024 entries /
  4 MiB) keyed by model, dimensions, and text. Repeated inputs in a batch are
  sent once; the cache is process-local and clearable.
- `OpenAiProvider::embed` posts to `/v1/embeddings`, sorts items by index,
  rejects duplicate/out-of-range indexes, validates count and dimensions, and
  records provider usage.
- Cosine similarity requires equal dimensions; dimension mismatch is an error.
- An optional relative source filter ranks only matching chunks before top-k.
  `SearchFilter` combines an included prefix (`--source-prefix`), an excluded
  prefix (`--exclude-prefix`), and a case-insensitive extension allowlist
  (`--ext`). A filtered search ranks the whole index before truncation so a
  narrow filter can still fill `limit`; filters are bounded to 1,024-byte
  prefixes and 16 extensions of 16 alphanumeric bytes. They are retrieval
  conveniences, not an access-control boundary.
- BM25 is lexical. Hybrid retrieval fuses lexical and semantic ranks with
  reciprocal-rank fusion (k = 60) and deterministic id tie breaking. Results
  label both scores and both ranks. Fusion consumes the complete ranking from
  both modes rather than a per-mode top-k prefix: reciprocal-rank fusion is not
  top-k decomposable, and a document just past a prefix cutoff can appear in
  both lists and outrank every truncated result. Both sub-searches already
  score the whole index, so this adds no ranking work; a chunk-id map keeps the
  fusion pass linear, and MMR still reranks only a bounded candidate pool.
  Index construction keeps its own id-to-position map, so inserting, replacing,
  and removing a chunk no longer scan the whole document vector. A 10,000-chunk
  build fell from a 4,720 ms median to 115 ms with an identical ranking
  checksum (`benchmarks/ai/results/bm25-build-2026-11-29.txt`).
- Search scans vectors linearly. This is honest for local corpora and is not a
  production vector database.
- `--diverse` (ADR-0025) ranks the whole index, suppresses identical trimmed
  chunk text, and applies deterministic MMR reranking over a bounded candidate
  pool. It uses cosine similarity when every candidate has a vector and
  BM25-token Jaccard otherwise, and normalizes relevance by the best candidate
  score. Similarity
  is computed lazily only for pairs involving a selected hit, so a filtered
  search that ranks the whole index keeps O(n) memory instead of allocating an
  n-by-n matrix. Chunk overlap never pushes a chunk past `--chunk-chars`. It is
  a context-efficiency control; measured retrieval-quality improvement is not
  claimed.
- `--dedup` suppresses chunks whose trimmed text is identical before truncation,
  keeping the highest-ranked copy. It ranks the whole index so a duplicate-heavy
  top cannot starve `--top-k`, and `ask` accepts it for the sources it sends to
  the provider. It is exact-text matching only: near-duplicates, paraphrases, and
  semantic redundancy are not detected. MMR already performs this suppression.
- Evaluation reports recall@k, precision@k, MRR, binary NDCG@k, and per-query
  retrievals over exact chunk-id or source-path labels. Each label is credited
  once, so a source-path label that matches several chunks cannot push recall or
  NDCG above 1. It does not measure answer accuracy, hallucination rate, or
  grounding.
- `vantyx ai ask` adds grounded generation on top of retrieval. Sources are
  numbered and JSON-escaped; verification resolves `[n]` markers, checks exact
  quoted spans against the visible text of cited sources, and flags long
  sentences without a citation. When the prompt truncated a source, text beyond
  the cap cannot satisfy a quote. Citation-shaped markers that overflow the
  index type or exceed the marker length bound are rejected as `AI_E_PROVIDER`
  rather than ignored. Status names (`cited`, `partial`, `uncited`, `not_found`)
  describe citation bookkeeping, not semantic entailment. See
  `GROUNDED_GENERATION.md`.

## Tools and agents

- Tools are registered explicitly with a name, description, JSON input schema,
  output type, and required capabilities.
- The model receives only the tools in the current policy.
- Tool arguments are validated before execution.
- Tool results are untrusted text and are labelled as such. Serialization is
  bounded at 256 KiB, and the limit is enforced while writing rather than
  after materializing the full string. An oversized result is replaced with an
  explicit `AI_E_RESPONSE_TOO_LARGE` error so a single tool cannot exhaust the
  conversation context or force a large temporary allocation.
- Every provider response is validated before any tool executes: assistant
  role, unique non-empty tool-call ids, non-empty names, bounded
  id/name/argument sizes, and finish-reason consistency. A `length` or
  `content_filter` finish reason is refused with `AI_E_PROVIDER` before the
  final answer is returned or any tool call is executed: the visible prefix is
  not a complete result and a truncated batch must not cause side effects.
- The agent loop enforces max steps, max tool calls, token budget, wall-clock
  deadline, and cancellation. It also stops with `AI_E_LOOP` when one identical
  tool batch occurs more than `AgentConfig::max_repeated_tool_batches` times
  inside a bounded recent-batch window (default 3; zero disables detection), so
  alternating cycles are caught as well as consecutive repeats. Only SHA-256
  batch fingerprints are retained, capped at 4096 entries.
  `AgentConfig::request_timeout` bounds
  each provider request and is clamped to the remaining wall-clock budget, so a
  slow response cannot outlive the run deadline. Cancellation is cooperative: the flag is checked
  before each step and each tool, and a streaming run shares the flag with the
  provider so an in-flight response can be abandoned. A cancelled run returns
  `AI_E_CANCELLED` without executing another tool.
- `AgentConfig::stream` opts into the provider event stream.
  `Agent::run_with_events` forwards `TextDelta` and `ToolCallDelta` events for
  display; the response's assembled tool calls are the only calls the loop
  executes, so a partial argument can never reach a tool. Retries stop before
  the first event, so no call is executed twice.
- Every run records a bounded, metadata-only trace: each provider response's
  tool-call count and finish reason, each tool name with `ok` or an error code,
  and the terminal stop code. `AgentResult.trace` exposes a successful run and
  `Agent::last_trace()` also exposes a failed run. Prompts, tool arguments, tool
  results, and messages are never copied into the trace. Model- or
  provider-supplied labels are truncated to 128 characters and codes to 64, so
  an adversarial response cannot grow the trace without bound (ADR-0060).
- `Agent::run_with_checkpoint` and `run_with_events_and_checkpoint` persist an
  `AgentState` after every complete tool batch; `Agent::resume` and
  `resume_with_events` validate the provider, model, system prompt, counters,
  usage consistency, and message sequence before continuing. State files are
  strict JSON, bounded at 4 MiB, and written through a unique `create_new`
  temporary file with mode
  `0600` on Unix before an atomic rename. A completed batch
  is never re-executed, and a checkpoint is skipped once the step limit is
  exhausted so the last resumable state is preserved. A crash during a batch can
  repeat that batch, so tools with side effects should be idempotent. The file
  contains the full conversation and is therefore sensitive. See
  `AGENT_STATE.md`.
- No shell tool is enabled by default. A shell tool, if ever added, requires an
  explicit capability and approval.

## Observability

- Metrics are off by default.
- When enabled, record provider, model, latency, token counts, finish reason,
  error code, retry count, cache hit, and tool name. `retry_count` is populated
  by the retry decorator; extraction accumulates retries across repair attempts.
- Prompt and response payloads are never recorded unless a separate
  `capture_payloads` opt-in is set; that mode prints a warning.
- JSONL is the first sink; OpenTelemetry is a later adapter.

## Failure model

| Failure | Behavior |
| --- | --- |
| Network disabled | `AI_E_NETWORK_DISABLED` with the exact flag to enable |
| Endpoint unreachable | `AI_E_CONNECT`; not automatically retried, with a reachability hint |
| HTTP 401/403 | `AI_E_AUTH`; never echo the key and never retry |
| HTTP 429 | `AI_E_RATE_LIMIT`; retried under the bounded policy, honoring `Retry-After` |
| HTTP 500–599 | `AI_E_PROVIDER`; retried under the bounded policy, honoring `Retry-After` |
| Timeout | `AI_E_TIMEOUT`; retryable under the bounded policy |
| Unsupported parameter | `AI_E_UNSUPPORTED` naming the parameter and provider |
| Invalid JSON | `AI_E_JSON` with byte offset |
| Schema mismatch | `AI_E_SCHEMA` with the failing path |
| Budget exhausted | `AI_E_BUDGET` naming the limit; retries stop |
| Tool denied | `AI_E_CAPABILITY` naming the missing capability |
| Agent step limit | `AI_E_STEPS` with partial state |
| Repeated agent tool batch | `AI_E_LOOP` when one batch exceeds `max_repeated_tool_batches` inside the recent-batch window |
| Oversized tool result | `AI_E_RESPONSE_TOO_LARGE`; the result is replaced by an error message before entering the conversation |
| Inconsistent provider usage | `AI_E_PROVIDER` when `total_tokens` understates reported prompt and completion tokens |
| Checkpoint mismatch | `AI_E_INVALID_REQUEST` naming the provider, model, or prompt mismatch |
| Grounding requirement failure | `AI_E_GROUNDING` when `--require-citations` rejects an incomplete, uncited, or partially verified answer |
| Checkpoint I/O or format | `AI_E_IO` for filesystem failures; `AI_E_JSON` or `AI_E_INVALID_REQUEST` for malformed or oversized state |
| Stream cancelled | `AI_E_CANCELLED`; not retried, no further tools execute |

On the HTTPS path, system `curl` exit code 28 (operation timeout) maps to
retryable `AI_E_TIMEOUT`; other transport failures such as exit 7 remain
`AI_E_CONNECT`. Both buffered and streaming requests share this mapping
(T-068).

## Provider retries

`ai/retry.rs` provides a provider-neutral `RetryingProvider` decorator and a
`RetryPolicy`. The CLI wraps the OpenAI-compatible adapter once, so chat,
streaming chat, model listing, embeddings, and RAG embedding batches share the
same rules.

- Default 2 retries after the initial attempt; hard ceiling 8. `--retries 0`
  disables automatic retries.
- Backoff is 250 ms, 500 ms, 1 s, 2 s, then capped at 4 s. No jitter is added;
  the behavior is deterministic and testable.
- Only `AiError::retryable` errors are retried. Authentication, configuration,
  validation, capability, schema, budget, cancellation, and format errors return
  immediately. `AI_E_CONNECT` is not retried.
- `Retry-After` is parsed only in integer seconds, capped at 60 s. If the
  requested delay exceeds the 4 s policy ceiling, the retry stops rather than
  retrying earlier than the server requested. A digit string too large for
  `u64` is treated as the maximum delay, not as malformed. HTTP-date values
  fall back to exponential backoff.
- A retry delay that cannot fit the remaining wall-clock budget stops the
  retry loop before sleeping and returns `AI_E_BUDGET`. Backoff therefore
  cannot overrun an agent deadline; the failed attempt is not counted as a
  retry.
- A streaming call is retried only before the first streamed event (text or
  tool-call delta). After any event, the error is returned so output is never
  duplicated and a tool call is never executed twice.
- For chat, streaming, and embedding calls the decorator checks the caller's
  wall-clock budget before and after each backoff. Token budgets are checked by
  the provider before each attempt and recorded only on success. Model listing
  has no budget parameter but is still bounded by the retry policy.
- `Provider::last_retry_count()` and the metric `retry_count` field report
  retries from the most recent call; structured extraction accumulates them
  across repair attempts.
- Configuration: `VANTYX_AI_RETRIES` or `--retries <n>`; values above 8 are
  rejected by the CLI and clamped by the environment parser.

See [ADR-0058](../decisions/ADR-0058-bounded-provider-retries.md).

## Testing strategy

- Unit tests for JSON, SSE, token estimation, vector math, BM25, schemas, and
  budgets.
- Embedding tests cover deterministic normalized vectors, batch limits, cache
  hits/misses/eviction/deduplication, loopback `/v1/embeddings`, response index
  and dimension validation, and unsupported-provider errors.
- Deterministic mock/echo providers for chat, tools, and failure injection.
  Streaming is covered by OpenAI-compatible stub transports, a loopback SSE CLI
  test, HTTP content-length/chunked/close-delimited tests, and an HTTP/HTTPS
  smoke script; no provider streams through an unverified path.
- A loopback HTTP test server for the OpenAI-compatible adapter; no internet.
- Retry tests cover 429/5xx recovery, exhausted limits, non-retryable 401,
  `Retry-After` parsing and ceiling behavior, disabled retries, wall-clock
  budget stops, model-list and embedding retries, and a partial stream that must
  not be retried.
- Agent tests cover tool execution, denial, invalid arguments, step limits,
  cancellation, metadata-only traces that exclude prompts and tool payloads,
  checkpoint round-trips with `0600` persistence, resume without repeating a
  completed tool batch, provider/model/prompt mismatch rejection, malformed and
  oversized state rejection, seeded budget enforcement, and preservation of the
  last resumable checkpoint at the step limit.
- Security tests for denied capabilities, secret redaction, oversized responses,
  timeouts, and prompt-injection labels.
- Request-validation tests cover message roles, tool-result linkage, duplicate
  tool-call ids, media URL schemes and MIME types, base64 payloads, image
  `detail` values, and part/message/total size caps. The OpenAI adapter test
  proves image, audio, and video capability rejection returns
  `AI_E_UNSUPPORTED`.
- No test requires a real model or API key. Live tests are opt-in and documented.

## What is deliberately not in this layer

- Model weight loading or GPU kernels.
- A universal tokenizer claim.
- Autonomous multi-agent orchestration.
- Automatic model downloads.
- Language syntax changes before async and a standard library exist.
- Claims of sandboxing that the host cannot enforce.

## Language integration gate

A future `from ai import Client` requires:

1. T-013 modules and imports.
2. T-017 async/await and cancellation.
3. A standard-library packaging story (T-019/T-020).
4. Typed error propagation (`Result`/`?`, T-016).
5. A native or interpreter bridge with resource limits.

Until then, the host API and CLI are the supported surface. This is a deliberate
boundary, not an oversight.
