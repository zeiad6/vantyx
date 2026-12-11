# ADR-0067: Bounded persistent agent checkpoints

- Status: Accepted and implemented by T-166; integrated in `43ca334`
- Date: 2026-12-11
- Related: ADR-0015, ADR-0060, ADR-0066, T-166, `src/ai/agent.rs`, `src/ai/atomic.rs`

## Context

Bounded agents can already stop on step, tool, token, time, cancellation, and loop-detection limits. A process failure otherwise discards all useful progress, while naïve persistence can serialize secrets, prompts, tool results, or unbounded state and can resume with incompatible provider behavior.

The required capability is operational continuity, not an exactly-once transaction system or a general workflow database.

## Decision

Persist a bounded, metadata-only checkpoint with strict versioned JSON validation:

- Include provider/model compatibility data, a bounded system-prompt representation, usage counters, limits, and the metadata required to resume the agent loop. Do not serialize API keys, raw prompts, responses, tool arguments/results, or retrieved documents.
- Enforce the existing state-size, nesting, string, and collection limits while reading and writing. Use owner-only same-directory exclusive temporary files and atomic replacement; reject temporary symlinks and invalid persisted state.
- Resume only when provider, model, and system-prompt compatibility checks pass. Restore budget accounting before another provider call, preserve cancellation, and retain repeated-batch/loop detection.
- A resumed run remains bounded by its original step/tool/token/wall-clock rules. State is not encrypted, and checkpoints are not an authorization boundary.

This deliberately favors minimal recoverability over a richer but riskier execution journal.

## Consequences

- A caller can resume bounded work without storing model payloads or credentials in the checkpoint.
- A crash during a tool batch can repeat that batch. The format provides no exactly-once, transactional, or side-effect-deduplication guarantee.
- Checkpoint files may reveal model/configuration metadata and must be protected by the caller. Encryption, OS key wrapping, and tenant isolation remain future work.
- Tests cover round trips, malformed/oversized state, compatibility refusal, private atomic writes, budget restoration, and loop bounds. The integrated cloud suite and independent AI review passed.

## Reversal and follow-up

Callers can disable persistence without changing the agent loop. Exactly-once tool semantics would require a separate design for idempotency, durable tool transactions, or user-confirmed replay. Encryption and multi-tenant persistence require a separate threat model and ADR.
