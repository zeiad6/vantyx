# ADR-0064: File-based test runner and project cleaning

- Status: Accepted
- Date: 2026-11-29
- Owners: Agent 03 (tooling)

## Context

Vantyx had no `vantyx test` command and no documented way to organize tests for
a local project. The language already has `assert(cond: Bool)`, and the CLI
already resolves project directories through `vantyx.toml` (ADR-0062). Adding a
test framework, test attributes, or a new assertion syntax would require core
language changes owned by another agent and would expand the language surface
before there is evidence that it is needed.

`vantyx build` also writes `target/<name>` for project directories, but there
was no way to remove that output. Deleting a path named `target` without checks
would be unsafe around symbolic links and regular files.

## Decision

1. **A test is a `.vtx` program that exits `0`.** Tests are discovered as files,
   not as functions or annotated blocks. `assert` is the assertion mechanism;
   no language change is required.
2. **Tests run in separate processes.** Each file is invoked as
   `vantyx run <absolute path>` with the project directory as the working
   directory. Global state and output cannot leak between tests, and a crash or
   infinite loop cannot take down the runner.
3. **Discovery is deterministic and bounded.** Entries are byte-sorted at each
   level, hidden entries and symbolic links are skipped, only `.vtx` regular
   files are selected, and the walk is capped at 10,000 files and depth 64.
4. **The runner is conservative about output and time.** Captured streams are
   capped at 64 KiB each, and each test has a 60-second default timeout
   (`--timeout 0` disables it). A timed-out child is killed.
5. **`vantyx clean` removes only `target/` from a manifest directory.** It
   canonicalizes the project directory, requires `vantyx.toml`, and refuses a
   `target` that is a symbolic link or a regular file. It has no recursive
   deletion of arbitrary paths.
6. **No dependency and no network.** The runner uses `std` process, thread, and
   filesystem APIs only.

## Consequences

- Projects get a usable test workflow immediately, with no language or
  dependency changes.
- A test file is also a normal program, so it can be run directly with
  `vantyx run`.
- Test output is captured rather than streamed; a long-running test shows no
  progress until it finishes or times out.
- There is no expected-failure syntax, per-function discovery, fixture
  convention, parallel scheduling, coverage, or watch mode. Those require a
  later decision and, for some, core support.
- Tests are not sandboxed. They run with the user's privileges, like
  `vantyx run`.
- `clean` removes only the whole `target/` directory and does not preserve or
  select individual artifacts.

## Alternatives considered

- **Test functions discovered by name.** This would require loading a file,
  suppressing its entry point, and invoking selected functions through a new
  interpreter entry API. It also needs a convention for setup, isolation, and
  expected failures. Rejected for this increment as a larger core-facing change.
- **A `test` block in the language.** Rejected: it changes the grammar and
  checker for a tooling concern before the file-based workflow is validated.
- **Running tests in-process.** Rejected: global state, output, and panics would
  need isolation machinery, and a hang could not be killed reliably.
- **Deleting `target/` without checks.** Rejected: a symbolic link or file named
  `target` could cause surprising damage.

## Verification

`src/test_runner.rs` has 12 unit tests for discovery order, single-file roots,
caps, symlink skipping, truncation, spawn failure, and clean behavior.
`tests/tooling.rs` has 9 CLI tests for pass/fail reporting, output isolation,
ordering, filtering, listing, explicit files, missing tests and manifests, usage
errors, timeout killing, clean removal, and symlink and file refusal.
