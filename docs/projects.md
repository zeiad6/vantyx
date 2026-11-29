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
vantyx build hello        # write hello/target/<project-name>
```

`run`, `check`, `lint`, and `build` accept either a `.vtx` file or a directory
containing `vantyx.toml`. A directory without a manifest is an error, not an
empty program.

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

## Limits and non-goals

- No registry, dependency graph, lockfile, version solver, signatures, or
  integrity metadata.
- No workspaces, build scripts, test command, documentation generator, or
  package publishing.
- No global cache and no network access.
- The manifest is not TOML-complete: arrays, tables, inline tables, multiline
  strings, escapes, and comments inside strings are not supported.
- Imported modules are still resolved by the language's entry-directory
  confinement rules, not by the manifest.

A package manager needs a separate threat model and ADR before any download or
code-execution feature is added. The current workflow is intentionally limited
to files the user already has.

See [ADR-0062](decisions/ADR-0062-local-project-manifest.md).
