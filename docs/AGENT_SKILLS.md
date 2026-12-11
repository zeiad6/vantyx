# Agent Skills

This repository ships thirteen reusable, project-local skills for coding agents. They live under `.opencode/skills/<skill-id>/SKILL.md` and are discovered automatically by OpenCode V2.

## Discovery and activation

OpenCode searches `.opencode/skills` from the project root toward the current directory. Each skill has a directory-derived, lowercase kebab-case ID and a `description` used to advertise it. Skills are loaded on demand with the `skill` tool by exact ID; they are not injected into every prompt.

To install or update a skill, edit its project-local `SKILL.md` and any supporting scripts/references beside it. Keep the ID aligned with the directory name. Do not execute an external skill installer blindly.

To verify discovery and structure in the cloud:

```sh
python3 .opencode/skills/engineering-skill-orchestration/scripts/validate_skills.py \
  --root .opencode/skills
```

Observed on 2026-12-11 in GitHub Codespaces and GitHub Actions: **13 skills valid**; frontmatter, required sections, size, and unique IDs passed.

## Inventory and mission ownership

| ID | Responsibility and activation condition | Relevant mission agents | Validation status |
| --- | --- | --- | --- |
| `rust-forensics` | Enter an unfamiliar/stale Rust repository; establish source, history, dependency, architecture, and evidence baselines. | Kimi, A1, A5, A6 | Active; used in Phase Zero |
| `compiler-engineering` | Change/review lexer, parser, AST, checker, IR, interpreter, or C backend with interpreter-first differential semantics. | A1, A2, A4, final reviewer | Active; compiler/runtime reviews |
| `python-reverse-engineering` | Study a Python library for an original native capability, licensing, architecture, or fair benchmark. | Research only when such a capability is proposed | Available; not needed in this mission |
| `runtime-memory-safety` | Audit ownership, aliases, escape, allocation, reference counting, cycles, unsafe code, and resource bounds. | A2, A5, memory-model reviewer | Active; T-151–T-159 review |
| `ai-systems-engineering` | Change providers, transport, structured output, streaming, embeddings, RAG, tools, agents, budgets, or metrics. | A3, A5 | Active; AI audit and integration |
| `model-training` | Build datasets/training/checkpoints with provenance and honest hardware limits. | A3 or future model-training tasks | Available; no training claim made |
| `gpu-numerical-performance` | Evaluate SIMD/GPU/tensor/numerical kernels with hardware evidence and scalar fallbacks. | Future numerics work only | Available; GPU/tensor work remains unverified |
| `security-audit-engineering` | Threat-model and audit parsers, unsafe/native code, dependencies, network, AI trust boundaries, workflows, and sandboxes. | A5, final security reviewer | Active; independent AI/security reviews |
| `performance-benchmarking` | Design fair warm-up/repeated measurements with medians, raw evidence, memory data, and regression policy. | A4, A2, A3 | Active; baseline and T-159 measurement |
| `multi-agent-orchestration` | Split large work into owned non-overlapping tasks with checkpoints and independent review. | Kimi and all agents | Active; mission DAG and ownership map |
| `cross-platform-engineering` | Audit paths, shells, native toolchains, linking, packaging, and CI matrices without unsupported platform claims. | A4, A5, A2 | Active for cross-platform CI stage |
| `autonomous-recovery` | Preserve resumable state and recover from interruptions, quota failures, or long-running work without duplication. | Kimi and all agents | Active; bundles, checkpoints, and recovery records |
| `engineering-skill-orchestration` | Select the smallest valid skill set, record acceptance evidence, and require independent workflow review. | Kimi and every implementation/review agent | Active; validator and reviewer workflow |

## Model assignments used for this mission

The requested NVIDIA model IDs were discovered active and invoked with tool calling. No fallback model was silently substituted.

| Role | Exact provider model ID | Invocation status |
| --- | --- | --- |
| Chief architect / Kimi | `nvidia/moonshotai/kimi-k3.1-pro` | Active; orchestration and integration |
| A1 compiler | `nvidia/nvidia/nemotron-3.5-super-vl-120b-a12b` | Active; frontend and architecture review |
| A2 runtime/native/memory | `nvidia/nvidia/nemotron-3-ultra-550b-a55b` | Active; runtime and memory-model review |
| A3 AI host | `nvidia/mistralai/mistral-large-4-1t-a52b` | Active; AI audit and bounded-stdin implementation |
| A4 testing/benchmarks | `nvidia/nvidia/nemotron-3.5-lightning-30b-a3b` | Active; verification and focused memory measurement |
| A5 security/final auditor | `nvidia/nvidia/nemotron-3.5-super-vl-120b-a12b` | Active; independent security and final review |
| A6 documentation | `nvidia/minimaxai/minimax-m3.1-flash` | Active; documentation and release-presentation audit |

Model invocation succeeding is not evidence that a report is correct. Each implementation claim still requires source diffs, cloud commands, and independent review.

## External-skill decision

The skills.sh leaderboard and OpenCode V2 skill documentation were reviewed on 2026-12-11. Popular external skills did not establish a unique missing Vantyx capability beyond the thirteen existing workflows. **No external skill was installed.** This avoids redundant supply-chain and maintenance risk. Reassess only when a concrete missing capability, trusted source, license, maintenance history, and validation plan exist.

A project-local release/CI skill may be added if the new workflows become repetitive and stable; it will use this same inventory and validator rather than an unreviewed package.

## Selection and review

The orchestrator records the selected skills in each task brief. Typical combinations:

- Compiler/runtime change: `compiler-engineering` + `runtime-memory-safety` + `performance-benchmarking` when a performance claim is made.
- AI provider or agent change: `ai-systems-engineering` + `security-audit-engineering`.
- Parallel implementation: `multi-agent-orchestration` + `autonomous-recovery` + the domain skill.
- Cross-platform or release claim: `cross-platform-engineering` + `security-audit-engineering` + `performance-benchmarking` where relevant.

The independent reviewer checks that selected workflows were followed, commands actually ran in GitHub-hosted environments, no tests were weakened, no hidden blockers remain, and claims are labelled `CONFIRMED`, `SUSPECTED`, or `UNKNOWN`.

## Maintenance

- Keep IDs lowercase kebab-case and aligned with directory names.
- Keep descriptions specific; they are the only text advertised before loading.
- Put supporting files beside `SKILL.md` and use paths relative to that directory.
- Do not duplicate an existing skill; extend it instead.
- Document unsupported hardware/capabilities explicitly.
- Update a skill and this inventory when its source, command, ownership, or limitations change.
- Update `AGENTS.md` when the skill library structure or workflow changes.
