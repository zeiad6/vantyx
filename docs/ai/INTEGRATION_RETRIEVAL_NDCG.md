# Integration proposal: binary NDCG in retrieval evaluation

Date: 2026-11-28
Owner: Agent 02 (AI platform, providers, agents, tools, RAG)
Status: implemented and verified in AI-owned files. Protected status files are
untouched and need the edits in §5. Task ID `T-134` is proposed; renumber if the
core agent or another AI proposal claims it first. Apply after the T-131 filter,
T-132 grounded-answer, and T-133 deduplication proposals.

## 1. What changed

Retrieval evaluation reported recall@k, precision@k, and MRR, but not NDCG,
which the AI mission lists as a retrieval metric. Evaluation also counted every
matching hit for recall, so a source-path label that matched several chunks could
produce recall above `1.0`.

Evaluation now reports binary NDCG@k and counts each supplied relevance label
once:

- `EvalQueryResult::ndcg_at_k` and `EvalReport::ndcg_at_k` are new public
  fields; JSON and text output include them.
- Each label contributes at most one gain, at the rank where it first matches.
  A source-path label that matches several chunks is credited once, so recall
  and NDCG stay in `[0, 1]`.
- Precision@k still counts every retrieved hit that matches any label, and MRR
  still uses the first relevant hit.
- `binary_ndcg_at_k` is a private, unit-tested helper:
  `DCG = Σ 1/log2(rank+1)` over newly matched labels, `IDCG` over
  `min(labels, k)` ideal ranks, `NDCG = clamp(DCG/IDCG, 0, 1)`.

No dependency was added and no search behavior changed.

## 2. Semantics implemented

- Relevance is binary. Labels are exact chunk ids or source paths; a hit matches
  when either is equal.
- A label is marked matched the first time any retrieved hit matches it. Later
  hits for the same label still count toward precision, but not toward recall or
  NDCG.
- NDCG uses one-based ranks and `1/log2(rank + 1)` gains. An empty matched set
  scores `0`; a single label at rank 1 scores `1`.
- With chunk-id labels, each label matches at most one hit, so this is standard
  binary NDCG@k. With source-path labels, the metric is label-stratified because
  the number of relevant chunks in that source is unknown.
- The report averages each metric over queries, as before.
- No graded relevance, answer-quality, or reranking-quality claim is made.

## 3. Implementation

| File | Change |
| --- | --- |
| `src/ai/rag.rs` | `ndcg_at_k` fields, JSON output, label-based recall/gain counting, `binary_ndcg_at_k` helper, 2 new unit tests and 1 updated unit test |
| `src/ai_cli.rs` | `ndcg_at_k` in text and per-query output |
| `tests/ai.rs` | Eval JSON assertion for `ndcg_at_k` |
| `docs/ai/AI_ARCHITECTURE.md` | Evaluation contract and label semantics |
| `docs/ai/AI_ROADMAP.md` | AI-4 evaluation checklist |

No core, shared, or protected file was modified.

## 4. Verification

Run on 2026-11-28 on the AI branch working tree:

```text
cargo fmt --check --all                          clean
cargo clippy --all-targets -- -D warnings        clean
cargo test                                       883 passed, 0 failed
  496 library unit + 16 CLI unit + 60 AI integration
  + 145 e2e + 166 native
```

The T-134 AI delta is 2 library unit tests and 1 extended integration assertion.
The rest of the total includes T-128 core work and T-129 through T-133.

New tests:

- `src/ai/rag.rs::binary_ndcg_rewards_early_unique_labels`
- `src/ai/rag.rs::evaluation_counts_each_source_label_once`
- `src/ai/rag.rs::evaluation_reports_recall_precision_and_mrr` now also asserts
  `ndcg_at_k`
- `tests/ai.rs::rag_index_search_and_eval_are_offline_and_cited` now asserts the
  JSON `ndcg_at_k` field

The source-label test retrieves two chunks from one labelled source plus one
unlabelled chunk; it proves recall is `1.0` rather than `2.0`, precision is
`2/3`, and NDCG is `1.0`. No corpus-level quality result is claimed.

## 5. Required edits to protected files

These edits are required by repository rule 4 (behavior changes update
`TASKS.md` and `PROJECT_STATUS.md`). They are **not applied** here. Wording below
assumes the T-131, T-132, and T-133 proposals are applied first.

### 5.1 `TASKS.md` — append after the current last task entry

```markdown
### T-134 — Binary NDCG in retrieval evaluation
- Priority: P2 (AI-4 retrieval quality measurement)
- Status: VERIFIED locally on 2026-11-28; commit pending; CI pending
- Description: Evaluation reported recall@k, precision@k, and MRR but not NDCG, and recall counted every matching hit, so a source-path label that matched several chunks could produce recall above 1.0.
- Acceptance: `EvalQueryResult` and `EvalReport` expose `ndcg_at_k`; JSON and text output include it; each relevance label contributes at most one gain for recall and NDCG while precision still counts every relevant hit; binary NDCG uses 1/log2(rank+1) gains and ideal ranks under min(labels, k); source-label recall and NDCG stay in [0, 1]; no graded-relevance or answer-quality claim is made.
- Dependencies: T-046 (evaluation harness), T-131, T-132, T-133.
- Implementation: `src/ai/rag.rs` adds the fields, label-based counting, and `binary_ndcg_at_k`; `src/ai_cli.rs` prints the metric; `tests/ai.rs` asserts the JSON field; architecture and roadmap documents are updated.
- Tests: 2 library unit tests plus 1 updated unit test and 1 extended integration assertion.
- Verification: 2026-11-28 — `cargo fmt --check --all`, `cargo clippy --all-targets -- -D warnings`, and the link checker are clean; `cargo test` = 883 passed (496 library unit + 16 CLI unit + 60 AI integration + 145 e2e + 166 native, 0 failed).
- Scope limits: Binary relevance only; no graded gains, no answer-quality measurement, and no licensed corpus. Source-path labels are credited once because the number of relevant chunks in a source is unknown.
```

### 5.2 `PROJECT_STATUS.md`

(a) In the Local RAG foundation bullet, replace:

```text
and a retrieval-only evaluation harness reporting recall@k, precision@k, MRR, and per-query hits
```

with:

```text
and a retrieval-only evaluation harness reporting recall@k, precision@k, MRR, binary NDCG@k, and per-query hits with each relevance label credited once
```

(b) In the "Last verification" paragraph, update the test-count sentence to the
current full-gate total and append:

```text
T-134 adds binary NDCG@k to retrieval evaluation and credits each relevance label once, so a source-path label that matches several chunks cannot push recall or NDCG above 1.0; its AI delta is 2 library unit tests plus 1 updated unit test and 1 extended integration assertion, and the rest of the total includes T-128 core work and T-129 through T-133.
```

(c) In the numbered follow-up list, replace:

```text
measured reranking quality (incremental re-indexing, MMR diversity reranking, and exact-text deduplication now ship)
```

with:

```text
measured reranking quality (incremental re-indexing, MMR diversity reranking, exact-text deduplication, and binary NDCG@k evaluation now ship)
```

### 5.3 `README.md`

Add a limitation bullet after the `--dedup` bullet:

```markdown
- Retrieval evaluation reports binary NDCG@k with one gain per relevance label;
  it has no graded relevance judgments and does not measure answer quality.
```

### 5.4 `ROADMAP.md`

In the implemented AI list, replace:

```markdown
- Local RAG: bounded text/Markdown/code ingestion, stable line-cited chunks,
  strict versioned JSON index with atomic 0600 persistence, BM25/cosine/hybrid
  reciprocal-rank search, and recall/precision/MRR evaluation (ADR-0018).
```

with:

```markdown
- Local RAG: bounded text/Markdown/code ingestion, stable line-cited chunks,
  strict versioned JSON index with atomic 0600 persistence, BM25/cosine/hybrid
  reciprocal-rank search, and recall/precision/MRR/binary-NDCG evaluation with
  label-based gains (ADR-0018).
```

### 5.5 `AGENTS.md`

No change is required. The known-gaps sentence does not enumerate evaluation
metrics, and no capability claim changes.

## 6. Commit

Suggested commit message:

```text
feat(rag): report binary NDCG in retrieval evaluation
```

## 7. Coordination notes

- All implementation changes are confined to `src/ai/**`, `src/ai_cli.rs`,
  `tests/ai.rs`, and `docs/ai/**`.
- The new struct fields are additive; `EvalQueryResult` and `EvalReport` are
  constructed only inside `src/ai/rag.rs` in this repository.
- The recall counting change is intentional and covered by a regression test. It
  does not change search results.
- Task ID `T-134` is a proposal. Renumber without changing content if the core
  agent claims it.
