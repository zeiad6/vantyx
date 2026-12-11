# Package manager threat model and preconditions

Status: **design record, not implemented.** Vantyx has no package manager, no
registry, no dependency resolver, no lockfile, no download command, and no
global cache. The only project feature is the strict local `vantyx.toml`
manifest described in [`docs/projects.md`](projects.md), which records a name,
version, and entry file and has no dependency section. This document defines
what must be true before any registry or download work begins. It is not a
claim that those controls exist.

## Why this record exists

A package manager is a supply-chain execution boundary. It downloads code,
writes it to disk, resolves versions, and often runs build scripts. Each of
those steps can turn a typo or a compromised account into arbitrary code
execution on a developer machine. The zero-dependency policy and the existing
security posture are not a substitute for a package threat model; they only
mean the compiler itself has a small dependency surface.

## Assets

1. Developer source trees and uncommitted work.
2. Credentials and tokens reachable from the developer environment.
3. The integrity of published packages and their maintainers' accounts.
4. Build reproducibility and the mapping from source to binary.
5. The registry's availability and its users' trust in name ownership.

## Adversaries

- A malicious package author publishing a typosquat or a useful-looking helper.
- A compromised maintainer account or stolen publishing token.
- A registry or CDN compromise serving altered metadata or archives.
- A network attacker on an unauthenticated or misconfigured transport.
- A local attacker who can write to a shared cache or project directory.
- An honest author who publishes a destructive install script by mistake.

## Threats and required controls

| ID | Threat | Severity | Required control before shipping |
| --- | --- | --- | --- |
| P-01 | Dependency confusion or typosquatting resolves an unintended package | High | Canonical registry, exact name normalization rules, owner verification, and a resolver that never silently falls back to another registry |
| P-02 | Archive or metadata is altered in transit | High | HTTPS with certificate validation and a pinned content digest checked after download; a digest in metadata alone is insufficient if the metadata is not authenticated |
| P-03 | Registry or account compromise publishes a malicious version | High | Publisher signing keys or registry-signed attestations, revocation, and a documented incident response; checksums from the same compromised registry do not help |
| P-04 | Lockfile is ignored or rewritten during install | High | Lockfile is authoritative, records exact versions and digests, and `--locked` fails instead of updating |
| P-05 | Install or build script executes arbitrary commands | High | No install scripts in the first design; if ever added, an explicit opt-in, a capability list, and a sandbox with no ambient credentials |
| P-06 | Path traversal or symlink escape writes outside the project | High | Archive extraction rejects absolute paths, `..`, links, and special files; writes stay under a fresh per-package directory; no following existing links |
| P-07 | Cache poisoning by another local user | Medium | Per-user cache with restrictive permissions, digest verification on every use, and no trust in file names alone |
| P-08 | Dependency graph causes unbounded download, disk, CPU, or memory use | Medium | Caps on package count, archive size, extracted size, path depth, and resolution time, with a clear error before exhaustion |
| P-09 | Version resolution is nondeterministic across machines | Medium | Deterministic resolver rules, sorted iteration, exact pins in the lockfile, and a recorded tool version |
| P-10 | Credentials leak into logs, errors, or process arguments | Medium | Tokens read from a file or stdin, never argv; redaction at every log and error boundary; no tokens in URLs |
| P-11 | Deleting or overwriting a package modifies unrelated files | Medium | New-target extraction, atomic replacement, and a refusal to delete outside the managed cache or project package directory |
| P-12 | A package name collides with a builtin, keyword, or standard module | Low | Reserved-name rules checked before publish and before install |
| P-13 | Metadata parser is a denial-of-service surface | Low | Size and nesting caps, no recursion without a limit, and fuzzing of every parser |
| P-14 | A yanked or deleted version breaks existing builds | Low | Lockfiles keep working from cache; yank semantics are documented; no silent substitution |

## Non-negotiable preconditions

Any implementation that downloads code must satisfy all of the following
before it is merged:

1. **An accepted ADR** covering registry identity, transport, signing,
   revocation, and the trust model.
2. **A written protocol** with request and response examples, size limits, and
   error handling.
3. **Digest verification** over the exact archive bytes, not over a manifest
   that could be altered with it.
4. **Authenticated metadata.** HTTPS alone protects transit; it does not protect
   against a compromised registry.
5. **No install scripts** in the first version. Package contents are source and
   data only.
6. **Extraction hardening** with tests for absolute paths, `..`, symlinks, hard
   links, special files, duplicate entries, and oversized archives.
7. **A lockfile** with exact versions and digests, deterministic ordering, and a
   `--locked` mode that fails on drift.
8. **Offline operation** from the cache with the same verification as a fresh
   download.
9. **Redaction tests** proving tokens do not appear in diagnostics, logs, or
   child process arguments.
10. **A security review** by someone other than the author, with reproducible
    findings and regression tests.

## What can be built safely first

These steps add developer value without downloading code:

- The existing strict local manifest (`name`, `version`, `entry`).
- Local path dependencies with an explicit relative path, confined to the
  project root, no version resolution, and no network.
- A `vantyx test` runner for local test files.
- A `vantyx clean` command limited to known build-output paths inside the
  project.
- Workspace support that lists local member directories and refuses paths that
  escape the workspace root.
- A `vantyx package` command that creates a deterministic archive of local
  sources without publishing it.

Each still needs path-confinement tests and a documented refusal boundary. None
of them should be described as a package manager until a registry design is
accepted.

## Lockfile sketch (not implemented)

A future lockfile should be line-oriented and easy to review, for example:

```text
version = 1
package "example" "1.2.3" sha256=<hex> source="registry"
```

Requirements:

- sorted by package name and version;
- exact versions, never ranges;
- one digest per archive;
- no timestamps or machine-specific paths;
- a parser with duplicate-key and size limits;
- a diff-friendly format so reviewers can see a changed digest.

## Explicit non-claims

- Vantyx is not sandboxed.
- Vantyx is not memory-safe by proof; the compiler is written in Rust, but the
  generated C and the intentional native leaks are not a memory-safety claim.
- The local project manifest is not a package manager and provides no integrity
  or authenticity guarantee.
- No registry, signing key, mirror, or cache exists today.
- No package from any source has been audited or endorsed by this project.

## Related documents

- [`docs/projects.md`](projects.md): the implemented local manifest.
- [`docs/security.md`](security.md): the general security posture.
- [`docs/security-audit-2026-11-28.md`](security-audit-2026-11-28.md): the most
  recent audit and open findings.
- [`docs/stdlib.md`](stdlib.md): standard-library layout and interface requests.
