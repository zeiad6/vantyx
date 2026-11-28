# Integration proposal: cancellable streams and optional agent streaming

Date: 2026-11-28
Owner: Agent 02 (AI platform, providers, agents, tools, RAG)
Status: implemented and verified in AI-owned files. Protected status files are
untouched and need the edits in §5. This proposal supersedes the corresponding
scope limits in `INTEGRATION_STREAMING_TOOL_CALLS.md` §5.3 and §5.4.

## 1. What changed

Streamed tool calls were assembled but not cancellable, and the bounded agent
loop still used buffered `chat`. A caller could not stop an in-flight stream
except by dropping the whole process, and an agent turn could not display
streamed text or tool-call progress.

The host now has:

- `CancellationToken`, a cloneable shared flag in `ai/stream.rs`.
- `Provider::chat_stream_events_cancellable`, which checks the token before
  and after a call by default and is overridden by the OpenAI-compatible
  adapter to abort between SSE frames and stop the transport.
- Retry-wrapper support: cancellation is never retried, and no attempt starts
  after the token is cancelled.
- `AgentConfig::stream` and `Agent::run_with_events`: an opt-in streamed agent
  turn that forwards events, executes only fully assembled tool calls, and
  never executes another tool after cancellation.

The default agent path remains buffered, and the CLI's text-streaming behavior
is unchanged; no behavior changes for existing callers that do not set
`stream`.

## 2. Semantics implemented

- A token is shared by clone (`Arc<AtomicBool>`), so a callback, another
  thread, or the agent's existing cancellation flag can stop a stream. The
  agent wraps its flag with `CancellationToken::from_flag`, so
  `with_cancel_flag` now also aborts an in-flight streamed request.
- The OpenAI-compatible adapter checks the token before transport, in the
  response-start callback, at the start of each chunk, between parsed SSE
  events, after the final parser drain, and before returning. A cancelled call
  returns `AI_E_CANCELLED` and does not record usage.
- The transport error path closes the loopback reader or kills the `curl`
  child, so cancellation does not leave a reader running.
- The default provider implementation checks before and after the call. A
  provider without incremental cancellation can therefore be cancelled between
  attempts, but an in-flight buffered call still completes.
- `RetryingProvider` checks the token before each attempt, after a successful
  response, and after each backoff. It never retries a cancellation.
- With `AgentConfig::stream`, the agent calls the cancellable event API. The
  response's assembled tool calls remain the only calls it executes. If the
  flag is set before or during the stream, the run returns `AI_E_CANCELLED`,
  records a terminal trace event, and executes no further tool.
- Events are observational: forwarding a `ToolCallDelta` never executes a
  tool, and text events are not appended to the final result twice. The final
  `AgentResult.text` still comes from the assembled response.
- No new resource limit is introduced; the streamed-call, argument, frame,
  retry, step, tool, token, and wall-clock limits from T-129 and the agent
  budget still apply.

## 3. Implementation

| File | Change |
| --- | --- |
| `src/ai/stream.rs` | `CancellationToken` with `new`, `from_flag`, `cancel`, `is_cancelled`; one unit test |
| `src/ai/provider.rs` | Default `chat_stream_events_cancellable` with pre/post checks |
| `src/ai/openai.rs` | Cancellable override with frame-level checks and transport abort; one unit test |
| `src/ai/retry.rs` | Cancellable event loop with pre-attempt and post-backoff checks; one unit test |
| `src/ai/agent.rs` | `AgentConfig::stream`, `Agent::run_with_events`, cancellable provider call, two unit tests |
| `src/ai/mod.rs` | Re-exports `CancellationToken` |
| `docs/ai/AI_ARCHITECTURE.md` | Provider trait, streaming path, agent behavior, failure row |
| `docs/ai/AI_ROADMAP.md` | AI-3 and AI-5 status |
| `docs/ai/AI_SECURITY.md` | Cancellation and abort rules |

No dependency was added. No core, shared, or protected file was modified.

## 4. Verification

Run on 2026-11-28 on the AI branch working tree:

```text
cargo fmt --check --all                          clean
cargo clippy --all-targets -- -D warnings        clean
cargo test                                       864 passed, 0 failed
  481 library unit + 15 CLI unit + 57 AI integration
  + 145 e2e + 166 native
```

The T-130 AI delta is 5 library unit tests: one token test, one OpenAI
cancellation test, one retry cancellation test, and two agent streaming tests.
The rest of the total is T-128 core work and T-129 streamed tool calls.

New tests:

- `src/ai/stream.rs::cancellation_tokens_share_state_across_clones`.
- `src/ai/openai.rs::cancelled_streams_stop_before_transport_or_between_events`
  (pre-cancelled request sends nothing; a callback that cancels after the
  first text frame receives no second frame).
- `src/ai/retry.rs::a_cancelled_token_prevents_every_stream_attempt`.
- `src/ai/agent.rs::streams_events_and_executes_assembled_tool_calls_once`
  (two streamed turns, one tool, exact event sequence, one execution).
- `src/ai/agent.rs::cancellation_during_a_stream_prevents_tool_execution`
  (cancel in the first event callback; `AI_E_CANCELLED`, zero tool calls,
  terminal trace).

Not claimed: live provider verification of cancellation or agent streaming.
The live cloud evidence predates this change.

## 5. Required edits to protected files

These edits are required by repository rule 4 (behavior changes update
`TASKS.md` and `PROJECT_STATUS.md`). They are **not applied** here. Task ID
`T-130` is proposed; if Agent 01 claims it first, renumber this entry.

### 5.1 `TASKS.md` — append after T-129

```markdown
### T-130 — Cancellable streams and optional agent streaming
- Priority: P1 (AI-3 cancellation; AI-5 agent streaming)
- Status: VERIFIED locally on 2026-11-28; commit pending; CI pending
- Description: Streamed tool calls were assembled but not cancellable, and the bounded agent loop still used buffered `chat`. A caller could not stop an in-flight stream, and an agent turn could not forward streamed text or tool-call progress.
- Acceptance: A shared cancellation token; pre/post checks in every provider; frame-level abort in the OpenAI-compatible adapter; no retry after cancellation; an opt-in streamed agent turn that forwards events, executes only fully assembled calls, and executes no further tool after cancellation; existing buffered behavior unchanged.
- Dependencies: ADR-0023, ADR-0058, T-129.
- Implementation: `src/ai/stream.rs` adds `CancellationToken`; `src/ai/provider.rs` adds default `chat_stream_events_cancellable`; `src/ai/openai.rs` aborts between SSE frames and stops the transport; `src/ai/retry.rs` checks the token before attempts and after backoff and never retries cancellation; `src/ai/agent.rs` adds `AgentConfig::stream` and `Agent::run_with_events`, reusing the existing cancellation flag through `CancellationToken::from_flag`.
- Tests: 5 new library unit tests (token sharing, pre/mid-stream OpenAI cancellation, retry pre-attempt cancellation, streamed agent tool execution, agent cancellation before tool execution).
- Verification: 2026-11-28 — `cargo fmt --check --all` and `cargo clippy --all-targets -- -D warnings` clean; `cargo test` = 864 passed (481 library unit + 15 CLI unit + 57 AI integration + 145 e2e + 166 native, 0 failed). The T-130 delta is 5 library unit tests. No live provider run exercised cancellation or agent streaming.
- Scope limits: The CLI has no interactive cancellation keybinding and does not stream agent turns. The default provider method can only cancel between calls; mid-stream abort is implemented by the OpenAI-compatible adapter. Cancellation does not roll back a tool that already completed and does not record partial token usage, so callers that cancel repeatedly must enforce their own request-count or wall-clock limit. Agent streaming is opt-in and has no live-model evidence.
```

### 5.2 `PROJECT_STATUS.md`

(a) In the Phase 6 / AI paragraph (line 19), replace:

```text
AI-3 streamed text and bounded streamed tool-call assembly and structured output complete
```

with:

```text
AI-3 streamed text, bounded streamed tool-call assembly, and cancellable streaming complete, with opt-in streamed agent turns
```

and replace the closing sentence:

```text
Interactive streaming cancellation, server-side constrained decoding, and language-level AI syntax remain open.
```

with:

```text
An interactive CLI cancellation keybinding, server-side constrained decoding, and language-level AI syntax remain open.
```

(b) In the "Last verification" paragraph (line 273), replace the opening:

```text
`cargo build`, `cargo build --release`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --check --all`, and `cargo test` on 2026-11-28: 476 library unit + 15 CLI unit + 57 AI integration + 145 end-to-end + 166 native = 859 tests passed, clippy and fmt clean.
```

with:

```text
`cargo build`, `cargo build --release`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --check --all`, and `cargo test` on 2026-11-28: 481 library unit + 15 CLI unit + 57 AI integration + 145 end-to-end + 166 native = 864 tests passed, clippy and fmt clean. T-130 adds a shared stream cancellation token, frame-level abort in the OpenAI-compatible adapter, no-retry cancellation, and opt-in streamed agent turns (`AgentConfig::stream`, `Agent::run_with_events`); its AI delta is 5 library unit tests, and the rest of the total includes T-128 core work and T-129 streamed tool-call assembly.
```

### 5.3 `README.md`

The T-129 proposal would leave these lines as:

```markdown
- Streaming chat prints text deltas only. The provider API also assembles
  bounded streamed tool calls, but the CLI and agent loop do not stream them;
  interactive cancellation and server-side constrained decoding are not
  implemented.
```

Replace them with:

```markdown
- Streaming chat prints text deltas only. The provider API assembles bounded
  streamed tool calls and supports cooperative cancellation, and the agent can
  opt into streamed turns with `AgentConfig::stream`. The CLI has no
  interactive cancellation keybinding, and server-side constrained decoding
  is not implemented.
```

### 5.4 `ROADMAP.md`

Replace the two-line item:

```markdown
2. **Streaming follow-ups:** streaming tool calls and interactive cancellation
   on top of the verified text-delta path.
```

with:

```markdown
2. **Streaming follow-ups:** an interactive CLI cancellation keybinding and a
   streamed-tool agent evaluation against a live model on top of the verified
   text-delta path.
```

### 5.5 `AGENTS.md`

(a) In the AI host support bullet, after `bounded streamed tool-call assembly,`
insert `cancellable streams, and opt-in streamed agent turns,`.

(b) In the known-gaps list, replace `streaming tool calls or interactive
cancellation,` with `a CLI cancellation keybinding or live streamed-agent
evidence,` (the preceding `no` is unchanged).

## 6. Commit

Suggested commit message:

```text
feat(ai): make streams cancellable and stream agent turns
```

## 7. Coordination notes

- All implementation changes are confined to `src/ai/**`, `tests/ai.rs`, and
  `docs/ai/**`.
- The new `AgentConfig::stream` field is additive for `..Default::default()`
  callers but breaks a full struct literal; no such literal exists in this
  repository.
- Task ID `T-130` is a proposal. If the core agent's tuple work claims it,
  renumber without changing the content.
