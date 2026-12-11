# Vantyx Initial Engineering Audit

- Audit date: 2026-12-11 (UTC)
- Baseline: `zeiad6/vantyx` `main` at `fc159e4b10d90074ce7b008d896e2e13a741d950`
- Chief architect: Kimi K3.1 Pro
- Execution: GitHub Actions evidence plus a clean GitHub Codespace; no project build, test, benchmark, or security probe ran on the user's local machine
- Status: **baseline established; implementation has not started**
- Maturity decision: functional pre-1.0 prototype; **not release-ready**

## 1. Method and evidence rules

The repository inventory, Cargo manifests and lockfile, compiler and runtime modules, AI host, tests, fuzzers, benchmarks, examples, documentation, agent definitions, skills, workflows, Git history, branches, tags, issues, pull requests, repository settings, and CI logs were inspected. Six scoped NVIDIA-hosted agents assisted with read-only reviews. Their reports were treated as hypotheses, not accepted automatically; conflicting branch and test-count claims were checked against an exact export of the baseline commit and cloud execution.

Evidence labels used below:

- **CONFIRMED**: direct source/settings evidence or an observed cloud command/API result.
- **SUSPECTED**: plausible from source but still needs the stated reproduction.
- **UNKNOWN**: unavailable input, platform, credential, or execution evidence.

Raw cloud evidence is under `docs/audit/evidence/2026-12-11/`. Fresh benchmark output is under `benchmarks/results/2026-12-11.{json,md}`. Historical results remain historical claims until reproduced.

## 2. Verified baseline

### 2.1 Source and repository state

| Item | Observed state |
| --- | --- |
| Commit / branch | `fc159e4b10d90074ce7b008d896e2e13a741d950` on `main` |
| Implementation | Rust 2024 edition; one library and one CLI binary; zero third-party Rust packages in `Cargo.lock` |
| Native backend | GNU C11 through the system C compiler; libc/libm only |
| Cloud toolchain | `rustc`/`cargo` 1.100.0, clang 18.1.3, GCC 13.3.0, Python 3.14.2, Linux x86_64 |
| GitHub-hosted CI toolchain | `rustc`/`cargo` 1.100.0, Ubuntu clang 21.1.8 in run 46195910135 |
| Existing CI | Run 46195910135 succeeded on the baseline commit: Build/test/lint and ASan/UBSan jobs |
| Active branches | `main`, `vantyx-ai-agent`, `vantyx-core-agent`, `vantyx-tooling-agent`; substantial divergence remains |
| Local pre-existing work | Fifteen core commits after remote `ce14b2f`, plus uncommitted T-159 edits in seven files; preserved and not used as the main baseline |
| Tags / releases | Tag `v0.1.0` exists; releases API returns no releases |
| Open PR / issue | Draft PR #2; issue #1 retains obsolete Auren-era limitations |

### 2.2 Fresh cloud verification

The following commands ran in the clean Codespace on 2026-12-11. All exited zero unless explicitly noted.

| Check | Observed result |
| --- | --- |
| `cargo fmt --check --all` | Clean |
| `cargo build --locked` | Passed |
| `cargo test --locked` | **904 passed, 0 failed**: 514 library + 16 CLI + 63 AI + 145 e2e + 166 native; 0 doc-tests |
| `VANTYX_CC=gcc cargo test --locked --test native` | **166 passed** |
| Clang ASan/UBSan native suite, leak detection disabled | **166 passed** |
| `python3 tools/test_differential_fuzz.py` | 9 tests passed |
| `python3 tools/differential_fuzz.py --iterations 100 --seed 1` | 100/100 cases agreed; 0 rejected by both engines |
| `python3 tools/fuzz_smoke.py --binary target/debug/vantyx` | 9 depth/limit cases and 400 random/mutated inputs produced controlled diagnostics |
| `python3 tools/streaming_smoke.py --binary target/debug/vantyx` | Incremental HTTP and HTTPS deltas passed |
| Agent-skill validator | 13 skills valid |
| `python3 tools/check_links.py` | 138 relative links in 226 Markdown files resolve |
| `cargo clippy --all-targets --locked -- -D warnings` | Clean |
| `cargo build --release --locked` | Passed |
| Five `examples/*.vtx` interpreter/native comparisons | All five exit zero with byte-identical stdout |

The initial cloud command was terminated by the orchestrator's 120-second wrapper after formatting and the debug build; it was resumed from the unexecuted test step with a longer timeout. This wrapper timeout is not a test failure. Exact statuses are in `summary.tsv`.

### 2.3 Fresh cloud benchmark baseline

`python3 benchmarks/run.py --reps 5` ran in an isolated source export after building the required release binary. The runner verified identical output before timing, discarded one warm-up, and recorded five measured runs, build times, binary sizes, and peak RSS. Environment: AMD EPYC 7763, 2 cores, approximately 8 GiB RAM, Linux x86_64.

| Workload | Interpreter median ms | Native median ms | Python median ms | C median ms | Rust median ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| arith_loop | 576.835 | 1.968 | 207.871 | 2.039 | 2.420 |
| enum_ops | 673.766 | 3.026 | 141.084 | 3.538 | 3.824 |
| fib | 94.181 | 1.342 | 19.801 | 0.921 | 1.113 |
| list_ops | 229.095 | 1.831 | 82.225 | 1.695 | 1.923 |
| map_ops | 48.535 | 1.115 | 15.498 | 0.881 | 1.199 |
| struct_ops | 268.492 | 4.139 | 83.445 | 4.622 | 4.961 |
| string_ops | 33.643 | 1.386 | 18.471 | 0.840 | 1.186 |
| string_interp | 226.187 | 41.598 | 71.791 | 17.812 | 16.909 |
| display_ops | 6.980 | 1.939 | 15.009 | 1.356 | 1.300 |

These are single-machine measurements, not general competitive claims. Interpreter timing includes parsing/checking and process startup; native timing is a prebuilt executable. Map peers use hash maps while the interpreter is the linear semantic reference. The runner's first invocation correctly refused to run because the release binary was absent; after the prerequisite build, the recorded run succeeded. No optimization claim is based on the failed setup invocation.

### 2.4 Architecture and behavior that must not regress

- The checked AST interpreter is the semantic oracle; supported native programs must preserve exit code and stdout, and unsupported constructs must fail explicitly with `E0401` help.
- Frontend: indentation-aware lexer, Pratt parser, spans/diagnostics, bounded file modules, gradual checker, enums/patterns/guards, statement-position result propagation, and typed IR.
- Runtime: permanent list/map contracts, lexical function frames, checked arithmetic and resource limits, recursive/cyclic display and equality, reference semantics, and host-privileged filesystem builtins.
- Native: statically typed scalars/strings/lists/maps/structs/enums, typed IR and GNU C11, checked evaluation order, scalar-key map hash index, nested display-temporary frees, and T-121 owned print renderings. Native tuples remain rejected on this baseline.
- Memory: ADR-0056 Stage 1 ownership facts and partial Stage 2 (T-121) exist on main. T-151–T-159 are later local work, not baseline features. No general reclamation, arena, refcount collector, tracing GC, or interpreter cycle collector exists.
- AI host: offline-first provider abstraction, strict JSON/schema/extraction, streaming/SSE, bounded retries/budgets/agents, embeddings/cache, BM25/vector/hybrid RAG/evaluation, grounded answers, model cache/inspection, datasets, typed tools, and redacted metrics.
- Tooling: CLI, REPL, linter, examples, fuzzers, and thirteen project-local skills. Formatter, package manager, LSP, and test-runner work exists only on the later tooling branch, not this baseline.

## 3. Findings

No Critical code vulnerability was confirmed during Phase Zero. High-severity integration and release-readiness issues remain open and block any production/release claim.

### F-001 — High — Security fixes and feature tracks are divergent and unmerged (CONFIRMED)

- **Location:** GitHub compare API for `main...vantyx-ai-agent`, `main...vantyx-core-agent`, `main...vantyx-tooling-agent`; local branch `01ebc28` and seven dirty files.
- **Explanation:** Later AI work is 48 commits ahead/1 behind main; remote core is 21 ahead/10 behind; tooling is 17 ahead. Local core adds another 15 commits and uncommitted T-159 work. The later AI history includes fixes for curl configuration, HTTP framing, loopback resolution, retry bounds, model hashing, dataset byte caps, and retrieval ordering. These are not in the baseline.
- **Reproduction:** `gh api repos/zeiad6/vantyx/compare/fc159e4...6960af1` and the corresponding core/tooling comparisons; `git status --short` on the preserved local checkout.
- **Impact:** Auditing or extending only main would duplicate fixes and discard verified work; merging everything without order risks semantic conflicts and unreviewed memory-safety changes.
- **Correction:** Preserve bundles/diffs, then integrate on a non-main cloud branch in dependency order: later AI security fixes, remote and local core, local T-159 as a separate reviewed change, then tooling. Resolve shared specification/status files centrally. Do not force-push or rewrite history.
- **Verification:** Each integration stage has a clean diff, full cloud gate, differential fuzzing, GCC and ASan/UBSan native suites, and independent review before the next stage.

### F-002 — High — No verifiable release pipeline or release artifact exists (CONFIRMED)

- **Location:** `.github/workflows/` contains only `ci.yml`; releases API returns `[]`; no release environments or rulesets were returned.
- **Explanation:** There is no tag-triggered full gate, release artifact build, checksum file, SBOM, provenance attestation, or published release notes. A tag alone does not establish binary-to-source provenance.
- **Reproduction:** `gh api repos/zeiad6/vantyx/releases` returns an empty array; `gh api repos/zeiad6/vantyx/environments` and `/rulesets` return no entries.
- **Impact:** No artifact can currently be presented as verified or reproducible; release approval and artifact integrity are unproven.
- **Correction:** Add a least-privilege tag-only release workflow after the integrated gate: build supported targets, checksums, SPDX/CycloneDX SBOM, provenance using GitHub artifact attestation, release notes, and a protected release environment. Pin every action to a full commit SHA.
- **Verification:** A non-publishing rehearsal produces and verifies artifacts and attestations. Actual tagging/publication requires separate owner authorization.

### F-003 — Medium — HTTPS curl consumes user configuration (CONFIRMED on main)

- **Location:** `src/ai/http.rs:527-542` and `:655-672`; no leading `--disable` argument.
- **Explanation:** Curl reads user/environment curl configuration before command-line options. A proxy, output option, or TLS-weakening option can alter a request carrying an API key. The later AI branch already adds `base_curl_command` with `--disable` first and a regression test.
- **Observed reproduction:** In the cloud baseline, a temporary `.curlrc` containing `proxy = "http://127.0.0.1:9"` was used with endpoint `https://example.invalid/v1`. `vantyx ai models` exited 1 and reported `Failed to connect to 127.0.0.1 port 9`, proving that the injected proxy was consumed. No credential or real service was used. Raw output: `curl-config-probe.*` in the evidence directory.
- **Impact:** Requests can be redirected or behavior changed by ambient configuration; this is a credential-handling and transport-integrity risk, not evidence of a remote exploit by itself.
- **Correction:** Integrate the later AI `--disable` fix and its test rather than writing a competing implementation. Review the related framing/redaction fixes in the same integration.
- **Verification:** Unit test asserts `--disable` is first; the proxy probe no longer reaches the injected proxy; all offline AI and streaming tests pass.

### F-004 — Medium — CI supply-chain inputs are mutable (CONFIRMED)

- **Location:** `.github/workflows/ci.yml:21,92` uses `actions/checkout@v7`; `:23-27` and `:94-98` install unversioned clang with `apt-get`.
- **Explanation:** The action tag and OS package version are not immutable inputs. The later tooling branch already pins checkout to `3d3c42e5aac5ba805825da76410c181273ba90b1` (`v7`).
- **Reproduction:** Inspect the workflow `uses:` and apt lines; query `repos/actions/checkout/git/ref/tags/v7` for the immutable commit.
- **Impact:** Upstream retargeting or repository changes can alter the code executed in CI and reduce reproducibility. This is missing hardening, not a claim that the upstream is compromised.
- **Correction:** Reuse the verified checkout SHA; record and constrain the native toolchain by runner image/version or a pinned toolchain source/container where practical. Keep least-privilege `contents: read` and isolate publishing jobs.
- **Verification:** Workflow lint confirms every `uses:` has a 40-hex SHA; logs record exact toolchain versions and release artifacts are reproducible within the declared environment.

### F-005 — Medium — Main is not protected and release approval is not separated (CONFIRMED)

- **Location:** GitHub branch protection API returns `404 Branch not protected`; no rulesets or environments.
- **Explanation:** CI is not backed by an enforced review/status policy in repository settings, and there is no protected release environment.
- **Reproduction:** `gh api repos/zeiad6/vantyx/branches/main/protection`; `/rulesets`; `/environments`.
- **Impact:** A green workflow alone does not prevent unreviewed changes or unauthorized publication.
- **Correction:** After owner approval, protect main with required reviews and the integrated checks, disallow force pushes/deletions, and create a protected release environment. Do not change these settings during the read-only audit.
- **Verification:** API shows required checks/reviews and release-environment protection; a test PR cannot bypass them.

### F-006 — Medium — Verification is Linux-only and lacks dedicated security/performance/release pipelines (CONFIRMED)

- **Location:** `.github/workflows/ci.yml` jobs `test` and `sanitizers`, both `ubuntu-latest`.
- **Explanation:** Existing CI is useful but does not establish Windows/macOS behavior, dependency/license review, CodeQL analysis, scheduled benchmark regression policy, or release artifacts. CodeQL currently documents support for Rust 2021/2024, Python, C/C++, and GitHub Actions, so Rust/Python/Actions analysis is applicable; generated C still requires the existing sanitizer/differential gates.
- **Reproduction:** Inspect the workflow matrix and GitHub code-scanning API (`no analysis found`).
- **Impact:** Platform claims and supply-chain assurance are unsupported; regressions can escape the single Linux configuration.
- **Correction:** Add staged PR, cross-platform, security, scheduled performance, and release workflows. Declare only platforms whose required tests pass. Avoid redundant scanners: cargo-audit for RustSec, narrowly scoped cargo-deny license/source checks, CodeQL for Rust/Python/Actions, existing clippy/fuzzers/sanitizers, and GitHub secret scanning/push protection. OSV/Gitleaks/Semgrep remain optional unless a distinct gap is demonstrated.
- **Verification:** Required jobs pass on each declared platform; unavailable tools are marked skipped/unavailable, never passed.

### F-007 — Medium — Draft PR #2 has a failing external quality gate (CONFIRMED)

- **Location:** PR #2 / SonarCloud check run `141131377348`; project id `zeiad6_auren`.
- **Explanation:** Both GitHub CI jobs pass, but SonarCloud reports 3.5% duplication on new code against a 3% threshold. The external project still uses the old Auren identifier.
- **Reproduction:** `gh pr checks 2`; inspect the check-run output API.
- **Impact:** The branch is not integration-ready even though GitHub Actions is green; external analysis also needs ownership and naming reconciliation.
- **Correction:** Review actual duplication and reduce it only where doing so improves maintainability; never weaken tests or suppress findings indiscriminately. Reconcile the Sonar project/settings through the authorized owner interface.
- **Verification:** SonarCloud and all required GitHub checks pass on the integrated PR, or the owner documents an explicit scoped exception.

### F-008 — Medium — Status and release documentation materially trail implementation (CONFIRMED)

- **Location:** `PROJECT_STATUS.md:3,273` retains 789-test/165-native claims while the baseline executes 904/166; issue #1 lists removed features as absent; tag/release claims disagree with the empty releases API.
- **Explanation:** Main includes later AI modules and behavior not reflected in older overview sections. Local and branch documents describe still different snapshots, including T-151–T-159 and native tuples that are not on main.
- **Reproduction:** Compare `PROJECT_STATUS.md` with the fresh cloud test log, `src/ai/`, `src/ir.rs:836-841`, and the releases/issues APIs.
- **Impact:** Users and agents can target the wrong feature set or make unsupported safety/performance claims.
- **Correction:** Rebaseline only after integration: record commit, platform, exact commands and test counts; distinguish implemented, branch-only, experimental, planned, and removed features; update README, status, tasks, llms.txt, issue #1, and release notes together.
- **Verification:** `spec-sync-auditor` independently checks claims against code and cloud logs; documentation link checker and examples remain green.

### F-009 — Medium — Native and interpreter memory growth remains an architectural limit (CONFIRMED)

- **Location:** `docs/decisions/ADR-0056-native-memory-reclamation-strategy.md`; `src/value.rs`; `src/codegen_c.rs` allocation sites.
- **Explanation:** Main has ownership facts (T-122) and only the T-121 Stage-2 slice plus nested display frees. General native allocations and interpreter `Rc` cycles still leak. Later T-151–T-159 work is not merged and needs independent ownership review rather than blind acceptance.
- **Reproduction:** Inspect ADR-0056 and the exact main `ownership.rs`/print-owned code. Existing ASan/UBSan runs intentionally disable leak detection; therefore they do not prove leak freedom.
- **Impact:** Long-running processes can exhaust memory; an unsafe later reclamation optimization could instead introduce use-after-free if aliases are misproved.
- **Correction:** Integrate each later reclamation slice separately with generated-C ownership pins, differential tests, sanitizer evidence, and focused RSS measurements. Then design Stage 3; do not jump to refcount/GC without the required ADR and root/cycle design.
- **Verification:** No UAF/double-free under ASan/UBSan, identical output/exit behavior, targeted leak checks where applicable, and raw memory measurements. Documentation continues to list all remaining leaks.

### F-010 — Low — Scalar-key map hashing is deterministic and structural keys remain linear (CONFIRMED)

- **Location:** `src/codegen_c.rs:5584-5601` and structural lookup paths; ADR-0016.
- **Explanation:** Scalar strings use fixed-seed FNV-1a; adversarial collisions can degrade open-addressing probes. Struct/enum/list/map keys retain structural linear search. This is a complexity/CPU-exhaustion risk, not demonstrated memory corruption.
- **Reproduction:** Source inspection and a future bounded adversarial-key benchmark; no collision claim was executed in Phase Zero.
- **Impact:** Untrusted key workloads can cause CPU degradation and unpredictable latency.
- **Correction:** First measure; then evaluate per-process seeding without changing iteration order or output, and separate structural-key algorithm work from correctness fixes.
- **Verification:** Differential output is unchanged, adversarial and ordinary workloads are measured with raw results, and hash-flooding tests stay bounded.

### F-011 — Low — IR module header rejects all maps in prose although typed maps are supported (CONFIRMED)

- **Location:** `src/ir.rs:5-6` versus `src/ir.rs:830-834` and map lowering/codegen.
- **Explanation:** The header says ``Any` and `Map` are rejected`, but the implementation supports `Map[K,V]` for statically known key/value types and rejects dynamic maps.
- **Reproduction:** Compare the header with `native_type` and existing native map tests.
- **Impact:** Misleading internal documentation can cause incorrect backend assumptions or duplicate work.
- **Correction:** Change only the prose to distinguish typed maps from `Map[Any,*]`; no semantic change.
- **Verification:** Native map differential tests remain green and spec-sync review agrees.

### F-012 — Informational — NVIDIA NIM is configurable through the generic adapter, but live Vantyx-to-NVIDIA verification is blocked (CONFIRMED)

- **Location:** `src/ai/config.rs:19-30,71-110`; `src/ai_cli.rs:73-84`; `src/ai/openai.rs`.
- **Explanation:** Base URL, model, API-key environment variable, total timeout, retry count, token limit, and streaming are configurable. Connect timeout is derived as `min(total timeout, 10s)`, not independently configured; model capabilities are static adapter capabilities plus runtime checks, not reliable per-model discovery. No dedicated NVIDIA provider is required if the OpenAI-compatible contract is honored.
- **Reproduction:** Source inspection and provider model discovery for the six agent models. `NVIDIA_API_KEY`, `VANTYX_AI_API_KEY`, and `MY_API_KEY` are unset locally and in the Codespace; `gh secret list` returns no repository secrets. Values were never read or printed.
- **Impact:** Offline configuration and loopback tests can be verified, but a live NIM compatibility claim cannot. The successful agent invocations prove the configured OpenCode provider path, not Vantyx's own HTTP client against NIM.
- **Correction:** Add an offline NVIDIA configuration example and loopback contract tests without hardcoded keys/models. Await an explicitly provided GitHub secret for a controlled live check.
- **Verification:** Live model listing/chat/streaming/extraction/embeddings only when credentials and model support exist; otherwise mark `BLOCKED — credential unavailable`, never passed.

### F-013 — Informational — Host-privileged language I/O is not a sandbox (CONFIRMED design limit)

- **Location:** `docs/security.md`, `src/fs_safety.rs`, `src/copy_tree.rs`, filesystem builtin implementations.
- **Explanation:** Vantyx source can perform file and directory operations with process privileges. Root-refusal and symlink guards are narrow safety checks, not confinement; check-then-act races remain.
- **Reproduction:** Source/docs inspection. Existing root-symlink tests demonstrate that root links are unlinked without following their targets.
- **Impact:** Untrusted programs require OS-level isolation; accidental destructive operations remain possible.
- **Correction:** Preserve explicit documentation and consider a separately specified capability model before claiming untrusted execution support. Do not advertise a sandbox.
- **Verification:** Security documentation, destructive-operation tests, and any future capability tests match actual OS behavior.

### F-014 — Informational — Existing skills cover the mission; no external installation is justified yet (CONFIRMED)

- **Location:** `.opencode/skills/`, `docs/AGENT_SKILLS.md`, skills.sh leaderboard, OpenCode V2 skills documentation.
- **Explanation:** Thirteen project-local skills already cover Rust forensics, compiler work, memory safety, AI, security, benchmarking, cross-platform work, recovery, and orchestration. The validator passes all thirteen. Popular external skills do not establish a unique missing Vantyx capability.
- **Reproduction:** Cloud skill validation and inventory review.
- **Impact:** Installing overlapping packages would add supply-chain and maintenance risk without measurable value.
- **Correction:** Reuse and improve project skills; add a small project-local release/CI skill if a repeated workflow emerges. Reassess external options only against a concrete missing capability, license, source reputation, and validation plan.
- **Verification:** Updated `docs/AGENT_SKILLS.md` records purpose, activation, owner, and validation status; no package installer was executed.

## 4. Rejected or unproven allegations

The following agent hypotheses are **not** audit findings without further evidence:

1. **Root-symlink recursive-removal divergence — refuted.** `tests/e2e.rs:2112` and `tests/native.rs:3604` explicitly cover a root symlink and require the link to be removed while target data survives. The fresh full suites passed. Native `vantyx_remove_tree` uses `lstat` and unlinks links; the interpreter test confirms matching behavior.
2. **Current slot-pointer use-after-free — unproven.** Inspected list-slot uses write/dereference immediately and expose no user-held interior pointer. A future optimization must preserve that rule, but no current exploit was demonstrated.
3. **Independent 128-frame display/equality overflow — unproven.** The arrays exist, but value display/equality also returns at depth greater than 64. A valid program showing semantic divergence beyond the existing depth policy is still needed.
4. **T-151–T-159 or native tuples on main — false.** Main contains T-121/T-123 but native tuple types are explicitly rejected at `src/ir.rs:836-841`; the later reclamation slices exist only in the preserved core line.
5. **Main has 789 tests — stale documentation, not observed behavior.** The exact baseline has 904 passing tests; 789 is the older count recorded in status documents.

## 5. Current release decision and next gate

**Release readiness: BLOCKED.** F-001 through F-009 must be resolved or explicitly accepted with a documented reason. The next authorized step is an integration/audit branch, not a direct main merge. The master dependency and ownership plan is in `docs/audit/MASTER_ROADMAP.md`.

Before any implementation PR is marked ready, it must include:

1. A clean integrated source baseline preserving all existing work.
2. Full cloud debug/release, fmt, clippy, unit/integration/e2e/native, GCC, ASan/UBSan, fuzzer, examples, skill, and link gates.
3. Independent diff review, especially for AI transport and native reclamation.
4. Honest platform and benchmark claims with raw evidence.
5. Updated `TASKS.md`, `PROJECT_STATUS.md`, specification/ADRs where behavior changes, and a final independent audit.

No main merge, tag, release, history rewrite, or publication is approved by this document.
