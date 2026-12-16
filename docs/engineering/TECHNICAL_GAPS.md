# Vantyx — Technical Gaps vs. the Master Directive (2026-12-16)

Maps every directive section to the **actual** state observed on this branch
(`71e7636` + fork). "Present" means an implementation exists in source with
tests; "Partial" means some stages exist; "Absent" means no implementation.
Each row cites evidence.

| Directive section | Capability | State | Evidence / note |
| --- | --- | --- | --- |
| §4.2 Post-quantum crypto | ML-KEM (FIPS 203), ML-DSA (FIPS 204), SLH-DSA (FIPS 205), hybrid KEM | **Absent** | no KEM/signature code; only SHA-256 in `src/ai/model.rs` |
| §4.3 Symmetric AEAD | AES-256-GCM, ChaCha20-Poly1305, XChaCha20-Poly1305, CSPRNG | **Absent** | no AEAD, no RNG wrapper |
| §4.4 Layered protection | 7 configurable layers (identity, KEX, encryption, integrity, key protection, runtime protection, recovery) | **Absent** | nothing to configure; SECURITY.md documents the missing sandbox |
| §4.5 Security policies | language-level `security policy` declarations | **Absent** | grammar has no such construct; needs checker/parser work + ADR |
| §4.6 Encrypted containers | versioned streaming envelope with authenticated chunks | **Absent** | no container format |
| §4.7 Key management | `derive_key`, `rotate_key`, `revoke_key`, secure storage | **Absent** | no key lifecycle code |
| §5.2 Model architectures | architecture abstractions, loading | **Partial (inspection)** | GGUF/Safetensors metadata readers in `src/ai/model*.rs`; no tensor execution |
| §5.3 Local inference | CPU/GPU execution, device discovery, KV cache, streaming generation | **Absent** | no forward pass, tokenizer, sampler, or KV cache |
| §5.4 Quantization | 8-bit/4-bit dequantization, quality benchmarks | **Absent** | no dequantization |
| §5.5 Model creation API | `model`/`dataset`/`trainer` language surface | **Absent** | no language-level AI syntax (`from ai import Client` blocked on async, T-017) |
| §5.6 Training framework | from-scratch, fine-tuning, LoRA/QLoRA, distillation, checkpointing | **Absent** | no training code anywhere |
| §5.7 Resource profiling | CPU/RAM/GPU detection, feasibility profiles | **Absent** | no hardware probe |
| §5.8 Dataset management | JSONL validation/splits/shuffling/dedup/stratification | **Present** | `src/ai/dataset.rs` (T-092–T-102) — tokenization absent |
| §5.9 Evaluation | loss/perplexity/accuracy/latency/throughput | **Absent** | no training ⇒ no loss; retrieval evaluation exists (`docs/ai/*`) |
| §6 AI+crypto integration | encrypted weights/datasets/checkpoints, signed models | **Absent** | follows §4 |
| §7 Sandboxing | process isolation, filesystem confinement, network caps, resource limits, timeouts | **Partial** | `src/fs_safety.rs`, `copy_tree.rs`, `glob.rs` rooted walks only; no process/rlimit/network/timeout isolation |
| §8 Memory management | ownership/borrowing, cycle collection, staged reclamation | **Partial** | ADR-0056 Stage 1 (`src/ownership.rs`, no codegen change), Stage 2 partial (T-121/T-197 payload releases); no arenas/refcount/GC; interpreter `Rc` cycles leak |
| §9 Compiler performance | constant folding, CSE, DCE, incremental builds | **Partial/UNKNOWN** | IR lowering and payload reclamation exist (T-197); no measured pass-pipeline optimization inventory — must be established before claiming any gap |
| §10 Package management | manifest, semver resolution, lockfile, signatures, cache, advisories, license audit | **Partial** | `src/project.rs` strict `[project]` subset only; no dependencies, lockfile, registry, signatures, or cache |
| §11 Testing | unit/integration/differential/property/fuzz | **Present (partial)** | 1,298-test suite + 12-shape differential fuzzer; **no property-based framework** (zero-dependency rule), fuzzing bounded in CI |
| §12 CI/CD | format/build/test/fuzz/static/deps/license/crypto/AI/docs/cross-platform/release | **Present (gaps)** | four workflows, SHA-pinned actions, least privilege; gaps F-11 (no e2e/native on macOS/Windows), F-12 (no scheduled extended fuzz), single-target release artifacts |
| §13 Documentation/presentation | README, status, roadmap, security, architecture | **Present** | extensive docs; cryptography/AI-training guides absent because the features are absent |

## Priority order for this fork's slice (provisional, pending owner confirmation)

1. §10 package-management foundation (unowned; self-contained; offline-first).
2. §12 coverage gaps F-11/F-12 (small, high-confidence CI work).
3. Phase 13 independent security review of the cryptographic WIP that the
   mission branch is producing (read-only review, findings report).

Everything in §4–§6 (crypto + local AI) is owned by the mission branch's
in-flight plan (T-198–T-208, ADR-0069) and is deliberately **not** duplicated
here.