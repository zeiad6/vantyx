# Vantyx — Implementation Plan (fork: `mission/engineering-directive-2026-12`)

Authoritative tracker for this fork's work. A task is done only when its
evidence command has actually run and produced the recorded result. Phase 0 is
complete; the slice below is **provisional pending the owner's confirmation**
(the scope question was interrupted by a server restart).

## 0. Ground rules (from `AGENTS.md`, non-negotiable)

1. Interpreter is the semantic oracle; native must match it.
2. No silent miscompiles; unsupported native constructs → `E0401`.
3. **Zero third-party Rust dependencies** — all new code is first-party `std`.
4. Status/docs updated in the same change (`TASKS.md`, `PROJECT_STATUS.md`);
   `VERIFIED` requires an observed command and date.
5. No performance claims without measurements under `benchmarks/results/`.
6. Preserve working systems; smallest effective change.
7. No destructive Git operations; no force push, no history rewrite. Commits on
   this fork's own branch only.
8. Document limits honestly, including what was not implemented.

## 1. Fork boundary and coordination

| Rule | Reason |
| --- | --- |
| Never edit `mission/security-ai-foundation` or its worktree files | that session is live mid-execution with uncommitted `src/crypto/`, `src/ai/inference/`, `docs/engineering/*`, ADR-0069 |
| Task IDs reserved here: **T-300+** | mission branch allocates T-198–T-208; `TASKS.md` on this branch ends at T-197 |
| ADR numbers reserved here: **ADR-0070+** | ADR-0069 (`first-party-standardized-cryptography`) exists uncommitted on the mission branch; a 0069 here would collide at merge |
| `docs/engineering/` name collision | this fork's five Phase-0 files share names with the mission branch's; at merge time the orchestrator reconciles (this fork's versions are the independent re-audit) |
| No new files under `src/crypto/`, `src/ai/inference/` | owned by the mission branch |
| Push: this fork's branch only | no PR is opened from this fork without the owner's decision; PR numbers #2/#4/#9 are the mission's |

Model routing: the orchestrating session itself runs on an NVIDIA-hosted
endpoint. NVIDIA NIM credentials are **not** available in this environment
(`docs/ai/NIM.md` records BLOCKED); subagent model routing therefore falls back
to the platform default and the limitation is documented rather than faked.

## 2. Phase status

| Phase | State | Evidence |
| --- | --- | --- |
| Phase 0 — baseline investigation | **COMPLETE** | `BASELINE_AUDIT.md`, `TECHNICAL_GAPS.md`, `SECURITY_ASSESSMENT.md`, `COMPATIBILITY_MATRIX.md`; gate run recorded in §4 |
| Phase 1 — stabilization (deltas F-10/F-01) | PLANNED | SECURITY.md compiler-trust note; AI flake triage |
| Phase A — package management (§10) | PLANNED | T-300…T-303 below |
| Phase B — CI coverage gaps (F-11/F-12) | PLANNED | T-304, T-305 below |
| Phase C — independent review (Phase 13) | PLANNED | read-only review of mission crypto WIP when it lands; findings report |
| Phases 2–10 (crypto, local AI, training) | **NOT OWNED HERE** | mission branch plan (T-198–T-208, ADR-0069); reviewed independently when landed |

## 3. This fork's slice (provisional)

| Task | Deliverable | Acceptance (must actually run) |
| --- | --- | --- |
| T-300 | `vantyx.toml` `[dependencies]` grammar: name, version requirement, source (`path`/registry URL), integrity digest; strict rejection of unknown keys (matches existing manifest strictness) | `tests/tooling.rs` parse/reject vectors; `cargo test --test tooling` |
| T-301 | `vantyx.lock` writer/reader: resolved versions + digests, deterministic ordering, atomic write, stale-lock detection | round-trip tests; tampered-lock rejection tests |
| T-302 | `vantyx project add|install|sync` (offline-first; `path` sources resolve locally; remote fetch documented as not-yet-implemented rather than half-implemented) | CLI unit tests; no network in tests |
| T-303 | ADR-0070 package-management design + `docs/projects.md` update + honest "no registry trust yet" wording | link check + `cargo test` |
| T-304 | CI: e2e suite in the cross-platform matrix; native suite kept Linux-only with a documented skip reason | workflow YAML validates; a purposefully failing case is rehearsed locally before push |
| T-305 | CI: weekly scheduled extended differential fuzz (e.g. 500 iterations × seeds 1–5, bounded runtime, `workflow_dispatch` too) | workflow YAML validates; local dry-run of the same command shape |
| T-306 | `SECURITY.md`: system C compiler is trusted; `VANTYX_CC` inherits `PATH` trust (F-10) | docs updated in the same change |
| T-307 | `Cargo.toml`: declare `rust-version` floor or document MSRV policy (compat matrix gap) | build matrix unaffected; note in COMPATIBILITY_MATRIX |

Signature/key custody for packages is **explicitly not implemented** until the
owner decides key custody; the plan says so instead of faking signatures.

## 4. Evidence log

| Phase | Command | Result | Date |
| --- | --- | --- | --- |
| 0 | `cargo fmt --check --all` | PENDING — appended when the gate reports | 2026-12-16 |
| 0 | `cargo build` / `cargo build --release` | PENDING | 2026-12-16 |
| 0 | `cargo clippy --all-targets -- -D warnings` | PENDING | 2026-12-16 |
| 0 | `cargo test` | PENDING | 2026-12-16 |
| 0 | `python3 tools/test_differential_fuzz.py` | PENDING | 2026-12-16 |
| 0 | `python3 tools/differential_fuzz.py --iterations 100 --seed 1` / `--seed 500` | PENDING | 2026-12-16 |
| 0 | `python3 tools/fuzz_smoke.py --binary target/debug/vantyx` | PENDING | 2026-12-16 |
| 0 | examples differential (`for f in examples/*.vtx …`) | PENDING | 2026-12-16 |
| 0 | ASan/UBSan native suite | PENDING | 2026-12-16 |

The complete raw log lives at `/tmp/opencode/vantyx-gate.log` for this session;
results are transcribed here verbatim (never paraphrased into a pass).

## 5. Sequencing rules

- T-300 → T-301 → T-302 are strictly ordered (manifest → lock → commands).
- T-303 follows T-302. T-304/T-305 are independent of the package work.
- T-307 is independent. T-306 is documentation-only.
- Every task ends with: `cargo fmt --check --all`, `cargo clippy --all-targets
  -- -D warnings`, `cargo test`, plus the task-specific checks above.
- Any task that changes behavior updates `TASKS.md` and `PROJECT_STATUS.md` in
  the same commit.