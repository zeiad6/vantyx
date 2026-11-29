# Projects

Vantyx has a deliberately small, local project workflow. It creates a project
directory, reads a strict manifest, and resolves the entry file. It does not
download packages, resolve dependencies, execute build scripts, or write a
lockfile.

```sh
vantyx new hello          # create ./hello with vantyx.toml and src/main.vtx
vantyx init               # create the same files in the current directory
vantyx init demo --name demo
vantyx run hello          # run hello/src/main.vtx
vantyx check hello        # type-check the project entry
vantyx lint hello         # lint the project entry
vantyx test hello         # run hello/tests/*.vtx in separate processes
vantyx build hello        # write hello/target/<project-name>
vantyx clean hello        # remove hello/target
```

`run`, `check`, `lint`, and `build` accept either a `.vtx` file or a directory
containing `vantyx.toml`. A directory without a manifest is an error, not an
empty program. `test` also accepts a tests directory or a single file; `clean`
accepts only a manifest directory.

## Manifest

```toml
[project]
name = "hello"
version = "0.1.0"
entry = "src/main.vtx"
```

- `name` is required. It may contain ASCII letters, digits, `_`, `-`, and `.`,
  must be 1–64 bytes, and must not start with `.` or `-`.
- `version` is optional and defaults to `0.1.0`. It accepts ASCII letters,
  digits, `.`, `+`, and `-`, up to 64 bytes.
- `entry` is optional and defaults to `src/main.vtx`. It must be a relative
  path ending in `.vtx`, use `/` separators, and contain no `.`, `..`, root, or
  drive-prefix component.

The parser accepts one `[project]` section and the three keys above. Unknown
sections and unknown keys are rejected with the line number. This is
intentional: a manifest that requests a dependency feature cannot silently
appear to work. Comments and blank lines are allowed; values must be
double-quoted strings.

## Scaffolding safety

`init` and `new` never overwrite an existing manifest or entry file. `new`
refuses an existing directory. `init` creates missing directories but stops if
`vantyx.toml` or the entry already exists. If the entry cannot be written after
the manifest was created, the new manifest is removed so the project is not
left half-configured. File creation uses `create_new`, so a pre-existing
symbolic link is not followed.

## Build output

Building a project directory writes `target/<name>` inside that project. It
does not clean the directory first and does not preserve previous outputs under
another name. `build -o` still selects an explicit path; both forms refuse an
existing symbolic-link output and a directory output. The generated C
temporary file is removed on success.

`vantyx clean [dir]` removes the project's whole `target/` directory. It
requires `vantyx.toml` and refuses a `target` that is a symbolic link or a
regular file. It has no dry-run, confirmation, or selective artifact removal.

## Tests

`vantyx test` runs `.vtx` files under `tests/` as independent programs. A test
passes when it exits `0`; use `assert` for checks. Files run in byte-sorted
order, each in a separate process, with the project directory as the working
directory. A passing test's output is captured and discarded; failing output is
shown with a 64 KiB per-stream cap. The default timeout is 60 seconds per test
(`--timeout 0` disables it). `--filter <text>` selects by relative path, and
`--list` prints the selection without running it. See [Testing](testing.md) and
[ADR-0064](decisions/ADR-0064-file-based-test-runner.md).

```text
hello/
  vantyx.toml
  src/main.vtx
  tests/math.vtx
```

## Limits and non-goals

- No registry, dependency graph, lockfile, version solver, signatures, or
  integrity metadata.
- No workspaces, build scripts, documentation generator, or package
  publishing. The test runner is file-based and has no test attributes,
  expected-failure syntax, per-function discovery, fixtures convention,
  coverage, watch mode, or parallel scheduling.
- No global cache and no network access.
- The manifest is not TOML-complete: arrays, tables, inline tables, multiline
  strings, escapes, and comments inside strings are not supported.
- Imported modules are still resolved by the language's entry-directory
  confinement rules, not by the manifest.

A package manager needs a separate threat model and ADR before any download or
code-execution feature is added. The current workflow is intentionally limited
to files the user already has.

See [ADR-0062](decisions/ADR-0062-local-project-manifest.md).
