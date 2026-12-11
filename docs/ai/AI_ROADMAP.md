# AI Roadmap

Status: AI-0 and AI-1 complete; AI-2 compatible adapters implemented and the
cloud path verified live on 2026-11-24, with bounded provider retries,
strict provider response validation, metadata-only agent traces, and
checkpoint persistence/resume added on 2026-11-28; local-model evidence remains
blocked; AI-3 structured extraction, streamed text chat, cancellable streams,
and bounded streamed tool-call assembly complete, with opt-in streamed agent
turns (an interactive CLI cancellation keybinding is open; cloud live evidence
recorded); AI-4 host-side embeddings, retrieval, citations,
evaluation, MMR diversity reranking, structured source/extension filtering,
opt-in exact-text result deduplication, and grounded answers with verified
citation targets and exact quotes complete; AI-6 request-side multimodal
validation, media limits, and capability rejection are implemented offline (no
live multimodal backend is verified); an explicit manifest-driven model cache
with SHA-256/size verification, format inspection, offline verification, and
validated removal is implemented (no model has been downloaded from the public
internet or executed)
Date: 2026-11-28
Related: `AI_ARCHITECTURE.md`, `AI_RESEARCH.md`, `AI_SECURITY.md`,
`RESEARCH/HISTORICAL_REQUIREMENTS_AUDIT.md`

## Principles

- Ship only what runs, is tested, and is documented.
- Keep the compiler dependency-free; AI lives at the host boundary first.
- Local-first and privacy-preserving by default.
- No automatic downloads, no unbounded agents, no fake GPU claims.
- Every performance statement has a methodology and raw data.
- Every phase has an exit gate; do not skip ahead to demos.

## Phase AI-0 — Research and architecture ✅

- [x] Historical requirement audit.
- [x] Naming audit and rename decision.
- [x] Current ecosystem research with primary sources.
- [x] Architecture and security model.
- [x] Dependency decision: zero-dep host foundation, HTTP boundary first.
- [x] Roadmap and acceptance gates.

Exit gate: documents exist, decisions are explicit, and no feature is claimed.

## Phase AI-1 — Offline foundation ✅

Implemented in `src/ai/`:

- [x] Strict JSON value, parser, writer (depth/size limits, no duplicate keys).
- [x] Provider trait, request/response types, capabilities, stable errors.
- [x] Mock and echo providers with deterministic responses and failure injection.
- [x] Token estimate and deterministic budget.
- [x] Embedding vector math, normalization, cosine/dot with `f64`
      accumulation so large finite values cannot overflow into NaN scores.
- [x] In-memory vector index.
- [x] BM25 lexical retrieval with one inverse-document-frequency pass per
      query term; measured 8,052 ms → 14.3 ms per query at 2,000 synthetic
      documents (`benchmarks/ai/results/bm25-2026-11-28.txt`).
- [x] JSON Schema subset validation.
- [x] Tool registry with capabilities and allowlists.
- [x] Bounded agent loop with cancellation.
- [x] Metrics sink (off by default, redacted).
- [x] CLI: `vantyx ai providers`, `vantyx ai doctor`, `vantyx ai chat --provider mock`.
- [x] Unit and integration tests; no network required.

Verification (2026-11-23): `cargo test` passed offline with 357 tests (218
library unit + 11 CLI unit + 20 AI integration + 41 end-to-end + 67 native);
`cargo clippy --all-targets -- -D warnings` was clean. Mock chat, echo chat,
stdin prompts, JSON output, metrics redaction, denied tool capabilities,
cancellation, and a loopback OpenAI-compatible round trip run end-to-end.

Exit gate: met. `cargo test` passes offline; a mock chat and a bounded tool loop
run end-to-end; security tests cover denied capabilities and redaction.

## Phase AI-2 — Local and cloud providers 🚧

- [x] OpenAI-compatible adapter (chat, model list, usage; streaming text via
      AI-3).
- [x] Provider response validation: non-streamed tool calls require unique
      non-empty ids and names, valid JSON arguments, bounded id/name/argument
      sizes, and at least one call when `finish_reason` is `tool_calls`;
      malformed calls are a provider error instead of being silently dropped or
      given synthesized ids. Reported usage must not understate
      `prompt_tokens + completion_tokens`, for chat, streamed chat, and
      embeddings. Per-request timeouts can only shorten the transport limit,
      and HTTPS responses, buffered and streamed, preserve status and headers
      while skipping interim 1xx blocks and proxy CONNECT preambles;
      `Retry-After` is preserved.
- [x] llama.cpp/LM Studio and Ollama compatibility through the same
      OpenAI-compatible endpoint path.
- [x] Explicit `--allow-network`; loopback default.
- [x] Environment resolution for provider, model, endpoint, key variable,
      timeout, and response size.
- [x] `vantyx ai models` and `vantyx ai doctor` against a compatible endpoint.
- [x] Live cloud OpenAI-compatible verification on 2026-11-24: model discovery,
      chat, streaming, validated extraction, 768-dimension embeddings, semantic
      RAG/search, and retrieval evaluation against Gemini; 401/429/timeout
      paths covered by `tools/ai_failure_harness.py`; evidence in
      `docs/ai/LIVE_VERIFICATION.md` and
      `docs/ai/live-evidence-2026-11-24.json`.
- [ ] Live local-model verification against Ollama, llama.cpp, or LM Studio;
      no server or model is installed in this environment.
- [ ] Ollama native adapter and model discovery beyond the compatible endpoint.
- [ ] Config file and keyring adapter (environment variables only today).
- [x] `vantyx ai inspect <file>` for local GGUF v2/v3 and Safetensors headers:
      tensor/parameter counts, architecture and quantization metadata, tensor
      range validation, dtype histogram, and streaming SHA-256 provenance; no
      weight loading, model execution, or network access.
- [x] Safetensors shard-index aggregation: `inspect` validates a
      `*.safetensors.index.json` weight map against every referenced shard
      header, rejects missing, extra, duplicate, escaping, or non-Safetensors
      shards, and reports aggregate counts, dtypes, per-shard digests, and a
      `total_size` warning when the index metadata disagrees.
- [x] `vantyx ai dataset <file>` for JSONL validation: one top-level object per
      non-blank line, BOM/CRLF tolerance, 256 MiB file and 16 MiB line caps,
      sorted field/type histograms, numbered invalid lines, and streamed
      SHA-256 provenance.
- [x] Optional `--schema <file>` validation against the supported JSON Schema
      subset, with a 16 MiB schema cap, a shape preflight, numbered violations,
      and exit `1` for schema-invalid records; no full JSON Schema.
- [x] Deterministic train/held-out splits: `vantyx ai split` assigns records
      by a seeded content hash, validates first, never overwrites, and reports
      actual counts and output digests.
- [x] Label-stratified splits: `vantyx ai split --stratify <field>` groups
      records by a top-level scalar label, assigns exact per-label counts under
      a 64 MiB/1,000,000-record/1,000-label/1,024-byte cap, preserves input
      order, reports per-label counts, and retains the deterministic non-empty
      fallback. Multiple fields, weights, and token-aware balancing remain
      future work.
- [x] Exact duplicate-record removal: `vantyx ai dedup` validates first, keeps
      the first occurrence in input order, uses a domain-separated SHA-256
      digest, never overwrites, caps the in-memory digest set at 1,000,000
      distinct records, and reports input/output provenance. Canonical JSON
      identity, near-duplicate detection, and tokenizer-aware counts remain
      future work.
- [x] Deterministic seeded shuffle: `vantyx ai shuffle` validates first, orders
      records by a domain-separated SHA-256 of the seed and record bytes, never
      overwrites, holds the dataset in memory under a 64 MiB input cap and a
      1,000,000-record cap, and reports input/output provenance. A PRNG shuffle
      and external-memory sorting remain future work.
- [x] `vantyx ai pull`, `verify`, and `remove` with integrity and license
      display: `pull` requires an explicit `vantyx.model-manifest.v1` JSON file
      with a source, license, and a byte size plus SHA-256 for every file. It
      streams over the bounded HTTP transport, rejects paths outside the cache,
      verifies size and digest, requires a GGUF/Safetensors format that matches
      the file extension, installs atomically, and never executes model code.
      `verify` re-hashes an installed entry offline; `remove` deletes only a
      validated cache entry. Default cap 32 GiB, hard cap 64 GiB, sequential
      downloads, no resume, no archive extraction, and no tokenizer/config JSON
      files. See `MODEL_MANAGEMENT.md`.
- [x] Live tests, opt-in and documented (`tools/live_ai_check.py`); no keys
      in CI.
- [x] Bounded, provider-neutral retries for chat, streaming, model listing, and
      embeddings: default 2, hard max 8, deterministic exponential backoff,
      integer-seconds `Retry-After` with a 4 s policy ceiling, wall-clock budget
      checks, and a populated metric `retry_count` (ADR-0058).

Exit gate: one real local model and one cloud provider complete a chat with
recorded evidence; failure paths (401, 429, timeout) are tested. The cloud half
is met: a real OpenAI-compatible provider completed chat, streaming, validated
extraction, embeddings, RAG, and retrieval evaluation on 2026-11-24, and the
failure paths have a reproducible loopback harness. A re-verification at 20:59Z
passed all 21 live checks. The local half remains `BLOCKED` because no inference
server or model is installed. An earlier cloud retry from this environment was
rejected with HTTP 400 `User location is not supported`, and one re-run hit a
transient 503, so continuous cloud access is not claimed.

## Phase AI-3 — Streaming and structured output 🚧

- [x] Incremental SSE parser with size limits and UTF-8 carry across chunks.
- [x] Streaming text deltas in the provider, HTTP transport, and CLI
      (`vantyx ai chat --stream`); loopback and HTTPS protocol tests.
- [x] Retry-safe streaming: bounded retries before the first delta, and no
      retry after output has been delivered (ADR-0058).
- [x] Bounded streamed tool-call assembly: provider-neutral text/tool-call
      events, fragmented argument accumulation by index, strict id/name
      consistency, complete-JSON validation at finish, and hard limits (8
      calls, 64 KiB per call, 256 KiB total, 4096 frames). Nothing is executed
      by the assembler; incomplete arguments are `AI_E_PROVIDER`.
- [x] Cancellable streaming: a shared `CancellationToken` checked before and
      after every call, between SSE frames in the OpenAI-compatible adapter,
      and before every retry; cancellation is never retried.
- [x] Optional agent streaming: `AgentConfig::stream` and
      `Agent::run_with_events` forward provider events while the loop executes
      only fully assembled calls; a cancelled stream executes no further tool.
- [ ] Interactive cancellation keybinding for streamed CLI output.
- [x] JSON Schema subset validation.
- [x] Typed extraction pipeline and `vantyx ai extract` command.
- [ ] Server-native constrained decoding when advertised.
- [x] Bounded repair retries with validation paths; the echoed invalid output
      is capped at 8 KiB and truncated only at a UTF-8 character boundary.
- [x] Token accounting and request limits (estimates and provider-reported
      usage; budgets enforce steps, tools, and tokens).

Exit gate: streamed output matches non-streamed content; invalid JSON is rejected
with a path; a repair retry is bounded and observable. Streamed text,
bounded tool-call assembly, cancellation, and optional agent streaming are
implemented and tested offline; live cloud chat and streaming were verified on
2026-11-24 (T-067) and re-verified at 20:59Z with 21/21 checks. An interactive
CLI cancellation keybinding and local-model evidence remain open.

## Phase AI-4 — Embeddings and retrieval ✅ (host-side; follow-ups open)

- [x] Embedding provider interface (offline hash and OpenAI-compatible
      `/v1/embeddings`; ADR-0017).
- [x] Batch embeddings and bounded FIFO cache with batch deduplication.
- [x] In-memory vector index with deletion and cosine search.
- [x] BM25 lexical retrieval with one document-frequency pass per query term.
- [x] Strict-JSON index persistence with atomic replacement and 0600 Unix mode
      (ADR-0018).
- [x] BM25 + cosine hybrid fusion using reciprocal-rank fusion.
- [x] Document ingestion for text, Markdown, and code, with hidden/symlink/VCS
      skipping and size/count limits.
- [x] Stable line-cited chunks with overlap and pathological-line handling.
- [x] Citations on every hit; no answer-grounding claim.
- [x] Retrieval evaluation: recall@k, precision@k, MRR, binary NDCG@k, and
      per-query hits.
- [x] Structured source filtering before top-k: an included prefix, an
      excluded prefix, and a bounded case-insensitive extension allowlist
      (`SearchFilter`; `--source-prefix`, `--exclude-prefix`, `--ext`).
- [x] Incremental semantic re-indexing with stable-chunk vector reuse,
      deletion pruning, and an explicit empty-index representation (ADR-0024).
- [x] Deterministic MMR diversity reranking with exact-duplicate suppression
      and cosine/Jaccard similarity (`--diverse`, ADR-0025).
- [x] Opt-in exact-text deduplication over the whole ranked index
      (`--dedup` for `search` and `ask`): keeps the highest-ranked copy so top-k
      can still fill even when duplicates dominate the top, and reports the flag
      in JSON. Near duplicates, paraphrases, and semantic redundancy are not
      detected.
- [ ] Arbitrary key/value metadata fields and measured reranking quality.
- [ ] Licensed multi-document corpus; latency and memory measurements.
- [x] Grounded answers with numbered sources: citation-marker resolution,
      exact-quote verification, uncited-sentence detection, `--require-citations`,
      and an offline `vantyx ai ask` path. Semantic entailment, confidence, and
      answer-quality measurement remain open; see `GROUNDED_GENERATION.md`.

Evidence (2026-11-24): the full gate passes 507 tests (the 469-test T-057 gate
plus twenty-two language I/O tests from T-058–T-060, ten rename/copy tests
from T-061, and six lexical path tests from T-062), including deterministic
hash embeddings, batch limits, cache hits/eviction/deduplication, loopback
`/v1/embeddings`, `vantyx ai embed` JSON/stdin/error paths, RAG unit tests, and
offline CLI integration tests. A manual run indexed three Markdown documents
with the hash provider at 32 dimensions and returned `rust.md:1-4` as the top
hybrid hit for "memory safety"; a one-query fixture scored recall@2 = 1.0 and
MRR = 1.0. `benchmarks/rag.py` indexed 200 generated Markdown documents (600
chunks) at 64 hash dimensions: index median 43.482 ms, hybrid search median
27.175 ms, MMR diverse search median 28.292 ms with 10 hits and 0 duplicate
texts, index 1,247,300 bytes. The hash provider is lexical and is not a trained
semantic model; a live cloud embedding model was exercised on 2026-11-24
(T-067) and re-verified at 20:59Z, while local trained embedding-model
verification and measured retrieval-quality gains remain open.

Exit gate: met for retrieval and citation bookkeeping. A local fixture produces
reproducible retrieval metrics and every hit carries source and line citations.
`--dedup` suppresses exact duplicate chunk text before truncation; near-duplicate
detection is not implemented. `vantyx ai ask` can generate an answer, resolve
every supplied citation number, verify exact quotes, and flag long uncited
sentences. It does not prove entailment, does not score confidence, and has not
been evaluated for answer quality on a licensed corpus.

## Phase AI-5 — Tools and agents 🚧

- [x] Typed tool schemas and argument validation.
- [x] Capability policy, path roots, host allowlists.
- [x] Approval policy for write, shell, and network capabilities.
- [x] Agent loop, cancellation flag, and step/tool/token/time limits.
- [x] Agent execution guardrails: provider tool calls are validated before any
      tool runs, repeated identical tool batches stop with `AI_E_LOOP` when one
      batch exceeds `AgentConfig::max_repeated_tool_batches` inside a bounded
      recent-batch window (alternating cycles included), and a tool result
      above 256 KiB
      is replaced by an explicit `AI_E_RESPONSE_TOO_LARGE` error instead of
      entering the conversation. `AgentConfig::request_timeout` bounds each
      provider request and is clamped to the remaining wall-clock budget.
- [x] Strict shared response framing for buffered and streamed transport:
      ambiguous `Transfer-Encoding`/`Content-Length`, conflicting lengths,
      unsupported codings, malformed chunk sizes, and truncated chunk trailers
      are rejected; plaintext HTTP connects only to resolved loopback
      addresses; transport timeouts are capped at 3600 s.
- [x] Optional streamed agent turns: `AgentConfig::stream` uses the
      cancellable provider event API, `Agent::run_with_events` forwards events,
      and the loop executes only fully assembled calls. Cancellation before or
      during a stream stops the run without executing another tool.
- [x] Metadata-only agent traces: per-step provider and tool events plus a
      terminal error code on `AgentResult.trace` and `Agent::last_trace()`, with
      no prompts, arguments, results, or messages copied into the trace and
      bounded model-controlled labels (ADR-0060).
- [x] Agent persistence and resume: `Agent::run_with_checkpoint` saves a
      strict-JSON `AgentState` after every complete tool batch, atomically with
      mode `0600` on Unix; `Agent::resume` validates the provider, model, system
      prompt, counters, and message/tool-result sequence, seeds the budget from
      stored usage, and never repeats a completed batch. A checkpoint is skipped
      once the step limit is exhausted, preserving the last resumable state.
      State is capped at 4 MiB, 1024 messages, and 4096 trace events. A crash
      during a batch can repeat that batch; the final answer is not checkpointed.
      See `AGENT_STATE.md`.
- [x] Tool-call error mapping and redacted metrics.
- [x] Capability-denial and untrusted-output tests (a dedicated
      prompt-injection corpus is still open).
- [ ] Write, shell, and network tools (no such tools ship yet).

Exit gate: an agent completes a multi-step task within limits; a malicious
retrieved document cannot invoke a denied tool; cancellation is deterministic.
Checkpoint persistence and resume are implemented offline with strict
validation, atomic `0600` writes, and no replay of a completed tool batch.
Verification (2026-11-29): the full suite passed with 1001 tests (607 library
unit + 16 CLI unit + 67 AI integration + 145 end-to-end + 166 native), with
`cargo clippy --all-targets -- -D warnings` and `cargo fmt --check --all`
clean. The guardrails, provider validation, HTTPS header parsing, BM25 change,
file-tool boundary, chunk-size cap, strict chunked framing and trailer
rejection, decimal-only `Content-Length` validation, resolved-address loopback
enforcement, alternating tool-batch detection, on-demand MMR similarity,
truncated-stream rejection, oversized `Retry-After` handling, deadline-aware
retry backoff, streamed `tool_calls`/no-call parity, case-insensitive bearer
redaction, and incomplete grounded-answer rejection
were exercised offline with scripted and loopback fixtures; no local model is
installed.

## Phase AI-6 — Multimodal

- [x] Typed text and image content parts in the provider protocol.
- [ ] Audio and video content parts: typed `AudioUrl`/`VideoUrl` variants exist,
      but no verified provider path ships. The OpenAI-compatible adapter rejects
      video unconditionally and accepts audio only when `audio_input` is enabled
      explicitly.
- [x] Size/format validation and resource limits: provider-neutral chat-request
      validation accepts `https`, `http`, or base64 `data` URLs only, checks
      media MIME types and base64 payload shape, restricts image `detail`, and
      caps parts, messages, text, URLs, and total content. It does not fetch or
      decode media. See `MULTIMODAL_REQUESTS.md`.
- [x] Capability checks per model: the OpenAI-compatible adapter rejects image
      content without `vision`, audio without `audio_input`, and video always;
      the mock provider advertises no vision. This is provider-capability
      granularity, not per-model probing.
- [ ] Image understanding example; audio transcription example when a backend is
      available.
- [x] Clear "not supported by this model" errors: capability mismatches return
      `AI_E_UNSUPPORTED` naming the provider and parameter.

Exit gate: at least one real multimodal request works on a verified backend; all
unsupported combinations fail clearly.

## Phase AI-7 — Tensor and numerical foundations

- [ ] Decide build vs integrate (Burn/Candle/tract) with an ADR.
- [ ] Tensor shape/dtype/stride semantics and tests.
- [ ] Matmul, reductions, broadcasting.
- [ ] NaN/inf/overflow/determinism tests.
- [ ] Numerical benchmark vs an established library.

Exit gate: a documented decision, correct semantics, and measured results. No
custom autodiff until the tensor layer is stable.

## Phase AI-8 — GPU and optimization

- [ ] Verify real hardware and a backend that builds and runs tests.
- [ ] Device discovery and selection; CPU fallback.
- [ ] Memory limits and transfers.
- [ ] Quantization, batching, KV/prefix cache where the backend supports it.
- [ ] Reproducible tokens/s, first-token latency, memory, and cost metrics.

Exit gate: hardware-specific evidence. Until then, status is `BLOCKED`, not
"supported".

## Track A dependencies

| AI need | Core dependency | Status |
| --- | --- | --- |
| `from ai import Client` | Modules/imports (T-013) | Complete |
| `await client.generate` | Async (T-017) | Missing |
| Typed errors (`Result`/`?`) | T-016 | Missing |
| Standard library packaging | T-019/T-020 | Missing |
| Native tensor types | Generics/traits, native memory | Missing |
| Secure tool execution | Sandbox design | Missing |

The host API is not blocked by these; language-level syntax is.

## Priority order

1. **P0:** AI-1 foundation, secrets, capability policy, offline tests.
2. **P1:** AI-2 local-model evidence (the cloud path was verified and
   re-verified, but access is not guaranteed), an interactive streaming
   cancellation keybinding, structured output, embeddings, retrieval quality,
   bounded agents.
3. **P1 core:** native reclamation, async design, tuple patterns.
4. **P2:** model manager, retrieval metadata/deduplication and measured
   reranking quality, observability, cross-platform CI.
5. **P3+:** multimodal, MCP, ONNX/GGUF embedding, tensors.
6. **P4:** GPU, autodiff, multi-agent orchestration — only with hardware and
   evidence.

## Non-goals for the first release

- Training foundation models.
- A universal model format.
- A universal tokenizer.
- Automatic model downloads.
- Unbounded autonomous agents.
- A claim of sandboxing.
- GPU support without hardware tests.
- Replacing mature inference engines.

## Tracking

Tasks are recorded in `TASKS.md` under the `AI` prefix. Status claims require an
observed command, a date, and a test or benchmark reference. Documentation alone
is never sufficient.
