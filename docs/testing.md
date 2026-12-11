# Testing Vantyx programs

`vantyx test` runs `.vtx` files as independent programs. A test passes when the
program exits with status `0`. There is no separate test syntax: use `assert`
for checks, and let a runtime or compile error fail the file.

```sh
vantyx test                  # run tests/ in the current project
vantyx test hello            # run hello/tests/ for a project directory
vantyx test tests/unit       # run a directory of tests directly
vantyx test tests/unit/math.vtx
vantyx test --filter math    # select by relative path substring
vantyx test --list           # print the selection without running it
vantyx test --timeout 10     # per-test limit; 0 disables it
```

## Project convention

A project created by `vantyx init` or `vantyx new` stores tests under `tests/`:

```text
hello/
  vantyx.toml
  src/main.vtx
  tests/
    math.vtx
    strings.vtx
    nested/collections.vtx
```

```vantyx
# tests/math.vtx
fn main():
    assert(1 + 1 == 2)
    assert(len("héllo") == 5)
```

Each file is a complete program. It may declare functions, structs, and enums,
import declarations from its own directory, read fixtures, and print output.
It cannot rely on another test file having run: every file gets a new process.

## Discovery

- The default root is `tests/` inside a directory containing `vantyx.toml`.
- An explicit directory is used directly when it has no manifest; when it has a
  manifest, `tests/` inside it is used.
- An explicit file must end in `.vtx` and runs alone.
- Entries are sorted by file name at every directory level, so the order is
  deterministic. Hidden entries and symbolic links are skipped; the number of
  skipped links is reported.
- Only `.vtx` regular files are tests. Other files are ignored.
- The walk is capped at 10,000 test files and depth 64.

## Execution and isolation

- Each test runs as `vantyx run <absolute test path>` in a separate child
  process, with the project directory as its working directory. Relative file
  paths in a test therefore resolve against the project root.
- Standard input is closed. Standard output and standard error are captured and
  are not interleaved with the runner's own output.
- A passing test's output is discarded. A failing or timed-out test's captured
  output is printed after its result line, capped at 64 KiB per stream with a
  truncation marker.
- The default timeout is 60 seconds per test. `--timeout <seconds>` changes it;
  `--timeout 0` waits indefinitely. A timed-out child is killed.
- Tests run sequentially. There is no parallel execution and no shared state
  between files.

## Output and exit codes

```text
test math.vtx ... ok
test strings.vtx ... FAILED (exit 2)
--- strings.vtx stderr ---
error[R0006]: assertion failed
...
test result: FAILED. 1 passed; 1 failed; 2 total
```

- `0` — every selected test passed, or no tests were found.
- `1` — at least one test failed, timed out, or could not start; discovery and
  usage failures also use `1` or `64`.
- `64` — invalid options or more than one path.

A project with no `tests/` directory prints `no tests found` and exits `0`. An
explicit path that does not exist is an error.

## Cleaning build output

`vantyx clean [dir]` removes `target/` from a directory that contains
`vantyx.toml`. It removes only a real directory: a `target` symbolic link or
regular file is refused and left untouched. A missing `target` is reported and
exits `0`.

```sh
vantyx build hello
vantyx clean hello
```

## Limits and non-goals

- No test attributes, expected-failure syntax, per-function discovery, setup or
  teardown hooks, fixtures convention, snapshot testing, coverage, watch mode,
  parallel scheduling, retries, or result caching.
- No argument passing to test programs and no per-test environment control
  beyond the inherited environment and working directory.
- `--filter` is a case-sensitive substring match on the relative display path.
- The runner does not sandbox tests. A test runs with the user's privileges and
  can read, write, and execute whatever the language and host allow.
- The 64 KiB capture cap and 60-second default timeout are runner limits, not
  language guarantees.
- `clean` has no dry-run, confirmation, trash, or selective artifact removal;
  it removes the whole `target/` directory and nothing else.
