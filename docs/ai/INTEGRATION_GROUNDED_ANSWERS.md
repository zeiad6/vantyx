# Integration proposal: grounded answers with citation verification

Date: 2026-11-28
Owner: Agent 02 (AI platform, providers, agents, tools, RAG)
Status: implemented and verified in AI-owned files. Protected status files are
untouched and need the edits in §5. Task ID `T-132` is proposed; renumber if the
core agent or the T-131 proposal claims it first. This proposal is independent
of `INTEGRATION_AGENT_STREAMING.md` (T-130) and
`INTEGRATION_SEARCH_FILTERS.md` (T-131), but the status edits should be applied
in task order.

## 1. What changed

RAG stopped at retrieval. There was no supported way to ask a provider for an
answer, and no check that the answer's citations or quotations actually
referenced retrieved chunks.

The host now exposes grounded answer assembly and verification:

- `build_grounding_messages` numbers retrieved chunks, JSON-escapes their text,
  and enforces a 24 KiB prompt budget.
- `verify_grounded_answer` resolves one-based `[n]` citation markers, checks
  exact quoted spans against cited sources, flags long sentences without a
  citation, and reports a bounded status.
- `vantyx ai ask` wires retrieval, a provider, verification, text/JSON output,
  search filters, scripted offline mock responses, and `--require-citations`.

The module is provider-neutral and adds no dependency. The persisted index
format is unchanged.

## 2. Semantics implemented

- Sources are numbered from 1 in retrieval order. The user payload is JSON, so
  source text cannot break the structure.
- The prompt is capped at 24 KiB. When full chunks do not fit, every source is
  truncated to the same character cap and marked `truncated`; the count is
  reported.
- At most 8 sources, 64 citation markers, 32 checked quotes, a 16 KiB answer,
  a 1 KiB quote, and 16 reported uncited sentences are accepted.
- `[1]` and `[1, 2]` are recognized; markers inside quoted spans are ignored.
  Out-of-range markers are listed as unresolved.
- Quotes shorter than 8 bytes are ignored; checked quotes must match a cited
  source exactly after whitespace normalization.
- A sentence with at least 12 words and no citation marker is reported and makes
  the status `partial`.
- Statuses are `cited`, `partial`, `uncited`, and `not_found`. They describe
  citation bookkeeping and exact quotations, **not** semantic entailment,
  confidence, or truth.
- `not_found` is recognized only when the model uses the required refusal
  sentence; it is model-reported absence.
- `--require-citations` exits `1` unless the status is `cited` or `not_found`.
- `ask` rejects more than 8 sources, rejects `--system`/`--message` (the
  grounding prompt is fixed), and exits `1` before any provider call when
  retrieval returns no chunks.
- For semantic or hybrid retrieval, query embeddings use the index's recorded
  provider, model, and dimensions; `--provider` selects only the chat provider.
- `ask` metrics record action `ask`, provider, model, timing, usage, finish
  reason, and retries, but never prompts, sources, or answers.

## 3. Implementation

| File | Change |
| --- | --- |
| `src/ai/grounded.rs` | New module: prompt builder, citation/quote verification, uncited-sentence heuristic, limits, 8 unit tests |
| `src/ai/mod.rs` | Module and re-exports |
| `src/ai_cli.rs` | `ask` command, `--require-citations`, usage text, filter JSON helper, misplaced-flag guards |
| `tests/ai.rs` | Scripted-mock and loopback OpenAI integration tests |
| `docs/ai/GROUNDED_GENERATION.md` | New usage, semantics, limits, security, and limitations document |
| `docs/ai/AI_ARCHITECTURE.md` | Status, module map, retrieval flow, grounding contract |
| `docs/ai/AI_ROADMAP.md` | AI-4 status, checklist, exit gate |
| `docs/ai/AI_SECURITY.md` | Grounding trust and prompt-injection notes |

No core, shared, or protected file was modified. No dependency was added.

## 4. Verification

Run on 2026-11-28 on the AI branch working tree:

```text
cargo fmt --check --all                          clean
cargo clippy --all-targets -- -D warnings        clean
python3 tools/check_links.py                     136 links in 218 Markdown files
cargo test                                       878 passed, 0 failed
  493 library unit + 15 CLI unit + 59 AI integration
  + 145 e2e + 166 native
```

The T-132 AI delta is 8 library unit tests and 2 AI integration tests. The rest
of the total is T-128 core work, T-129 streamed tool calls, T-130 cancellable
streams, and T-131 structured retrieval filters.

New tests:

- `src/ai/grounded.rs::prompt_numbers_sources_and_escapes_source_text`
- `src/ai/grounded.rs::prompt_truncates_sources_to_the_byte_budget`
- `src/ai/grounded.rs::verification_resolves_citations_and_exact_quotes`
- `src/ai/grounded.rs::verification_flags_unresolved_citations_and_quotes`
- `src/ai/grounded.rs::verification_flags_long_uncited_sentences`
- `src/ai/grounded.rs::verification_recognizes_the_model_reported_refusal`
- `src/ai/grounded.rs::citation_markers_inside_quotes_are_ignored`
- `src/ai/grounded.rs::grounding_limits_are_enforced`
- `tests/ai.rs::rag_ask_verifies_citations_with_scripted_mock`
- `tests/ai.rs::rag_ask_uses_a_loopback_openai_endpoint`

No answer-quality, entailment, or confidence result is claimed. No licensed
corpus was evaluated.

## 5. Required edits to protected files

These edits are required by repository rule 4 (behavior changes update
`TASKS.md` and `PROJECT_STATUS.md`). They are **not applied** here.

### 5.1 `TASKS.md` — append after the current last task entry

```markdown
### T-132 — Grounded answers with citation verification
- Priority: P1 (AI-4 grounded generation)
- Status: VERIFIED locally on 2026-11-28; commit pending; CI pending
- Description: RAG stopped at retrieval, so there was no supported way to ask a provider for an answer and check that its citations and quotations actually referenced retrieved chunks.
- Acceptance: A provider-neutral grounded prompt with numbered, JSON-escaped sources under a 24 KiB cap; one-based citation-marker resolution; exact whitespace-normalized quote checks against cited sources; long uncited-sentence detection; bounded answer/citation/quote/source limits; `vantyx ai ask` with text and JSON output, scripted mock responses, `--require-citations`, search filters, and index-provider inference for query embeddings; status names that do not claim semantic entailment.
- Dependencies: ADR-0018, ADR-0024, ADR-0025, T-046, T-054, T-057, T-131.
- Implementation: `src/ai/grounded.rs` adds prompt construction and verification; `src/ai/mod.rs` re-exports the API; `src/ai_cli.rs` adds `ask` and `--require-citations`; `tests/ai.rs` adds scripted-mock and loopback tests; `docs/ai/GROUNDED_GENERATION.md` documents semantics and limits.
- Tests: 8 library unit tests and 2 offline AI integration tests.
- Verification: 2026-11-28 — `cargo fmt --check --all`, `cargo clippy --all-targets -- -D warnings`, and the link checker are clean; `cargo test` = 878 passed (493 library unit + 15 CLI unit + 59 AI integration + 145 e2e + 166 native, 0 failed).
- Scope limits: No entailment or NLI check, confidence score, answer-quality benchmark, licensed-corpus evaluation, streaming, or interactive cancellation. Verification is citation bookkeeping; a false claim that cites a real source is not detected. Prompt instructions are not a prompt-injection boundary. A retrieval miss is an error, not a generated refusal. Truncation is reported.
```

### 5.2 `PROJECT_STATUS.md`

(a) In the Phase 6 paragraph, add grounded answers to the AI list. Replace:

```text
BM25, local RAG indexing with hybrid retrieval, structured source/extension filters, citations, and deterministic MMR diversity reranking, retrieval evaluation
```

with:

```text
BM25, local RAG indexing with hybrid retrieval, structured source/extension filters, citations, deterministic MMR diversity reranking, retrieval evaluation, and grounded answers with verified citation targets and exact quotes
```

(b) In the "Last verification" paragraph, update the test-count sentence to the
current full-gate total and append:

```text
T-132 adds `vantyx ai ask`, which builds numbered JSON-escaped source prompts under a 24 KiB cap, resolves `[n]` citation markers, verifies exact quoted spans against cited sources, flags long uncited sentences, supports `--require-citations`, and reports `cited`/`partial`/`uncited`/`not_found` without claiming semantic entailment; its AI delta is 8 library unit tests and 2 AI integration tests, and the rest of the total includes T-128 core work, T-129 streamed tool calls, T-130 cancellable streams, and T-131 structured retrieval filters.
```

(c) In the "AI host" paragraph, replace:

```text
arbitrary metadata filters, cross-source deduplication, measured reranking quality, grounded generation, and a dedicated prompt-injection corpus remain open
```

with:

```text
arbitrary metadata filters, cross-source deduplication, measured reranking quality, semantic entailment checks for grounded answers, and a dedicated prompt-injection corpus remain open
```

(d) In the command list, replace:

```text
- `vantyx ai index`, `vantyx ai search`, and `vantyx ai eval` with offline `hash`/`mock` embeddings, OpenAI-compatible embeddings, `--json`, chunk controls, extension filters, and explicit lexical/semantic/hybrid modes.
```

with:

```text
- `vantyx ai index`, `vantyx ai search`, `vantyx ai ask`, and `vantyx ai eval` with offline `hash`/`mock` embeddings, OpenAI-compatible embeddings, `--json`, chunk controls, extension filters, explicit lexical/semantic/hybrid modes, and citation-verified grounded answers.
```

(e) In the "out of scope" list, replace:

```text
- PDF/HTML/Office ingestion, arbitrary metadata filters, cross-source deduplication, reranking, and grounded answer generation
```

with:

```text
- PDF/HTML/Office ingestion, arbitrary metadata filters, cross-source deduplication, reranking, and semantic entailment checks for grounded answers
```

### 5.3 `README.md`

(a) Add an `ask` example after the MMR search example:

```sh
# Grounded answer with verified citation targets and exact quotes
# (the mock provider is offline; use --provider openai for a real endpoint)
./target/release/vantyx ai ask --index /tmp/vtx-index.json \
  --query "native map hash index" --provider mock \
  --response 'Native maps use a scalar-key hash index [1].' --json
```

(b) Add a limitation bullet after the `--diverse` bullet:

```markdown
- `vantyx ai ask` verifies that citation numbers resolve to retrieved chunks and
  that exact quoted spans occur in a cited source, and flags long uncited
  sentences. It does not prove entailment or answer quality; `cited` is not a
  confidence claim.
```

(c) In the known-gaps paragraph, replace:

```text
measured reranking
  quality, and local-model evidence remain open
```

with:

```text
measured reranking
  quality, semantic entailment checks for grounded answers, and local-model
  evidence remain open
```

### 5.4 `ROADMAP.md`

(a) Add a bullet to the implemented AI list:

```markdown
- Grounded answers (`vantyx ai ask`): numbered JSON-escaped sources, citation
  resolution, exact-quote verification, uncited-sentence flags, and
  `--require-citations`; no entailment or confidence claim.
```

(b) Replace priority 4:

```markdown
4. **Grounded generation:** only after retrieval evaluation; cite retrieved
   chunks and explicitly mark ungrounded answers. Do not claim grounding yet.
```

with:

```markdown
4. **Grounded generation quality:** citation bookkeeping and exact-quote checks
   ship; measure answer support and citation correctness on a licensed corpus
   before adding entailment or confidence claims.
```

### 5.5 `AGENTS.md`

Replace the known-gap phrase:

```text
no PDF/HTML/Office ingestion, or grounded
  generation
```

with:

```text
no PDF/HTML/Office ingestion, or semantic
  entailment checks for grounded answers
```

No other known-gap wording changes are required; grounded answer assembly and
citation verification now ship.

## 6. Commit

Suggested commit message:

```text
feat(ai): add grounded answers with citation verification
```

## 7. Coordination notes

- All implementation changes are confined to `src/ai/**`, `src/ai_cli.rs`,
  `tests/ai.rs`, and `docs/ai/**`.
- The new API is additive; no existing signature changed.
- `ask` reuses the T-131 `SearchFilter`; if T-131 is not merged, apply its
  filter changes first or drop the filter fields from `ask`.
- Task ID `T-132` is a proposal. Renumber without changing content if the core
  agent claims it.
