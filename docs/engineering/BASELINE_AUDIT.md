# Vantyx — Baseline Engineering Audit (independent re-audit)

- Audit date: 2026-12-16 (UTC)
- Audited baseline: this branch, forked from `mission/security-ai-foundation` at
  `71e7636` (which is `main@fc159e4` + 30 unpushed commits: T-197 payload
  reclamation, IR refactor, secure CI workflows, formatter/LSP/test-tooling
  integration, NIM configuration, output-hardening).
- Auditor: forked engineering session (`mission/engineering-directive-2026-12`).
  Every entry below was re-observed by this session from source, git, or the
  documented gate. Nothing is copied from another session's audit; where the two
  agree it is recorded as corroboration, not as evidence.
- Labels: **CONFIRMED** (observed here), **CORROBORATED** (observed here and
  matches an independent prior record), **PENDING** (evidence command running,
  not yet reported), **UNKNOWN** (not inspected).

## 1. Method and host

Complete tracked tree inspected: `Cargo.toml`/`Cargo.lock`, all 55 `src/*.rs`
core files plus `src/ai/*`, all five test binaries, all Python tools, all
examples, all four GitHub Actions workflows, all 68 ADRs, `AGENTS.md`,
`PROJECT_STATUS.md`, `TASKS.md`, `.opencode/agents/` and `.opencode/skills/`.
Git history, branches, worktrees, tags and all open pull requests inspected.

Host: Linux aarch64, `rustc`/`cargo` 1.99.1, clang 21.1.8, GCC available,
Python 3. `rustc --version`, `clang --version`, `uname -m` observed.

## 2. Repository state

| Item | Observed state | Label |
| --- | --- | --- |
| Audited commit | `71e7636` (30 commits ahead of `main@fc159e4`; unpushed) | CONFIRMED |
| Third-party dependencies | **0** — `Cargo.lock` contains only `vantyx 0.1.0` | CONFIRMED |
| License / edition | MIT, Rust 2024 edition | CONFIRMED |
| Release profile | `lto = true`, `codegen-units = 1`, `panic = "abort"` | CORROBORATED |
| Tags | `v0.1.0`; no GitHub releases | CONFIRMED |
| Implementation size | 55 core files; largest `codegen_c.rs` 301,187 B, `checker.rs` 214,783 B, `ir.rs` 151,524 B, `interp.rs` 146,401 B, `ai_cli.rs` 133,025 B | CONFIRMED |
| Test sources | `tests/ai.rs` 4,687 L, `tests/e2e.rs` 5,962 L, `tests/native.rs` 8,848 L, `tests/tooling.rs` 864 L, `tests/lsp.rs` 384 L | CONFIRMED |
| `unsafe` blocks in `src/` | none (only test-name/comment matches) | CONFIRMED |

## 3. Verified capability matrix

| Area | Actual state (evidence) | Label |
| --- | --- | --- |
| Pipeline | lexer → parser → checker → interpreter; typed IR → GNU C11 native backend (`src/lib.rs`, `src/ir.rs`, `src/codegen_c.rs`) | CONFIRMED |
| Native boundary | statically typed subset; unsupported constructs rejected with `E0401` | CORROBORATED |
| Memory | staged reclamation only: `src/ownership.rs` (ADR-0056 Stage 1 facts, verifier not wired to codegen), ADR-0054 display temporaries, T-121 top-level `print`, T-197 literal-container payload release; no GC, no arenas, no refcount | CONFIRMED |
| CLI | `run`, `check`, `lint`, `fmt`, `test`, `build`, `build -o`, `repl`, `lsp`, `ai` (`src/main.rs`); no `crypto` command exists on this baseline | CONFIRMED |
| Projects | `src/project.rs`: strict `vantyx.toml` subset (`[project]` name/version/entry); module doc states no registry, resolution, lockfile, download, or execution | CONFIRMED |
| AI host | offline mock/echo + OpenAI-compatible chat/streaming, JSON + JSON Schema subsets, extraction with bounded repair, embeddings, vector index, BM25, RAG with evaluation, tools, bounded agents, integrity-checked model cache (ADR-0066), bounded agent checkpoints (ADR-0067), HTTPS with independent connect timeout, network gated behind `--allow-network` (`src/ai_cli.rs:79`) | CONFIRMED |
| Model handling | **inspection only**: offline GGUF v2/v3 and Safetensors header parsing, shard-index aggregation, SHA-256 provenance, manifest `pull`/`verify`/`remove`; no tokenizer, no forward pass, no sampler, no execution | CONFIRMED |
| Cryptography | one incremental SHA-256 in `src/ai/model.rs` for file provenance. No AES, ChaCha20, Poly1305, Argon2, HMAC, HKDF, KEM, signature, envelope, or CSPRNG wrapper exists | CONFIRMED |
| Sandboxing | `src/fs_safety.rs`, `src/copy_tree.rs`, `src/glob.rs` confine their own walks to a rooted prefix; no process, network, memory, CPU, or timeout isolation for Vantyx programs | CONFIRMED |
| Package management | manifest + scaffolding only; no lockfile, resolution, signatures, cache, advisories, or license audit for packages | CONFIRMED |
| CI/CD | four workflows: `ci.yml` (test, sanitizers, cross-platform build/tooling/lsp on macOS+Windows), `security.yml` (cargo audit, cargo deny licenses/sources, dependency review, CodeQL — actions pinned to commit SHAs, `permissions: contents: read`), `performance.yml` (weekly schedule + dispatch), `release.yml` (single-target x86_64 Linux artifacts + SPDX SBOM via `tools/sbom.py`) | CONFIRMED |
| Fuzzing/differential | `tools/differential_fuzz.py` (12 program shapes, bounded shrink, 9 self-tests via `tools/test_differential_fuzz.py`), CI bounded 20-iteration sanitized run + 80-iteration seed-1 run | CORROBORATED |

## 4. Observed defects and weaknesses (independent numbering)

| ID | Finding | Severity | Evidence |
| --- | --- | --- | --- |
| F-01 | One `tests/ai.rs` loopback test flaked once in the prior session's run; carried open until this branch's gate re-runs it | Low | prior record; my run PENDING |
| F-02 | `main` is 30 commits behind the richest local branch and that branch is unpushed; new work that ignores it duplicates or conflicts | Medium | `git log main..71e7636` |
| F-03 | No post-quantum, AEAD, password-hashing, or envelope primitive exists while the roadmap positions the project as "secure AI-native" | High (capability) | source inventory above |
| F-04 | Model weights can be pulled and digest-verified but never executed; "AI-native" is host-only today | Medium (capability) | `src/ai/model_store.rs` |
| F-05 | CI has no flake guard/retry: one transient failure turns the whole suite red | Low | workflow inspection |
| F-06 | Native allocations leak by design (ADR-0056 Stage 3+ not implemented); every new native feature must state its ownership story | Medium | ADR-0054/0056, `SECURITY.md` |
| F-07 | Native scalar-key maps use a fixed-seed hash index; adversarial key streams degrade probing | Medium | `SECURITY.md` known limitations |
| F-08 | Interpreter `Rc` cycles leak memory indefinitely — DoS vector for long-running programs | Medium | `AGENTS.md`, ADR-0056 |
| F-09 | `ai model pull` verifies a SHA-256 digest against a manifest, but the manifest itself is unsigned; a compromised manifest source can redirect a download | Medium | `src/ai/model_store.rs` |
| F-10 | The native backend invokes the system C compiler resolved from `PATH` (`VANTYX_CC`); a malicious `PATH` entry can substitute a compiler. Accepted risk, needs the explicit `SECURITY.md` note | Low | `SECURITY.md`, CI wrapper `tools/clang-sanitize.sh` |
| F-11 | Cross-platform CI covers build + library + tooling + LSP tests only; e2e and native differential suites never run on macOS/Windows | Medium (coverage) | `.github/workflows/ci.yml` cross-platform job |
| F-12 | No scheduled extended differential fuzz (CI runs are bounded at 20/80 iterations; the weekly `performance.yml` job runs benchmarks only) | Low (coverage) | workflow inspection |

## 5. Claims rejected as unverifiable

- "Production-ready" / "1.0": the repository states pre-1.0 functional
  prototype. Rejected.
- Any live NVIDIA NIM result: no NVIDIA credential exists in this environment.
  No live call attempted.
- AI training, fine-tuning, LoRA/QLoRA, distillation, GPU acceleration,
  quantization-aware training: no implementation exists anywhere in the tree.
- Package registry, FFI, async/await, closures, generics, traits, escape
  analysis: confirmed absent.
- Benchmark numbers older than this audit: historical, not re-run here.

## 6. Architectural bottlenecks

1. **Monolithic compiler files.** `codegen_c.rs` (301 KB), `checker.rs`
   (215 KB), `ir.rs` (151 KB), `interp.rs` (146 KB), `ai_cli.rs` (133 KB)
   concentrate ownership; parallel agents need narrow function-level scopes.
2. **Single-crate layout.** A new subsystem can be added without a workspace
   break, but every module compiles into every binary.
3. **Interpreter/native divergence pressure.** Every new builtin must declare
   its native stance (supported or `E0401`) or the differential fuzzer will
   eventually find the gap.
4. **Documentation scale.** `TASKS.md` (~297 KB) and `PROJECT_STATUS.md`
   (~108–160 KB) are the status of record; every behavior change must update
   them in the same commit (`AGENTS.md` rule 4).

## 7. Verification gate (this session)

Full documented gate executed on this branch on 2026-12-16 (host: Linux
aarch64, rustc/cargo 1.99.1, clang 21.1.8). Raw log:
`/tmp/opencode/vantyx-gate.log`. Every line below is transcribed from that log;
nothing is paraphrased into a pass.

```text
cargo fmt --check --all                → clean (FMT_OK)
cargo build                            → Finished dev profile (12.43 s)
cargo test                             → 1298 passed, 0 failed
                                         (722 library + 23 CLI + 71 AI + 198 e2e
                                          + 4 LSP + 252 native + 28 tooling)
cargo clippy --all-targets -- -D warnings → zero warnings (CLIPPY_OK)
cargo build --release                  → Finished release profile (56.98 s)
python3 tools/test_differential_fuzz.py → Ran 9 tests in 1.012s — OK
python3 tools/differential_fuzz.py --iterations 100 --seed 1   → 100/100 agree
python3 tools/differential_fuzz.py --iterations 100 --seed 500 → 100/100 agree
python3 tools/fuzz_smoke.py --binary target/debug/vantyx
                                      → OK: 9 depth/limit cases and 400
                                        random/mutated inputs, controlled
                                        diagnostics
for f in examples/*.vtx …              → all 5 examples ran, 0 failures
ASan/UBSan native suite (VANTYX_CC=tools/clang-sanitize.sh,
  detect_leaks=0)                      → 252 passed, 0 failed (531.30 s)
```

Independent confirmation: the audited baseline's claimed 1,298-test suite and
sanitizer-clean native suite reproduce exactly on this fork. F-01 (AI loopback
flake) was **not reproduced**: the AI integration suite passed 71/71 in this
run; it stays open as an unguarded-flake item until the mission branch adds a
flake guard (its T-207).

## 8. Conclusion

The baseline is a coherent, well-tested, zero-dependency pre-1.0 language with a
genuinely implemented interpreter, native subset, AI host and CI matrix. It is
**not** a security ecosystem and **not** a local-AI training environment; both are
empty. The correct next work is additive cryptographic and local-inference
foundations plus the unowned ecosystem layers (package management, CI coverage,
independent review), not a compiler rewrite.