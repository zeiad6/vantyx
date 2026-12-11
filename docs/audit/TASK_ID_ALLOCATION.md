# Canonical Task ID Allocation

- Established: 2026-12-11
- Authority: Kimi K3.1 Pro, integration coordinator
- Purpose: prevent duplicate task identities when merging AI, core, local-core, and tooling tracks

## Rules

1. Core T-128 through T-150 and local-core T-151 through T-159 retain their existing IDs.
2. AI and tooling proposal IDs are branch-local historical labels until mapped below. A proposal may retain its old label only alongside the canonical mapping; current status/dependencies use the canonical ID.
3. Root `TASKS.md` is the sole current task ledger. Each canonical ID has exactly one definition, owner, acceptance contract, and evidence trail.
4. Do not renumber existing core history or rewrite commits. Integration uses merge commits, not rebase/force-push.
5. New mission tasks use the next free ID in this table, never a branch-local guess.

## Core and local core (unchanged)

| Range | Scope |
| --- | --- |
| T-128–T-150 | Remote core tuple, pattern, standard-library, and coverage work |
| T-151–T-159 | Preserved local-core recursive-copy and fresh-temporary reclamation work |

## AI canonical mapping

The AI branch proposals conflict with core T-128+ and, in one case, with each other. Use these canonical IDs:

| Canonical ID | Branch-local proposal(s) | Scope |
| --- | --- | --- |
| T-160 | T-129 | Streamed tool-call assembly |
| T-161 | T-130 | Cancellable streaming and streamed agent turns |
| T-162 | T-131 | Structured retrieval source/extension filters |
| T-163 | T-132 (grounded-answer proposal) | Grounded answers with citation and exact-quote verification |
| T-164 | T-133 | Opt-in exact-text retrieval deduplication |
| T-165 | T-134 | Binary NDCG retrieval evaluation |
| T-166 | T-135 | Persistent bounded agent checkpoints and resume |
| T-167 | T-132 (model-management proposal) | Manifest-driven model `pull`/`verify`/`remove` |
| T-168 | Later AI branch hardening commits through `6960af1` | Curl config, UTF-8 repair, tool responses, JSON ranges, redaction, loopback/framing, atomic/bounded I/O, vector math, retry/stream bounds, RAG/agent correctness |
| T-169 | Independent review F15 | Bound standard input before UTF-8 decoding and the 1 MiB check |

## Tooling canonical mapping

The tooling branch's T-128–T-141 labels collide with core. Apply these canonical IDs during integration:

| Canonical ID | Branch-local proposal | Scope |
| --- | --- | --- |
| T-170 | T-128 | Token-aware comment-preserving formatter (ADR-0061) |
| T-171 | T-129 | Lint rules `L0005`–`L0008` |
| T-172 | T-130 | REPL automatic block and bracket continuation |
| T-173 | T-131 | Local project manifest, scaffolding, and directory commands (ADR-0062) |
| T-174 | T-132 | Build-output symbolic-link and directory refusal |
| T-175 | T-133 | Independent 2026-11-28 security audit |
| T-176 | T-134 | Formatter gate, sanitized fuzz, action pinning, and cross-platform tooling matrix |
| T-177 | T-135 | Reproducible tooling benchmark |
| T-178 | T-136 | Cross-agent integration review |
| T-179 | T-137 | Dependency-free stdio LSP foundation (ADR-0063) |
| T-180 | T-138 | Standard-library and package-security design records |
| T-181 | T-139 | File-based test runner (ADR-0064) |
| T-182 | T-140 | Safe project build cleaning |
| T-183 | T-141 | Conservative LSP references and rename (ADR-0065) |

## Reserved mission follow-ups

| Canonical ID | Scope |
| --- | --- |
| T-184 | Secure PR, cross-platform, security, performance, and release workflow implementation |
| T-185 | Integrated documentation, diagrams, examples, agent skills, and release presentation |
| T-186 | Independent integrated-system final audit |
| T-187 | Tooling output confinement, explicit no-shell contract, and portable capability fixtures |
| T-188 | Explicit `E0401` rejection for non-Unix native builds with platform-specific tests and documentation |
| T-189 | Restrict benchmark executables to trusted in-tree Vantyx build outputs with path-policy tests |
| T-190 | NVIDIA NIM configuration, independent connect timeout, and offline verification |
| T-191 | Behavior-preserving `lower_stmt` decomposition and IR documentation correction |
| T-192 | Preserve output-path guard ordering and make early-exit stdin tests race-tolerant |
| T-193 | Remove SBOM output-path traversal by using stdout-only generation |
| T-194 | Behavior-preserving CLI decomposition and Sonar maintainability cleanup |
| T-195 | Omit executable paths from persisted tooling benchmark records |
| T-196 | Preserve benchmark baselines and identify run-specific performance evidence |

New work after T-196 must be allocated explicitly in this file before implementation. If an AI or tooling proposal contains an unlisted task, integration stops until the orchestrator assigns its canonical ID.

## ADR number allocation

Task IDs and ADR IDs are separate namespaces. Existing tooling ADR-0061 through ADR-0065 are reserved and must not be reused for AI decisions.

| ADR | Scope | Canonical task |
| --- | --- | --- |
| ADR-0066 | Integrity-checked model cache | T-167 |
| ADR-0067 | Bounded persistent agent checkpoints and resume | T-166 |
| ADR-0068 | AI transport, resource, and validation hardening | T-168 |
| ADR-0069 | Reserved for the next reviewed native memory-management design change | Assigned before implementation |

No ADR after ADR-0069 may be allocated without first checking the integrated `docs/decisions/` inventory.

## Verification

- `TASKS.md` contains no duplicate canonical ID.
- Every dependency points to a defined canonical task.
- Each merged proposal links its historical label to this mapping rather than pretending the old namespace was unique.
- Root status documents use one current commit and one current test count; branch-local counts remain dated history.
