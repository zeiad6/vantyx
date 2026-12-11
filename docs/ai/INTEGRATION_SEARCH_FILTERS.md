# Integration proposal: structured retrieval filters

Date: 2026-11-28
Owner: Agent 02 (AI platform, providers, agents, tools, RAG)
Status: implemented and verified in AI-owned files. Protected status files are
untouched and need the edits in §5. This proposal follows
`INTEGRATION_AGENT_STREAMING.md` (T-130) and does not depend on it.

## 1. What changed

Retrieval supported only a single relative source-prefix filter. Callers could
not exclude generated or vendored trees, and could not restrict a search to a
document type without building a separate index.

The host now exposes `SearchFilter`, a validated query-time selector with:

- an included relative source prefix (`--source-prefix`);
- an excluded relative source prefix (`--exclude-prefix`);
- a case-insensitive extension allowlist (`--ext`, repeatable or comma-
  separated).

Filters apply to lexical, semantic, hybrid, and MMR-diverse search. A filtered
search ranks the whole index before truncation, so a narrow filter can still
fill `top-k` when enough chunks match. The persisted index format is unchanged;
filters are evaluated against stored chunk sources at query time.

## 2. Semantics implemented

- `SearchFilter` validates before ranking: prefixes are non-empty, at most
  1,024 bytes, and free of control characters; at most 16 extensions are
  accepted, each 1–16 alphanumeric bytes after trimming whitespace and leading
  dots and lowercasing.
- Included and excluded prefixes are literal byte prefixes on the relative
  source path, matching the existing `--source-prefix` behavior. An excluded
  prefix wins when both match.
- Extension matching uses the final path segment, ignores a leading dot in the
  filter, and compares case-insensitively. A source without an extension does
  not match an extension filter.
- Unfiltered, non-diverse, non-deduplicated search keeps the existing bounded
  result pool. A filtered, diverse, or deduplicated search ranks all chunks
  first; diversity reranking still suppresses identical trimmed chunk text.
- Filters are metadata selectors, not an access-control boundary. Index
  ingestion confinement remains the filesystem boundary.
- `search`, `search_with_source`, and `search_with_source_diverse` keep their
  signatures and delegate to the new filter-aware methods. `RagIndex::search`
  is unchanged for evaluation callers.

## 3. Implementation

| File | Change |
| --- | --- |
| `src/ai/rag.rs` | `SearchFilter`, compiled filter, prefix/extension validation, filter-aware search methods, four unit tests |
| `src/ai/mod.rs` | Re-exports `SearchFilter` and the filter limits |
| `src/ai_cli.rs` | `--exclude-prefix`, search use of `--ext`, filter validation before embedding, JSON `filters` block, command guard |
| `tests/ai.rs` | Extended the offline RAG CLI test with a `.txt` document, exclusion, extension, JSON-filter, and guard assertions |
| `docs/ai/AI_ARCHITECTURE.md` | Retrieval filter contract and module map |
| `docs/ai/AI_ROADMAP.md` | AI-4 status and checklist |
| `docs/ai/AI_SECURITY.md` | Filter boundary note |

No dependency was added. No core, shared, or protected file was modified. The
index schema version stays `1`.

## 4. Verification

Run on 2026-11-28 on the AI branch working tree:

```text
cargo fmt --check --all                          clean
cargo clippy --all-targets -- -D warnings        clean
cargo test                                       868 passed, 0 failed
  485 library unit + 15 CLI unit + 57 AI integration
  + 145 e2e + 166 native
```

The T-131 AI delta is 4 library unit tests. The offline CLI RAG test was
extended in place rather than duplicated, so the integration count is
unchanged. The rest of the total is T-128 core work, T-129 streamed tool calls,
and T-130 cancellable streams.

New tests:

- `src/ai/rag.rs::structured_filters_select_by_extension_and_exclusion`
  (case-insensitive `.MD`, leading-dot normalization, exclusion, include
  prefix, no-match extension).
- `src/ai/rag.rs::filters_rank_the_whole_index_before_truncation` (a filtered
  top-ranked chunk cannot consume the only top-k slot).
- `src/ai/rag.rs::search_filters_reject_invalid_values` (empty, oversized, and
  control-character prefixes; empty, spaced, oversized, and excessive
  extensions).
- `src/ai/rag.rs::filtered_diverse_search_keeps_filters_and_reranking`.
- `tests/ai.rs::rag_index_search_and_eval_are_offline_and_cited` now covers
  `--exclude-prefix`, `--ext`, the JSON `filters` object, and the index-command
  guard.

No retrieval-quality improvement is claimed. The change adds selection, not a
better ranking function, and no licensed corpus was evaluated.

## 5. Required edits to protected files

These edits are required by repository rule 4 (behavior changes update
`TASKS.md` and `PROJECT_STATUS.md`). They are **not applied** here. Task ID
`T-131` is proposed; if Agent 01 claims it first, renumber this entry. The
status files may have advanced since this proposal; apply the intent against
their current text.

### 5.1 `TASKS.md` — append after the current last task entry

```markdown
### T-131 — Structured retrieval filters
- Priority: P1 (AI-4 retrieval quality)
- Status: VERIFIED locally on 2026-11-28; commit pending; CI pending
- Description: Retrieval supported only an included source prefix, so callers could not exclude vendored trees or restrict a search to one document type without rebuilding the index.
- Acceptance: A validated query-time filter with included prefix, excluded prefix, and a bounded case-insensitive extension allowlist; applied to lexical, semantic, hybrid, and MMR-diverse search; filtered searches rank the whole index before top-k; the persisted index format is unchanged; filters are documented as metadata selectors rather than authorization.
- Dependencies: ADR-0018, ADR-0024, ADR-0025, T-046, T-054, T-057.
- Implementation: `src/ai/rag.rs` adds `SearchFilter`, prefix and extension validation, a compiled matcher, and filter-aware search methods; `src/ai/mod.rs` re-exports the type and limits; `src/ai_cli.rs` adds `--exclude-prefix`, applies `--ext` to search, validates before embedding, reports filters in JSON, and rejects the flag outside search.
- Tests: 4 new library unit tests plus an extended offline CLI RAG test.
- Verification: 2026-11-28 — `cargo fmt --check --all` and `cargo clippy --all-targets -- -D warnings` clean; `cargo test` = 868 passed (485 library unit + 15 CLI unit + 57 AI integration + 145 e2e + 166 native, 0 failed). The T-131 delta is 4 library unit tests.
- Scope limits: Filters select by relative path prefix and extension only. There are no arbitrary key/value metadata fields, glob patterns, source-trust labels, or cross-source deduplication, and retrieval evaluation still runs unfiltered. Filtered searches scan the whole index, so a narrow filter costs more than an unfiltered top-k search. No retrieval-quality improvement or licensed-corpus evaluation is claimed.
```

### 5.2 `PROJECT_STATUS.md`

(a) In the Phase 6 paragraph (currently line 19), replace:

```text
BM25, local RAG indexing with hybrid retrieval, citations, and deterministic MMR diversity reranking, retrieval evaluation
```

with:

```text
BM25, local RAG indexing with hybrid retrieval, structured source/extension filters, citations, and deterministic MMR diversity reranking, retrieval evaluation
```

(b) In the "Last verification" paragraph, update the test-count sentence to
the current full-gate total and append:

```text
T-131 adds validated query-time source filters (included prefix, excluded prefix, and a bounded case-insensitive extension allowlist) across lexical, semantic, hybrid, and MMR-diverse search, with `--exclude-prefix` and search-time `--ext` in the CLI; its AI delta is 4 library unit tests, and the rest of the total includes T-128 core work, T-129 streamed tool calls, and T-130 cancellable streams.
```

### 5.3 `README.md`

Replace the known-gap phrase:

```text
arbitrary metadata filters, cross-source deduplication, measured reranking
```

with:

```text
arbitrary key/value metadata filters, cross-source deduplication, measured reranking
```

### 5.4 `ROADMAP.md`

Replace the priority-3 line:

```markdown
3. **Retrieval quality:** arbitrary metadata filters (source-prefix filtering
   ships), cross-source deduplication, measured reranking quality (MMR
```

with:

```markdown
3. **Retrieval quality:** arbitrary key/value metadata filters (included,
   excluded, and extension filtering ships), cross-source deduplication,
   measured reranking quality (MMR
```

### 5.5 `AGENTS.md`

No edit is required: the known-gaps list does not mention metadata filters.
If the coordinator adds one, describe them as arbitrary key/value metadata
filters rather than source filters, which now ship.

## 6. Commit

Suggested commit message:

```text
feat(rag): add structured source and extension filters
```

## 7. Coordination notes

- All implementation changes are confined to `src/ai/**`, `src/ai_cli.rs`,
  `tests/ai.rs`, and `docs/ai/**`.
- `SearchFilter` is additive; existing search signatures are preserved.
- The CLI reuses `--ext`, which already existed for ingestion, and adds only
  `--exclude-prefix`.
- Task ID `T-131` is a proposal. If the core agent claims it, renumber without
  changing the content.
