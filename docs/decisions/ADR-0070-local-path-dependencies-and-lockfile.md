# ADR-0070: Local path dependencies and a content-addressed lockfile

- Status: Accepted
- Date: 2026-12-16
- Related: T-300, T-301, T-302, T-303, T-307, ADR-0062, ADR-0015

## Context

ADR-0062 deliberately made `vantyx.toml` forward-compatible by rejection:
`[dependencies]` was a parse error so a manifest could not appear to support
packaging. The master directive asks for a secure package-management
foundation (§10) — manifest, resolution, lockfile, integrity — while the
project's non-negotiable rules forbid third-party Rust crates and any silent
acceptance of unsupported features.

There is no registry, no signing key custody decision, and no threat model for
downloading and executing third-party code. Building those now would either
fake them or ship an unsafe downloader. What is missing today, and can be
built honestly with local files only, is a way to declare a dependency on
another local Vantyx project and to record exactly what was resolved so drift
and tampering are detectable.

## Decision

1. **Manifest grammar.** `[dependencies]` entries are inline tables with one
   field, `path`:

   ```toml
   [dependencies]
   greeter = { path = "vendor/greeter" }
   ```

   Paths are validated exactly like `entry`: relative, `/`-separated, and free
   of `.`, `..`, root, and drive-prefix components. Dependency names use the
   project-name rules. Unknown sections, keys, and fields are rejected with
   line numbers; a bare-string value (`serde = "1"`), a `version` field, and
   `registry`/`git`/`url` fields are rejected with errors that name the
   unsupported feature, because nothing resolves or downloads them.

2. **Resolution.** A dependency is a directory inside the project that itself
   contains a `vantyx.toml` whose `name` equals the declared name. Resolution
   refuses: a missing path, a non-directory, a missing or invalid manifest, a
   name mismatch, transitive dependencies, symlinks and special files, trees
   over 10,000 entries / depth 64, and files over 64 MiB.

3. **Digests.** Each dependency is digested by walking its tree in sorted
   order and hashing each file's relative POSIX path and bytes. `target/`
   build output is excluded (ADR-0062 puts build output there). The digest is
   `sha256:` + 64 lowercase hex. The hasher is the repository's existing
   `vantyx::ai::model::Sha256` (first-party, zero-dependency); when the
   mission branch's cryptography layer (ADR-0069) lands, this is a one-line
   switch, not a reimplementation.

4. **Lockfile.** `vantyx.lock` is a strict subset format with one `[lock]`
   section (`format = "1"`) and repeated `[dependency]` sections carrying
   `name`, `path`, `version`, `digest`. Rendering is sorted and byte-stable.
   `vantyx project sync` resolves and rewrites it atomically (same-directory
   temporary file + rename); `vantyx project sync --check` verifies without
   writing and exits 1 on any drift — missing lock, changed digest, changed
   path or version, added or removed dependency.

5. **CLI.** `vantyx project add <name> --path <relative-path> [dir]` inserts
   the entry line into the manifest without rewriting any other byte
   (comments and key order preserved). `vantyx project sync [--check] [dir]`
   resolves and writes or verifies. The project directory is an explicit
   argument, or a walk-up from the current directory; without `dir`, `run`,
   `sync` and friends keep ADR-0062's behavior.

6. **The lockfile's job is drift detection, not trust.** A lockfile digest
   detects a dependency tree changing under a resolved lock. It is not a
   signature and not proof of provenance; package signing needs a key-custody
   decision that has not been made, and this ADR says so instead of faking it.

## Consequences

- `run`, `check`, `lint`, and `build` do not yet consume the lock; dependency
  resolution is a verification tool, not part of module loading. Module
  imports keep their existing entry-directory confinement (ADR-0062).
- The manifest remains a strict subset of TOML. Inline tables exist only as
  dependency values; there is no general TOML parser.
- No network code exists in this path. `sync` is fully offline.
- Transitive dependencies are refused, not silently flattened: a dependency
  that declares its own dependencies is an error naming the limitation.
- MSRV is now declared (`rust-version = "1.85"`, the edition-2024 floor) in
  `Cargo.toml` (T-307).
- Registry sources, version-requirement resolution, vendoring (`copy_dir_all`
  into the project), signatures, and a package cache are **not implemented**
  and each needs its own ADR before it exists.

## Tests

- `src/project.rs` unit tests: dependency parsing and ordering; rejection of
  bare strings, `version`/`registry`/`git`/`url`/`digest` fields, missing
  `path`, duplicate fields, duplicate names, and unsafe paths; duplicate and
  unsafe `add` rejection with byte-preserving insertion; lock parse/render
  round-trip and malformed-lock rejection; resolver rejection paths;
  `target/` digest exclusion; symlink refusal; sync drift detection for
  tampering, missing lock, and unlocked additions.
- `tests/tooling.rs` CLI tests: `project add` + `sync` round trip with
  `--check` pass/fail; tampered dependency detected by `--check`; rejected
  adds leave the manifest unchanged; missing dependency directory reported;
  explicit-directory and walk-up discovery; usage errors exit 64.

## Alternatives considered

1. **A registry plus downloads now.** Rejected: no threat model, no key
   custody, no signature scheme. The directive explicitly allows documenting
   an unavailable capability instead of faking it.
2. **String-encoded specs (`greeter = "path:../x"`).** Rejected: a bespoke
   mini-language inside a string is harder to validate than a tiny inline
   table, and it hides structure from the reader.
3. **Full TOML arrays of tables (`[[dependencies]]`).** Rejected for now: the
   single-section inline-table form covers local path dependencies; adding
   array-of-tables to the line-based parser is a larger grammar change with
   no current use case.
4. **Rewriting the manifest on `add`.** Rejected: it would drop user comments.
   Line insertion preserves the file byte-for-byte outside the new entry.
5. **Digesting only the manifest and entry files.** Rejected: it would miss
   exactly the files that matter. The full-tree walk with `target/` excluded
   is the honest integrity measure, bounded by caps.
6. **Moving SHA-256 out of `src/ai/model.rs`.** Rejected for now: the mission
   branch owns the cryptographic layer; duplicating a hash here would be worse
   than one documented seam.