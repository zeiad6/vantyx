# ADR-0062: Local project manifests and scaffolding

- Status: Accepted
- Date: 2026-11-28
- Related: T-131, ADR-0007, ADR-0026

## Context

Vantyx has `run`, `check`, `lint`, `fmt`, and `build`, but every command takes
a file path. A new user has to know the entry-file convention, and a project
has no place to record its name, version, or entry point. The task brief asks
for a project workflow, but also forbids an unsafe package manager: dependency
downloading without a threat model, lockfile design, and integrity rules would
be worse than no package manager.

The language already has file-based modules with entry-directory confinement.
A project system can therefore start as a strict manifest plus directory-aware
commands, without touching module resolution or the runtime.

## Decision

Add `src/project.rs` and three CLI surfaces:

1. `vantyx new <dir>` creates the directory and scaffolds it.
2. `vantyx init [dir] [--name <name>]` scaffolds an existing or new directory.
3. `run`, `check`, `lint`, and `build` accept a directory containing
   `vantyx.toml` and resolve its `entry`.

The manifest is a strict subset of TOML:

```toml
[project]
name = "hello"
version = "0.1.0"
entry = "src/main.vtx"
```

- One `[project]` section; `name` is required; `version` defaults to `0.1.0`;
  `entry` defaults to `src/main.vtx`.
- Unknown sections and keys are errors with line numbers. This prevents a
  manifest that requests dependencies or scripts from appearing to work.
- Values are double-quoted strings without escapes. The parser is deliberately
  not a general TOML parser.
- `entry` must be relative, end in `.vtx`, use `/`, and contain no `.`, `..`,
  root, or drive-prefix component. The module loader still applies its own
  containment rules when loading imports.
- `name` is restricted to ASCII letters, digits, `_`, `-`, and `.`, 1–64 bytes,
  and cannot start with `.` or `-`. `version` is restricted to ASCII letters,
  digits, `.`, `+`, and `-`, 1–64 bytes.

Scaffolding:

- `scaffold` creates the manifest and entry with `create_new`, so an existing
  file or symlink is never followed or overwritten.
- Missing parent directories are created. If the entry cannot be written after
  the manifest, the new manifest is removed.
- `new` refuses an existing directory. `init` refuses an existing manifest or
  entry and leaves both unchanged.
- Building a project directory writes `target/<name>` inside the project.

No registry, dependency resolution, lockfile, download, package execution,
workspace, build script, test runner, documentation generator, or clean
command is added.

## Consequences

- Projects are reproducible from local files only; there is no network code in
  this path.
- The manifest is forward-compatible by rejection: a future dependency section
  will require a deliberate parser change and a security review, not silent
  acceptance.
- `run`, `check`, `lint`, and `build` now stat the argument. A directory without
  a manifest reports an error instead of trying to read a directory as source.
- `init` on `.` derives the project name from the current directory unless
  `--name` is passed. An invalid derived name is rejected rather than escaped.
- The manifest is not a complete TOML parser, so users cannot use arrays,
  tables, inline tables, escapes, or multiline strings. The error explains the
  supported subset.
- Module imports are still resolved relative to the entry file and confined to
  its directory; the manifest does not create a workspace or a search path.

## Tests

- `src/project.rs` unit tests: supported manifest, defaults, unknown
  sections/keys, duplicate keys, unsafe entry paths, invalid names/versions,
  scaffold creation and overwrite refusal, existing-entry refusal, and missing
  manifest reporting.
- `tests/tooling.rs` CLI tests: `init` creates a runnable project; `run`,
  `check`, and `lint` accept the directory; `init`/`new` refuse to overwrite;
  invalid manifests report the escaping entry or unsupported section; and
  `build` writes `target/<name>` with runnable output.

## Alternatives considered

1. **Full TOML parser or a third-party crate.** Rejected: zero-dependency
   policy, and the supported subset is small enough to validate strictly.
2. **Registry and dependency downloads now.** Rejected: no threat model,
   integrity rules, signatures, or lockfile design. A local manifest is a
   useful first step that does not pretend to be a package manager.
3. **Implicit `src/main.vtx` without a manifest.** Rejected: a manifest makes
   the entry explicit and gives `new`/`init` something to create.
4. **Rewrite module resolution to use the manifest root.** Rejected for this
   change: the existing loader already enforces entry-directory confinement,
   and changing it would touch core-owned code.
