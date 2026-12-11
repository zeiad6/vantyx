# Integration proposal: exact-text retrieval deduplication

Date: 2026-11-28
Owner: Agent 02 (AI platform, providers, agents, tools, RAG)
Status: implemented and verified in AI-owned files. Protected status files are
untouched and need the edits in §5. Task ID `T-133` is proposed; renumber if the
core agent or another AI proposal claims it first. Apply after the T-131 filter
proposal and the T-132 grounded-answer proposal so the status wording composes.

## 1. What changed

Default retrieval could return several chunks with identical text from different
sources, consuming `--top-k` slots without adding information. MMR already
suppressed exact duplicates as a side effect, but there was no way to request
that suppression without diversity reranking.

The host now exposes opt-in exact-text deduplication:

- `RagIndex::search_dedup` and `RagIndex::search_with_filter_dedup` rank the
  whole index, suppress chunks whose trimmed text is identical, keep the
  highest-ranked copy, then truncate to the requested limit.
- `vantyx ai search --dedup` reports `dedup: true` in JSON and prints
  `dedup: exact-text` in text output.
- `vantyx ai ask --dedup` applies the same suppression before building the
  grounded prompt, so duplicate sources cannot consume the eight-source cap.
- `index` and `eval` reject `--dedup`; existing search behavior is unchanged
  when the flag is absent.

No dependency was added and the persisted index format is unchanged.

## 2. Semantics implemented

- The deduplication key is the chunk text after trimming leading and trailing
  whitespace. Internal whitespace, case, and punctuation are significant.
- Candidates are ordered by the existing lexical, semantic, or hybrid ranking.
  The first occurrence of a key is kept, so the highest-ranked copy survives and
  citations point at that copy.
- Deduplication ranks the whole index before truncation, so a duplicate-heavy
  top cannot starve the result even when the unique chunks rank below a fixed
  candidate-pool cutoff. MMR then bounds only its own similarity work by
  `clamp(top_k * 4, 20, MAX_TOP_K)` after deduplication.
- `--dedup` is exact-text matching only. It does not detect near-duplicates,
  paraphrases, translations, or semantic redundancy.
- `--diverse` already performs the same suppression and MMR reranking; when both
  flags are present, MMR runs and JSON reports both `rerank: "mmr"` and
  `dedup: true`.
- `--dedup` composes with `--source-prefix`, `--exclude-prefix`, `--ext`, and
  every search mode. It changes neither scores nor citation line ranges.

## 3. Implementation

| File | Change |
| --- | --- |
| `src/ai/rag.rs` | New `search_dedup` and `search_with_filter_dedup`; whole-index ranking and pre-truncation deduplication in `search_inner`; 1 unit test |
| `src/ai_cli.rs` | `--dedup` flag, usage text, `search`/`ask` dispatch, `index`/`eval` guards, JSON and text reporting, 1 CLI unit test |
| `tests/ai.rs` | Offline corpus test covering baseline duplicates, `--dedup` search, `--dedup` ask, and misplaced-flag guards |
| `docs/ai/AI_ARCHITECTURE.md` | Status, module map, and retrieval contract |
| `docs/ai/AI_ROADMAP.md` | AI-4 checklist and exit gate |
| `docs/ai/GROUNDED_GENERATION.md` | `ask` deduplication and honest limits |

No core, shared, or protected file was modified.

## 4. Verification

Run on 2026-11-28 on the AI branch working tree:

```text
cargo fmt --check --all                          clean
cargo clippy --all-targets -- -D warnings        clean
cargo test                                       881 passed, 0 failed
  494 library unit + 16 CLI unit + 60 AI integration
  + 145 e2e + 166 native
```

The T-133 AI delta is 1 library unit test, 1 CLI unit test, and 1 AI integration
test. The rest of the total includes T-128 core work and T-129 through T-132.

New tests:

- `src/ai/rag.rs::deduplicated_search_keeps_the_best_copy_and_fills_top_k`
- `src/ai_cli.rs::parses_the_dedup_search_flag`
- `tests/ai.rs::rag_search_and_ask_deduplicate_exact_chunk_text`

No retrieval-quality improvement is claimed. The test proves deterministic
suppression of identical trimmed text and that the result can still fill
`--top-k`; it does not measure precision or recall on a corpus.

## 5. Required edits to protected files

These edits are required by repository rule 4 (behavior changes update
`TASKS.md` and `PROJECT_STATUS.md`). They are **not applied** here. Wording below
assumes the T-131 and T-132 proposals are applied first; adjust the surrounding
sentences if they are not.

### 5.1 `TASKS.md` — append after the current last task entry

```markdown
### T-133 — Exact-text retrieval deduplication
- Priority: P2 (AI-4 retrieval quality)
- Status: VERIFIED locally on 2026-11-28; commit pending; CI pending
- Description: Search could return several chunks with identical text from different sources, consuming top-k slots without adding information; MMR suppressed duplicates only as a side effect of diversity reranking.
- Acceptance: An opt-in deduplication path ranks the whole index, suppresses chunks whose trimmed text is identical, keeps the highest-ranked copy, and truncates to the requested limit; `vantyx ai search --dedup` and `vantyx ai ask --dedup` expose it; JSON reports the flag; filters and all search modes compose; `index` and `eval` reject the flag; near-duplicate detection is not claimed.
- Dependencies: T-057 (MMR deduplication), T-131 (search filters), T-132 (`ask`).
- Implementation: `src/ai/rag.rs` adds `search_dedup` and `search_with_filter_dedup`; `src/ai_cli.rs` adds the flag, guards, and reporting; `tests/ai.rs` adds offline CLI coverage; architecture, roadmap, and grounded-generation documents are updated.
- Tests: 1 library unit test, 1 CLI unit test, and 1 offline AI integration test.
- Verification: 2026-11-28 — `cargo fmt --check --all`, `cargo clippy --all-targets -- -D warnings`, and the link checker are clean; `cargo test` = 881 passed (494 library unit + 16 CLI unit + 60 AI integration + 145 e2e + 166 native, 0 failed).
- Scope limits: Exact trimmed-text matching only; no near-duplicate, paraphrase, translation, or semantic deduplication. No retrieval-quality metric is claimed. The index format is unchanged.
```

### 5.2 `PROJECT_STATUS.md`

(a) In the Phase 6 AI list, add a new bullet after the `Diversity reranking
(T-057, ADR-0025)` bullet:

```markdown
- Exact-text retrieval deduplication (T-133): `vantyx ai search --dedup` and `vantyx ai ask --dedup` suppress chunks whose trimmed text is identical before truncation, keep the highest-ranked copy, rank the whole index so top-k can still fill, and report `dedup: true` in JSON; `index` and `eval` reject the flag; near-duplicate detection is not implemented.
```

(b) In the "Last verification" paragraph, update the test-count sentence to the
current full-gate total and append:

```text
T-133 adds `vantyx ai search --dedup` and `vantyx ai ask --dedup`, which suppress chunks whose trimmed text is identical before truncation while keeping the highest-ranked copy; its AI delta is 1 library unit test, 1 CLI unit test, and 1 AI integration test, and the rest of the total includes T-128 core work and T-129 through T-132.
```

(c) In the "AI host" paragraph, replace:

```text
arbitrary metadata filters, cross-source deduplication, measured reranking quality, semantic entailment checks for grounded answers
```

with:

```text
arbitrary metadata filters, near-duplicate retrieval deduplication, measured reranking quality, semantic entailment checks for grounded answers
```

(If the T-132 proposal is not applied, replace `grounded generation` with
`semantic entailment checks for grounded answers` in the same step.)

(d) In the command list, replace:

```text
- `vantyx ai index`, `vantyx ai search`, `vantyx ai ask`, and `vantyx ai eval` with offline `hash`/`mock` embeddings, OpenAI-compatible embeddings, `--json`, chunk controls, extension filters, explicit lexical/semantic/hybrid modes, and citation-verified grounded answers.
```

with:

```text
- `vantyx ai index`, `vantyx ai search`, `vantyx ai ask`, and `vantyx ai eval` with offline `hash`/`mock` embeddings, OpenAI-compatible embeddings, `--json`, chunk controls, extension filters, explicit lexical/semantic/hybrid modes, opt-in exact-text retrieval deduplication, and citation-verified grounded answers.
```

(e) In the "out of scope" list, replace:

```text
- PDF/HTML/Office ingestion, arbitrary metadata filters, cross-source deduplication, reranking, and semantic entailment checks for grounded answers
```

with:

```text
- PDF/HTML/Office ingestion, arbitrary metadata filters, near-duplicate retrieval deduplication, reranking, and semantic entailment checks for grounded answers
```

(f) In the numbered follow-up list, replace:

```text
3. RAG quality evaluation over a licensed multi-document corpus, plus PDF/HTML ingestion, arbitrary metadata filters, cross-source deduplication, and measured reranking quality (incremental re-indexing and MMR diversity reranking now ship)
```

with:

```text
3. RAG quality evaluation over a licensed multi-document corpus, plus PDF/HTML ingestion, arbitrary metadata filters, near-duplicate retrieval deduplication, and measured reranking quality (incremental re-indexing, MMR diversity reranking, and exact-text deduplication now ship)
```

### 5.3 `README.md`

(a) Add a `--dedup` example after the MMR example:

```sh
# Suppress exact duplicate chunk text without MMR reranking
./target/release/vantyx ai search --index /tmp/vtx-index.json \
  --query "hybrid retrieval" --dedup --top-k 5 --json
```

(b) Add a limitation bullet after the `--diverse` bullet:

```markdown
- `--dedup` suppresses chunks whose trimmed text is identical, keeping the
  highest-ranked copy. It does not detect near-duplicates or paraphrases and
  makes no retrieval-quality claim.
```

(c) In the AI host table row, add "exact-text retrieval deduplication" after
"MMR diversity reranking".

(d) In the known-gaps paragraph, replace:

```text
arbitrary metadata filters, cross-source deduplication, measured reranking
  quality
```

with:

```text
arbitrary metadata filters, near-duplicate retrieval deduplication, measured
  reranking quality
```

### 5.4 `ROADMAP.md`

(a) Add a bullet to the implemented AI list:

```markdown
- Exact-text retrieval deduplication (`--dedup` for `search` and `ask`): ranks
  the whole index, then keeps the highest-ranked copy of identical text;
  near-duplicate detection is not implemented.
```

(b) Replace priority 3:

```markdown
3. **Retrieval quality:** arbitrary metadata filters (source-prefix filtering
   ships), cross-source deduplication, measured reranking quality (MMR
   diversity reranking now ships), a licensed multi-document corpus, and
   latency/memory measurements. Incremental re-indexing and deletion pruning
   also ship (ADR-0024).
```

with:

```markdown
3. **Retrieval quality:** arbitrary metadata filters (source-prefix filtering
   ships), near-duplicate retrieval deduplication (exact-text deduplication now
   ships), measured reranking quality (MMR diversity reranking now ships), a
   licensed multi-document corpus, and latency/memory measurements. Incremental
   re-indexing and deletion pruning also ship (ADR-0024).
```

### 5.5 `AGENTS.md`

In the known-gaps sentence, replace:

```text
no PDF/HTML/Office ingestion, or semantic
  entailment checks for grounded answers
```

with:

```text
no PDF/HTML/Office ingestion, near-duplicate retrieval
  deduplication, or semantic entailment checks for grounded answers
```

(If the T-132 proposal is not applied, apply its known-gap replacement first.)

## 6. Commit

Suggested commit message:

```text
feat(rag): add opt-in exact-text result deduplication
```

## 7. Coordination notes

- All implementation changes are confined to `src/ai/**`, `src/ai_cli.rs`,
  `tests/ai.rs`, and `docs/ai/**`.
- The new API is additive; no existing signature changed.
- `--dedup` for `ask` depends on T-132. If T-132 is not merged, keep the flag
  for `search` only and remove the `ask` branch.
- Task ID `T-133` is a proposal. Renumber without changing content if the core
  agent claims it.
