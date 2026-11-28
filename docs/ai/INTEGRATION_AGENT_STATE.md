# Integration proposal: agent checkpoint persistence and resume

Date: 2026-11-28
Owner: Agent 02 (AI platform, providers, agents, tools, RAG)
Status: implemented and verified in AI-owned files. Protected status files are
untouched and need the edits in §5. Task ID `T-135` is proposed; renumber if the
core agent or another AI proposal claims it first. Apply after the T-131 filter,
T-132 grounded-answer, T-133 deduplication, and T-134 NDCG proposals.

## 1. What changed

`ai/agent.rs` had a bounded agent loop but no way to stop and continue a run.
This change adds library-level checkpoint persistence and resume:

- `AgentState` stores provider id, model, full messages, step/tool-call
  counters, usage, and the metadata-only trace.
- `Agent::run_with_checkpoint` and `run_with_events_and_checkpoint` invoke a
  caller callback after every complete tool batch.
- `Agent::resume` and `resume_with_events` validate the checkpoint, seed the
  budget from stored usage and counters, restore the trace, and continue.
- `AgentState::save`/`load` use strict JSON, a 4 MiB cap, atomic replacement,
  and mode `0600` on Unix. `to_json`/`from_json`/`validate` expose the same
  format for other stores.
- `Budget::with_usage` seeds counters without changing limits; the wall-clock
  window restarts at resume.

No dependency was added and no core language behavior changed.

## 2. Semantics implemented

- A checkpoint is taken only after every tool call in a batch has a result
  message. A completed batch is never re-executed.
- A crash *during* a tool batch can repeat that batch on resume. Checkpoints are
  not a transaction log; this is documented, not hidden.
- The final provider response is not checkpointed. If the process dies before
  the caller receives it, resuming re-calls the provider.
- Resume rejects a checkpoint when the provider id, model, or system prompt
  differs from the current agent, or when stored step/tool-call counters exceed
  the configured limits.
- Validation requires a system message, one user message, assistant messages
  with tool calls, matching tool results in order, a final tool result, a
  completed step, and a trace ending in a tool result. Tool calls appear only on
  assistant messages, tool call ids only on results, ids are unique within a
  batch, and `Stopped` trace events are not checkpointable.
- Limits: 4 MiB serialized state, 1,024 messages, 64 content parts per message,
  256 tool calls per assistant message, 4,096 trace events, 1 MiB characters per
  text part or tool argument, 8 KiB per content URL, and 256 characters per
  provider/model/tool label.
- State files contain prompts, tool arguments, tool results, and content URLs.
  They are sensitive, are not encrypted, and are written with owner-only
  permissions on Unix.
- The caller supplies the resumed provider and tool registry; the checkpoint
  stores neither credentials nor tool implementations.

## 3. Implementation

| File | Change |
| --- | --- |
| `src/ai/agent.rs` | `AgentState` format/validation/save/load, `Budget` seeding integration, checkpoint and resume methods, 6 new unit tests |
| `src/ai/budget.rs` | `Budget::with_usage`, 1 new unit test |
| `docs/ai/AGENT_STATE.md` | format, API, limits, guarantees, security, tests |
| `docs/ai/AI_ARCHITECTURE.md` | status, module map, agent contract, failure rows, tests |
| `docs/ai/AI_ROADMAP.md` | AI-5 checklist and exit gate |
| `docs/ai/AI_SECURITY.md` | checkpoint sensitivity controls and threat T-AI-22 |

No core, shared, or protected file was modified.

## 4. Verification

Run on 2026-11-28 on the AI branch working tree:

```text
cargo fmt --check --all                          clean
cargo clippy --all-targets -- -D warnings        clean
python3 tools/check_links.py                     136 links in 223 Markdown files, OK
cargo build --release                            succeeded
cargo test                                       890 passed, 0 failed
  503 library unit + 16 CLI unit + 60 AI integration
  + 145 e2e + 166 native
```

The T-135 AI delta is 7 library unit tests. The rest of the total includes
T-128 core work and T-129 through T-134.

New tests:

- `src/ai/agent.rs::checkpoint_round_trips_and_resumes_without_repeating_tools`
  saves a checkpoint after a tool batch, checks `0600`, reloads it, resumes with
  an inspecting provider, and proves the stored tool result is sent exactly
  once with no duplicate assistant tool call.
- `src/ai/agent.rs::resume_rejects_provider_model_and_prompt_mismatches`
- `src/ai/agent.rs::state_validation_rejects_incomplete_or_stopped_checkpoints`
- `src/ai/agent.rs::state_loader_rejects_oversized_files`
- `src/ai/agent.rs::resume_enforces_seeded_step_budget`
- `src/ai/agent.rs::does_not_overwrite_the_checkpoint_at_the_step_limit`
- `src/ai/budget.rs::resumes_with_seeded_counters`

All tests are offline and use mock or in-process providers. No model, network,
or API key is required.

## 5. Required edits to protected files

These edits are required by repository rule 4 (behavior changes update
`TASKS.md` and `PROJECT_STATUS.md`). They are **not applied** here. Wording below
assumes the T-131 through T-134 proposals are applied first.

### 5.1 `TASKS.md` — append after the current last task entry

```markdown
### T-135 — Agent checkpoint persistence and resume
- Priority: P2 (AI-5 agent framework)
- Status: VERIFIED locally on 2026-11-28; commit pending; CI pending
- Description: The bounded agent loop had no way to stop and continue a run. `AgentState` now stores the provider id, model, full messages, counters, usage, and metadata-only trace; checkpoints are taken after complete tool batches; resume validates provider/model/system-prompt identity and message/tool-result order, seeds budgets, and never replays a completed batch.
- Acceptance: `Agent::run_with_checkpoint` and `run_with_events_and_checkpoint` invoke a checkpoint callback only after every tool result for a step exists; `Agent::resume` and `resume_with_events` reject provider, model, system-prompt, counter, and structural mismatches with `AI_E_INVALID_REQUEST`; state JSON is versioned and strict, capped at 4 MiB, 1,024 messages, 64 content parts per message, 256 tool calls per assistant message, and 4,096 trace events; `save` is atomic with mode 0600 on Unix; a completed batch is never re-executed; a crash during a batch may repeat that batch; the final answer is not checkpointed.
- Dependencies: T-129, T-130 (streaming agent), T-060/T-073 agent loop and traces.
- Implementation: `src/ai/agent.rs` adds `AgentState`, JSON conversion/validation, atomic save/load, checkpoint/resume methods, and 6 unit tests; `src/ai/budget.rs` adds `Budget::with_usage` and 1 unit test; `docs/ai/AGENT_STATE.md` documents the format and limits; architecture, roadmap, and security documents are updated.
- Tests: 7 library unit tests; all offline with mock or in-process providers.
- Verification: 2026-11-28 — `cargo fmt --check --all`, `cargo clippy --all-targets -- -D warnings`, the link checker, and `git diff --check` are clean; `cargo build --release` succeeded; `cargo test` = 890 passed (503 library unit + 16 CLI unit + 60 AI integration + 145 e2e + 166 native, 0 failed).
- Scope limits: No encryption, cross-process locking, state migration beyond version rejection, multi-agent state, or automatic cleanup. A crash during a tool batch can repeat that batch; the final provider response is not checkpointed. The state file contains the full conversation.
```

### 5.2 `PROJECT_STATUS.md`

(a) In the Phase 6 AI list, add a new bullet after the `Deterministic budgets
for steps, tool calls, tokens, and wall-clock time; cancellation flag; bounded
agent loop with tool-result feedback.` bullet:

```markdown
- Agent checkpoint persistence and resume (T-135): `Agent::run_with_checkpoint` writes a strict-JSON `AgentState` after every complete tool batch, atomically with mode `0600` on Unix; `Agent::resume` validates the provider, model, system prompt, counters, and message/tool-result sequence, seeds the budget from stored usage, and never repeats a completed batch. State is capped at 4 MiB, 1,024 messages, and 4,096 trace events; a crash during a batch can repeat that batch, and the file contains the full conversation and is not encrypted.
```

(b) In the "Partially implemented" AI host paragraph, replace:

```text
embedding provider interface, local retrieval pipeline, incremental re-indexing, and MMR diversity reranking are verified
```

with:

```text
embedding provider interface, local retrieval pipeline, incremental re-indexing, MMR diversity reranking, and bounded agent checkpoint persistence/resume are verified
```

and replace:

```text
keyring storage, persistent agent state, PDF/HTML/Office extraction
```

with:

```text
keyring storage, PDF/HTML/Office extraction
```

(c) In the numbered follow-up list, remove the bullet:

```text
- Persistent agent state and resume
```

(d) In the "Last verification" paragraph, update the test-count sentence to the
current full-gate total and append:

```text
T-135 adds bounded agent checkpoint persistence and resume with strict 4 MiB state validation, atomic 0600 writes, provider/model/system-prompt match checks, seeded budgets, and no replay of a completed tool batch; its AI delta is 7 library unit tests, and the rest of the total includes T-128 core work and T-129 through T-134.
```

### 5.3 `README.md`

(a) In the feature table's AI host row, replace:

```text
tools, bounded agents; live cloud verification
```

with:

```text
tools, bounded agents with checkpoint persistence/resume; live cloud verification
```

(b) Add a limitation bullet after the `--diverse` bullet:

```markdown
- Agent checkpoints are strict JSON with atomic `0600` writes and provider/model/
  prompt match checks, but they contain the full conversation, are not
  encrypted, and can repeat a tool batch interrupted by a crash.
```

### 5.4 `ROADMAP.md`

In the implemented AI list, replace:

```markdown
- Typed tools with deny-by-default capabilities, bounded agents with
  cancellation, redacted metrics, and SSE parsing.
```

with:

```markdown
- Typed tools with deny-by-default capabilities, bounded agents with
  cancellation and checkpoint persistence/resume, redacted metrics, and SSE
  parsing.
```

and add after it:

```markdown
- Agent checkpoints: strict versioned JSON after complete tool batches, atomic
  `0600` writes, provider/model/system-prompt validation on resume, seeded
  budgets, and no replay of a completed batch (T-135).
```

### 5.5 `AGENTS.md`

In the AI host support list, replace:

```text
evaluation, typed tools with capabilities, bounded agents, redacted metrics,
```

with:

```text
evaluation, typed tools with capabilities, bounded agents with checkpoint
persistence and resume, redacted metrics,
```

## 6. Commit

Suggested commit message:

```text
feat(ai): persist and resume bounded agent checkpoints
```

## 7. Coordination notes

- All implementation changes are confined to `src/ai/**` and `docs/ai/**`.
- The new APIs are additive. Existing `Agent::run` and `Agent::run_with_events`
  behavior is unchanged except that the trace is now cleared by the public
  wrappers instead of inside the loop.
- `AgentState` is constructed only by the checkpoint path in this repository;
  `from_json` validates untrusted files before resume.
- Task ID `T-135` is a proposal. Renumber without changing content if the core
  agent claims it.
