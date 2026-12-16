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
| Phase 1 — stabilization (deltas F-01/F-05) | OWNED BY MISSION | the SECURITY.md compiler-trust note and the AI flake guard are the mission branch's T-207; this fork only verifies them on merge |
| Phase A — package management (§10) | **COMPLETE** | T-300/T-301/T-302/T-303 implemented, tested, documented; entries in `TASKS.md` |
| Phase B — CI coverage gaps (F-11/F-12) | **COMPLETE** | T-304 (e2e on the cross-platform matrix) and T-305 (weekly extended fuzz) in `.github/workflows/` |
| MSRV declaration (T-307) | **COMPLETE** | `Cargo.toml` `rust-version = "1.87"`, clippy `incompatible_msrv` evidence |
| Phase C — independent review (Phase 13) | **FIRST PASS COMPLETE** | `REVIEW-FINDINGS.md`: F-R1–F-R8 design findings delivered to the crypto/inference owners before their primitives land; a second pass is due when T-198–T-202 code lands |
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
| T-307 | `Cargo.toml`: declare `rust-version` floor or document MSRV policy (compat matrix gap) | build matrix unaffected; note in COMPATIBILITY_MATRIX |

Removed from this fork's plan: the `SECURITY.md` compiler-trust note (F-10) —
the mission branch already owns it as part of its T-207; duplicating it would
collide in the same file. This fork reviews that wording when it lands instead
of writing it.

Signature/key custody for packages is **explicitly not implemented** until the
owner decides key custody; the plan says so instead of faking signatures.

## 4. Evidence log

| Phase | Command | Result | Date |
| --- | --- | --- | --- |
| 0 | `cargo fmt --check --all` | clean | 2026-12-16 |
| 0 | `cargo build` / `cargo build --release` | Finished (12.43 s / 56.98 s) | 2026-12-16 |
| 0 | `cargo clippy --all-targets -- -D warnings` | zero warnings | 2026-12-16 |
| 0 | `cargo test` | **1298 passed, 0 failed** (722+23+71+198+4+252+28) | 2026-12-16 |
| 0 | `python3 tools/test_differential_fuzz.py` | 9 tests, OK | 2026-12-16 |
| 0 | `python3 tools/differential_fuzz.py --iterations 100 --seed 1` | 100/100 agree | 2026-12-16 |
| 0 | `python3 tools/differential_fuzz.py --iterations 100 --seed 500` | 100/100 agree | 2026-12-16 |
| 0 | `python3 tools/fuzz_smoke.py --binary target/debug/vantyx` | OK: 9 limit cases + 400 mutated inputs | 2026-12-16 |
| 0 | examples differential | all 5 examples ran, 0 failures | 2026-12-16 |
| 0 | ASan/UBSan native suite | 252 passed, 0 failed (531.30 s) | 2026-12-16 |
| A | `cargo test` (final tree, after T-300–T-307) | **1314 passed, 0 failed** (734+23+71+198+4+252+32) | 2026-12-16 |
| A | `cargo test --test native` (final tree) | 252 passed, 0 failed (641.76 s) | 2026-12-16 |
| A | `cargo build --release` | Finished (74 s) | 2026-12-16 |
| A | `python3 tools/test_differential_fuzz.py` | 9 tests, OK | 2026-12-16 |
| A | `python3 tools/differential_fuzz.py --iterations 100 --seed 1` | 100/100 agree | 2026-12-16 |
| A | examples differential | all 5 examples ran, 0 failures | 2026-12-16 |
| A | `python3 tools/fuzz_smoke.py` | OK: 9 limit cases + 400 mutated inputs | 2026-12-16 |
| A | `cargo clippy --all-targets -- -D warnings` | zero warnings | 2026-12-16 |
| A | `python3 tools/check_links.py` | 167 links in 282 files, all resolve | 2026-12-16 |
| B | e2e command rehearsal (`cargo test --test e2e`) | 198 passed, 0 failed | 2026-12-16 |
| B | extended-fuzz sizing measurement (25/300 iterations, cold build) | 0.62864 / 2.224 s per iteration; 55.360 s cold build | 2026-12-16 |
| B | workflow YAML parse (PyYAML) | ci.yml and fuzz-extended.yml parse; structure verified | 2026-12-16 |
| 7 | `cargo test` with `rust-version = "1.85"` | 2 `incompatible_msrv` warnings → floor corrected to 1.87 | 2026-12-16 |

The complete raw log lives at `/tmp/opencode/vantyx-gate.log` for this session;
results are transcribed here verbatim (never paraphrased into a pass). This
independently reproduces the baseline's claimed 1,298-test suite and
sanitizer-clean native suite.

## 5. Sequencing rules

- T-300 → T-301 → T-302 are strictly ordered (manifest → lock → commands).
- T-303 follows T-302. T-304/T-305 are independent of the package work.
- T-307 is independent. T-306 is documentation-only.
- Every task ends with: `cargo fmt --check --all`, `cargo clippy --all-targets
  -- -D warnings`, `cargo test`, plus the task-specific checks above.
- Any task that changes behavior updates `TASKS.md` and `PROJECT_STATUS.md` in
  the same commit.