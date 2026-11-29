# Agent checkpoint persistence and resume

Status: implemented and verified offline on 2026-11-28 (T-135). The feature is
library-only; no `vantyx ai agent` command ships yet.

## Scope

`ai/agent.rs` can checkpoint a bounded agent run after a complete tool batch and
resume it later from the same conversation. A checkpoint is a resumable snapshot,
not a durable workflow engine:

- It stores the full message history, counters, usage, and the metadata-only
  trace.
- It is written atomically with owner-only permissions on Unix.
- Loading validates the file structurally and never executes a tool.
- Resuming continues with a provider call; tools are not replayed from a
  completed batch.

## API

```rust
use vantyx::ai::{Agent, AgentState};

// Run and persist a checkpoint after every completed tool batch.
let mut agent = Agent::new(provider, tools, config);
let result = agent.run_with_checkpoint("summarize the document", &mut |state| {
    state.save(Path::new("agent-state.json"))
})?;

// Later: load, validate, and resume with an equivalent provider and tools.
let state = AgentState::load(Path::new("agent-state.json"))?;
let mut agent = Agent::new(provider, tools, config);
let result = agent.resume(state, &mut |state| {
    state.save(Path::new("agent-state.json"))
})?;
```

Streaming composes through `run_with_events_and_checkpoint` and
`resume_with_events`. A checkpoint callback that returns an error aborts the run
after appending a `Stopped` trace event; the previously written file remains the
resume point.

`AgentState::to_json` and `AgentState::from_json` expose the same format for
callers that store checkpoints in their own store. `AgentState::validate` checks
the invariants without touching the filesystem.

## Format version 1

```json
{
  "version": 1,
  "provider": "mock",
  "model": "mock",
  "messages": [
    {"role": "system", "content": [{"type": "text", "text": "..."}]},
    {"role": "user", "content": [{"type": "text", "text": "..."}]},
    {
      "role": "assistant",
      "content": [],
      "tool_calls": [
        {"id": "1", "name": "word_count", "arguments": "{\"text\":\"one two\"}"}
      ]
    },
    {"role": "tool", "tool_call_id": "1", "content": [{"type": "text", "text": "..."}]}
  ],
  "steps": 1,
  "tool_calls": 1,
  "usage": {"prompt_tokens": 5, "completion_tokens": 5, "total_tokens": 10},
  "trace": [
    {"step": 1, "kind": "provider", "tool_calls": 1, "finish_reason": "tool_calls"},
    {"step": 1, "kind": "tool", "name": "word_count", "outcome": "ok"}
  ]
}
```

Content parts support the provider protocol's text, image URL, audio URL, and
video URL variants. Tool results are text-only. Unknown versions, roles, part
types, trace kinds, and outcomes are rejected.

## Validation and limits

`AgentState::validate` and `from_json` enforce:

- version `1`, non-empty provider and model names (at most 256 characters);
- at least four messages: a leading system message, one user message, and at
  least one assistant tool-call message followed by matching tool results;
- no extra system or user messages, no orphan tool results, and no assistant
  message without tool calls;
- tool calls only on assistant messages, tool call ids only on tool results,
  and no repeated tool call id within a batch;
- a tool result for every assistant tool call, in order, with a matching id;
- at least one completed step, and a trace whose last event is a tool result;
- usage counters where `total_tokens` is at least
  `prompt_tokens + completion_tokens`, so a checkpoint cannot understate the
  budget it has already consumed;
- no `Stopped` trace events (a checkpoint must be a continuation point);
- at most 1024 messages, 64 content parts per message, 256 tool calls per
  assistant message, and 4096 trace events;
- at most 1 MiB characters per text part or tool-argument string, 8 KiB per
  content URL, and 256 characters per provider/model/tool label;
- at most 4 MiB for the serialized checkpoint.

`AgentState::load` checks the file size before reading it, parses strict JSON,
and then applies the same validation. `save` validates first, creates a unique
same-directory temporary file with `create_new` and mode `0600` on Unix, syncs
it, and renames it over the target. A failed save removes the temporary file.

## Resume checks

`Agent::resume` and `resume_with_events` reject a checkpoint when:

- the provider id differs from the agent's provider;
- the model differs from `AgentConfig::model`;
- the first system message differs from `AgentConfig::system_prompt`;
- the checkpoint's step or tool-call count exceeds the configured limits.

The token budget is seeded from the checkpoint's total usage, and the step and
tool-call counters continue from the checkpoint. The wall-clock window restarts
at the resume point because a process restart cannot preserve the original
`Instant`.

The caller must supply an equivalent tool registry and provider. The checkpoint
does not serialize tool implementations, credentials, or provider configuration.

## Guarantees and limits

- A checkpoint is taken only after every tool call in a batch has a result, so a
  resumed run never repeats a completed batch.
- A checkpoint is not taken when the step limit is already exhausted, so the last
  resumable checkpoint is preserved.
- A crash *during* a tool batch can repeat that batch on resume. Checkpoints are
  not a transaction log; tools with side effects should be idempotent or the
  caller should accept at-least-once execution for an interrupted batch.
- The final provider response is not checkpointed. If the process dies after the
  provider answers but before the caller receives the result, resuming re-calls
  the provider.
- There is no encryption, multi-agent state, cross-process locking, state
  migration beyond version rejection, or automatic cleanup.
- Repeated-tool-batch detection is in-memory only; a resumed run starts the
  counter fresh, so step and tool-call limits remain the hard bound.
- The trace in a checkpoint remains metadata-only, but the message history
  contains prompts, tool arguments, tool results, and content-part URLs.

## Security

Checkpoint files are sensitive. They can contain user prompts, retrieved
documents, tool output, and signed content URLs. `save` uses owner-only
permissions on Unix and atomic replacement, but the file is not encrypted and a
caller can choose a world-readable directory. Store checkpoints in a private
directory, do not commit them, and treat them with the same care as the
conversation itself. `load` validates before use but cannot detect a
same-user attacker who rewrites a structurally valid checkpoint; provider,
model, and system-prompt checks reduce accidental cross-run reuse, not a
deliberate local tamper.

## Verification

Offline tests in `src/ai/agent.rs` cover:

- a checkpoint saved after a tool batch, its `0600` mode, and a resume that
  sends the stored tool result exactly once to the provider;
- provider, model, and system-prompt mismatch rejection;
- round-trip JSON, incomplete tool batches, assistant messages without tool
  calls, stopped trace events, and unsupported versions;
- oversized-file rejection before parsing;
- seeded step-budget enforcement on resume.

`src/ai/budget.rs` adds a unit test for seeded counters. No network, model, or
API key is required.
