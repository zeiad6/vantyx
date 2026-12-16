# Vantyx — Security Assessment (independent, 2026-12-16)

Scope: cryptographic surface, runtime trust boundaries, AI host, supply chain,
memory safety, secret handling. Every finding cites observed evidence. Graded
Blocker / High / Medium / Low. This assessment was produced independently from
the mission branch's WIP and does not rely on any other session's conclusions.

## 1. Cryptographic surface — empty (High, capability gap)

Observed: the only cryptographic code in the tree is an incremental SHA-256 in
`src/ai/model.rs` (Safetensors shard provenance). There is no authenticated
encryption, MAC, KDF, CSPRNG wrapper, signature scheme, envelope, or key
lifecycle.

Consequences: model weights, datasets, agent checkpoints and credentials are
stored plaintext with an integrity digest only. A digest detects corruption,
not confidentiality, and not forgery (an attacker who rewrites a file can
rewrite its recorded digest). The `ai model pull` manifest is unsigned.

Tracked by the mission branch (T-198–T-203, ADR-0069). This fork does not
duplicate that work; it will independently review it when it lands.

## 2. Runtime trust boundary (High)

Observed: every Vantyx program executes with the host user's full privileges
through built-in file I/O (`read_file`, `write_file`, `write_file_atomic`,
`list_dir`, `copy_dir_all`, `remove_dir_all`) and, with `--allow-network`
(`src/ai_cli.rs:79`), through the AI host's HTTPS transport. There is no
sandbox: no filesystem confinement of the whole process, no network namespace,
no rlimit, no CPU/memory quota, and no interpreter execution timeout (the only
bound is the recursive call-depth guard).

`src/fs_safety.rs`, `src/copy_tree.rs`, and `src/glob.rs` confine *their own*
walks to a rooted prefix and refuse destructive roots — a useful partial
control, not a security boundary for a program that can open arbitrary paths
through other builtins.

Documentation must never claim language-level sandboxing equals OS isolation.

## 3. Supply chain (Low, by design)

Observed: `Cargo.lock` contains zero third-party packages; `security.yml` runs
`cargo audit`, `cargo deny check licenses sources`, dependency review, and
CodeQL; actions are pinned to full commit SHAs; `permissions: contents: read`
everywhere.

Residual: the system C compiler and libc used by the native backend are
trusted; `clang`/`gcc` are resolved from `PATH` (`VANTYX_CC`), so a malicious
`PATH` entry could substitute a compiler. Accepted risk; requires the explicit
`SECURITY.md` note (F-10) rather than silence.

`release.yml` produces an SPDX SBOM via `tools/sbom.py` and `SHA256SUMS` — the
signing key question (who signs, where the key lives) is unaddressed; document
as an open item rather than implying signed releases.

## 4. AI host (Medium)

Observed strengths: HTTPS is the only remote transport and requires an explicit
`--allow-network`; the connect timeout is independent of the request timeout
(T-068/ADR-0068); metrics are redacted; model manifests are hash-verified;
agent checkpoints are bounded (ADR-0067).

Observed weaknesses:

- Tool-call arguments can contain secrets; redaction covers metrics, not tool
  payloads.
- The embedding/RAG pipeline indexes local files with full host privileges.
- Downloaded model *data* is fed to the inspector with a trusted
  manifest-declared size on the pull path (bounded reads elsewhere). Model data
  is untrusted input and must be treated as such everywhere.

## 5. Memory safety and unsafe code (Medium)

Observed: no `unsafe` blocks in `src/` (grep-confirmed; only test names and
comments match). The native backend emits C, which is inherently memory-unsafe;
CI therefore runs the native suite under ASan/UBSan via `tools/clang-sanitize.sh`
with leak detection disabled, because v0.1 native allocations are intentionally
leaked (ADR-0056).

Residual: interpreter `Rc` cycles leak memory indefinitely (F-08) — a DoS vector
for long-running programs; native scalar-key hash index is fixed-seed (F-07).

## 6. Secret handling (Low)

Observed: no keys, tokens, or credentials committed (grep for
`api_key|secret|token|password = "` across `src/` and `examples/` is clean);
AI credentials arrive through `--api-key-env`. The 2026-11-22 and 2026-11-28
audits found no committed secrets.

## 7. Verification performed for this assessment

- Full source inventory (55 core + `src/ai/*` files) — cryptographic and unsafe
  claims above are grep-observed, not inferred.
- `Cargo.lock`, all four workflows, `SECURITY.md`, ADR-0054/0056/0057/0066-0068
  read.
- The documented gate (`cargo build`, `cargo test`, clippy, fmt, release,
  differential fuzz seeds 1/500, fuzz smoke, examples, ASan/UBSan native) is
  executing on this branch; results are appended to
  `BASELINE_AUDIT.md` section 7 when it reports. **No pass/fail is asserted
  here in advance of that run.**

Explicitly not performed: no live network calls, no NIM credential present, no
exploit attempts, no fuzzing beyond the repository's own bounded tools.

## 8. Open security items for the independent review phase

1. Review the mission branch's first-party crypto (ADR-0069) against published
   test vectors when it lands — never accept "tests exist" as "tests passed".
2. Decide and document package-signature key custody before any registry work.
3. Add the `SECURITY.md` note that the system C compiler is trusted and
   `VANTYX_CC` inherits `PATH` trust (F-10).