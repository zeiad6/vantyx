# Vantyx Master Engineering Roadmap

- Baseline: `main@fc159e4b10d90074ce7b008d896e2e13a741d950`
- Created: 2026-12-11 (UTC)
- Authority: Kimi K3.1 Pro, chief architect and integration approver
- Execution: GitHub Codespaces and GitHub Actions only for development, builds, tests, benchmarks, security scans, and release validation
- Current stage: **All existing AI/core/tooling tracks are integrated and verified locally in the cloud; integrated PR CI and cross-platform verification are next**

## 1. Goal, acceptance, and non-goals

### Goal

Produce a technically credible integrated Vantyx compiler, interpreter, native backend, AI host, verification system, and documentation set, with security and performance claims backed by reproducible cloud evidence.

### Acceptance

- Preserve working behavior and zero third-party Rust dependencies unless an ADR justifies a change.
- Keep interpreter/native behavior consistent for every supported construct; reject unsupported native constructs with actionable `E0401` diagnostics.
- Integrate existing work without discarding commits or uncommitted changes.
- Resolve or explicitly document every Critical/High audit finding.
- Run the complete quality gate in GitHub-hosted environments and record raw evidence.
- Obtain independent final review before declaring release readiness.
- Generate and verify release artifacts only after explicit release authorization.

### Non-goals for this mission stage

- No direct merge to `main`, force-push, history rewrite, tag, or publication without separate authorization.
- No claim of a sandbox, general native memory reclamation, production readiness, live NVIDIA compatibility, or Windows/macOS support without evidence.
- No attractive-but-unspecified language features, redundant scanners, fake badges, or unmeasured optimizations.

## 2. Ownership map

Only the orchestrator modifies shared status, integration, audit, and conflicting architecture files. Agents must stay within their assigned files and use separate cloud worktrees/branches for implementation.

| Owner | Exclusive implementation scope | Review/support scope |
| --- | --- | --- |
| Kimi / orchestrator | `docs/audit/**`, `AGENT_STATE/**`, `TASKS.md`, `PROJECT_STATUS.md`, integration/conflict resolution, final ADRs and shared architecture decisions | Every diff, integration gate, branch/PR ledger, final acceptance |
| A1 — Nemotron 3.5 Super VL 120B A12B | `src/lexer.rs`, `token.rs`, `parser.rs`, `ast.rs`, `span.rs`, `diagnostic.rs`, `checker.rs`, `types.rs`, `module.rs`, `ir.rs`; frontend/type/IR specifications | `tests/e2e.rs`, `tests/native.rs`, compiler ADRs |
| A2 — Nemotron 3 Ultra 550B A55B | `src/interp.rs`, `value.rs`, `ownership.rs`, `codegen_c.rs`, `copy_tree.rs`, `glob.rs`, `fs_safety.rs`; native runtime/memory design | Native tests, sanitizers, memory benchmarks |
| A3 — Mistral Large 4 | `src/ai/**`, `src/ai_cli.rs`, `docs/ai/**`, `examples/ai/**` | `tests/ai.rs`, loopback provider fixtures, AI security |
| A4 — Nemotron 3.5 Lightning 30B A3B | `tests/**`, `tools/**`, `benchmarks/**`, test infrastructure and benchmark evidence | All implementation diffs for coverage/regression risks |
| A5 — Nemotron 3.5 Super VL 120B A12B | `.github/workflows/**`, security findings/tests, supply-chain and threat-model records | Whole-repository independent security review |
| A6 — MiniMax M3.1 Flash | `README.md`, guides, diagrams, `ROADMAP.md`, `llms.txt`, `docs/AGENT_SKILLS.md`, CLI/REPL/examples and release presentation | Documentation accuracy and usability |
| Final auditor — Nemotron 3.5 Super VL 120B A12B | Read-only final verification report | Independent integrated-system audit; cannot approve its own implementation |

Shared changes to `src/main.rs`, `src/lib.rs`, `src/lint.rs`, `src/repl.rs`, language specification, memory model, ADRs, or CI require an explicit orchestrator assignment before editing.

## 3. Dependency DAG and stage gates

| ID | Task | Owner | Depends on | Gate / status |
| --- | --- | --- | --- | --- |
| P0-01 | Repository forensic baseline and fresh cloud verification | Kimi + A1–A6 | None | **COMPLETE**: `docs/audit/INITIAL_AUDIT.md`; 904 tests; fresh benchmarks |
| P0-02 | Preserve every divergent branch, local commit, and dirty diff in cloud evidence | Kimi | P0-01 | Next; no work discarded |
| P0-03 | Create integration/audit branch and commit baseline audit/evidence | Kimi | P0-01, Git-mutation confirmation | **COMPLETE**: PR #4, commit `c9aae86`, all checks green |
| P0-04 | Integrate later AI security/correctness fixes | Kimi + A3; A5 reviews | P0-03 | **COMPLETE**: merge `43ca334`; 1006 tests and full gate green; independent ACCEPT WITH FOLLOW-UPS; bounded-stdin follow-up in progress |
| P0-05 | Integrate remote core and the 15 preserved local core commits | Kimi + A1/A2; A4 reviews | P0-04 | **COMPLETE**: merges `86bf53c` and `11c1153`; full gates green |
| P0-06 | Review and apply uncommitted T-159 as a separate change | A2 implements; A4/A5 review; Kimi accepts | P0-05 | **COMPLETE**: `907cf03`; focused ASan and corrected RSS evidence (−90.3%/−96.6%/−71.6%) |
| P0-07 | Integrate tooling branch (formatter/LSP/package/test-runner work) | Kimi + A6; A1 reviews shared language changes | P0-06 | **COMPLETE**: 1287 tests, full gate, independent ACCEPT WITH FOLLOW-UPS; canonical tooling IDs T-170–T-183 |
| P0-08 | Establish the integrated clean baseline | Kimi + final independent reviewer | P0-07 | **IN PROGRESS**: integrated PR CI, macOS/Windows matrix, final status/specification sync |
| P1-01 | Harden AI transport and NVIDIA offline configuration | A3; A5 reviews | P0-04 | **IN PROGRESS**: transport fixes and bounded-stdin fix accepted (1010 tests); NIM config example remains; no live claim |
| P1-02 | Pin CI and add PR/security pipelines | A5; A4 validates | P0-08 | Full-SHA actions, least privilege, cargo-audit, scoped cargo-deny, CodeQL, link checks |
| P1-03 | Add Linux/macOS/Windows cloud evaluation | A4 + A5; A2 handles native platform issues | P0-08 | Declare only passing functionality; unavailable checks are explicit |
| P1-04 | Resolve external SonarCloud failure and project identity | Kimi + A4; owner settings if required | P0-08 | SonarCloud and required GitHub checks green or documented exception |
| P2-01 | Fix confirmed frontend/IR correctness and documentation defects | A1; A4 adds regressions | P0-08 | Minimal fixes, parser/checker/IR tests, no semantic regressions |
| P2-02 | Review native ownership/reclamation and implement next justified slice | A2; A4/A5 review | P0-06, P0-08 | Alias/cycle/error-path proof, ASan/UBSan, targeted leaks, RSS data |
| P2-03 | Expand differential fuzzing for newly integrated surfaces | A4; A1/A2 support | P0-08 | Reproducible seeds, timeouts, useful shrinking, zero unexplained skips |
| P2-04 | Address confirmed security findings | A5 with scoped owners | P0-08 | Each finding has regression evidence and updated threat model |
| P3-01 | Improve measured native/interpreter hotspots only | A2; A4 measures | P0-08 benchmark baseline | Meaningful median improvement, identical output, raw results |
| P3-02 | Add controlled scheduled benchmark regression reporting | A4 | P1-02, P3-01 | Noise-tolerant policy; does not fail ordinary PRs on noise |
| P3-03 | Complete offline NVIDIA NIM verification and optional live gate | A3 | P1-01, credential availability | Offline pass; live marked BLOCKED until secret/model support exists |
| P4-01 | Reconcile CLI/REPL/tooling behavior and examples | A6 with A1/A2/A3 as needed | P0-08 | Actual commands tested in cloud; no invented capabilities |
| P4-02 | Rewrite README/status/roadmap/llms.txt and add validated Mermaid diagrams | A6; spec-sync reviewer | P0-08, P2/P3 behavior changes | Implemented/experimental/planned distinctions, links and diagram checks |
| P4-03 | Update agent/skill inventory and add only justified project-local workflows | A6 + Kimi | P1-02 | Validator and `docs/AGENT_SKILLS.md` current; no redundant installs |
| P5-01 | Run full integrated final audit | Final auditor | P1–P4 | Evidence-based ACCEPT / FOLLOW-UPS / REJECT; no self-approval |
| P5-02 | Resolve final Critical/High findings and rerun affected gates | Scoped owners + Kimi | P5-01 | All blockers resolved or explicitly documented |
| P5-03 | Rehearse release artifacts without publishing | A5 + A4 + A6 | P5-01 | Checksums, SBOM, provenance, release notes, reproducibility evidence |
| P5-04 | Request authorization for protected release and publication | Kimi + owner | P5-03 | Separate explicit approval; no automatic tag/release |

## 4. Integration procedure

1. **Freeze and preserve.** Record hashes for every remote branch, create a bundle for the 15 local-only commits, and save the uncommitted T-159 diff. No cleanup/reset of user work.
2. **Baseline commit.** Add the initial audit, roadmap, raw verification summary, and fresh benchmark results to a new integration branch. Push and open a draft PR only after confirmation.
3. **AI first.** Integrate the later AI branch because it contains transport/security corrections and is mostly disjoint from core. Review every security-sensitive diff; do not assume branch claims are correct.
4. **Core next.** Integrate remote core, then the preserved local commits. Native tuple/stdlib/reclamation work changes frontend, IR, runtime, and codegen together, so test after each coherent merge rather than stacking everything first.
5. **T-159 separately.** Apply the saved dirty diff, inspect ownership proofs and cleanup paths, and accept only after independent sanitizer/differential review.
6. **Tooling last.** Integrate formatter/LSP/package/test-runner changes and resolve shared `main.rs`, `lib.rs`, `lint.rs`, specification, CI, and status conflicts centrally.
7. **Rebaseline.** Only now update the canonical feature inventory and test counts. Historical task files retain history but must not be presented as current state.

Every stage records: tree/commit hash, changed files, exact cloud commands and exit codes, raw logs, reviewer verdict, unresolved risks, and the exact next action.

## 5. Cloud verification matrix

### Required integrated gate

```sh
cargo fmt --check --all
cargo build --locked
cargo build --release --locked
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
VANTYX_CC=gcc cargo test --locked --test native
ASAN_OPTIONS=detect_leaks=0:abort_on_error=1 \
UBSAN_OPTIONS=halt_on_error=1:print_stacktrace=1 \
VANTYX_CC="$PWD/tools/clang-sanitize.sh" cargo test --locked --test native
python3 tools/test_differential_fuzz.py
python3 tools/differential_fuzz.py --iterations 100 --seed 1
python3 tools/fuzz_smoke.py --binary target/debug/vantyx
python3 tools/streaming_smoke.py --binary target/debug/vantyx
python3 tools/check_links.py
python3 .opencode/skills/engineering-skill-orchestration/scripts/validate_skills.py --root .opencode/skills
```

All five examples must also match interpreter/native stdout. Newly integrated tooling tests and supported platform matrices join the gate rather than replacing existing checks.

### Performance gate

- Verify output equivalence before every timing run.
- Use the 2026-12-11 cloud baseline as one environment-specific reference, not a universal target.
- Use warm-up, at least five measured runs, median/min/max, environment metadata, and raw JSON/Markdown output.
- Compare changes on the same runner and same batch where possible.
- Reject noisy or semantically unequal results; do not fail normal PRs on small timing variation.

### Security gate

- Keep existing parser fuzz smoke, differential fuzzing, GCC/Clang and ASan/UBSan coverage.
- Add cargo-audit for RustSec and narrowly scoped cargo-deny license/source checks if future dependencies appear.
- Add CodeQL for Rust, Python, and GitHub Actions; generated C remains covered by native differential and sanitizer jobs.
- Keep GitHub secret scanning and push protection enabled. Do not add OSV/Gitleaks/Semgrep without a distinct demonstrated gap.
- Pin every action to a full SHA; isolate release permissions and never expose secrets to untrusted fork PRs.

## 6. Provider and model governance

The six requested model IDs were discovered active in the NVIDIA provider and successfully invoked with tool use:

| Role | Exact provider model ID |
| --- | --- |
| Kimi | `nvidia/moonshotai/kimi-k3.1-pro` |
| A1 / A5 / final auditor | `nvidia/nvidia/nemotron-3.5-super-vl-120b-a12b` |
| A2 | `nvidia/nvidia/nemotron-3-ultra-550b-a55b` |
| A3 | `nvidia/mistralai/mistral-large-4-1t-a52b` |
| A4 | `nvidia/nvidia/nemotron-3.5-lightning-30b-a3b` |
| A6 | `nvidia/minimaxai/minimax-m3.1-flash` |

No fallback model was substituted. Authentication and tool calling succeeded; exact provider context ceilings and sustainable rate limits remain unmeasured and will not be invented. Agent reports require evidence review because a model invocation succeeding does not make its claims correct.

For Vantyx's own NVIDIA integration, no API key or GitHub secret is currently available. Offline NIM configuration and loopback contract tests proceed; live NIM verification is **BLOCKED — credential unavailable** until the owner configures an appropriate secret and supported model.

## 7. Current blockers and decisions

- **Git mutation:** the baseline commit/push/PR and AI merge/push were authorized and completed. Each subsequent integration stage requires its own confirmation.
- **Live NIM:** blocked by absent credentials; continue offline work.
- **External SonarCloud settings:** code changes can address duplication, but project identity/permissions may require the owner's web settings.
- **Windows/macOS native support:** unknown until cloud matrix runs; POSIX native backend must not be advertised as portable by assumption.
- **Release settings and publication:** protected environment/ruleset changes and any release require separate owner authorization.
- **Memory management:** later local reclamation is evidence to review, not proof of general memory safety or leak freedom.

## 8. Evidence ledger

| Artifact | Purpose |
| --- | --- |
| `docs/audit/INITIAL_AUDIT.md` | Baseline, findings, reproductions, corrections, verification criteria |
| `docs/audit/MASTER_ROADMAP.md` | Ownership, dependency DAG, integration and release gates |
| `docs/audit/evidence/2026-12-11/` | Raw cloud environment, statuses, test summaries, curl probe, benchmark logs |
| `benchmarks/results/2026-12-11.{json,md}` | Fresh nine-workload cloud benchmark baseline |
| Stage checkpoints under `AGENT_STATE/CHECKPOINTS/` | Hash, changed files, commands, reviewer verdict, residual risks, next step |
| Pull requests | Traceable integration history and CI evidence; no direct main merge |
| `docs/audit/FINAL_AUDIT.md` | Independent final verdict and remaining limitations |
