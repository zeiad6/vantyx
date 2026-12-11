# Integration proposal: coverage-based unreachable pattern warnings

Date: 2026-11-28
Owner: Agent 01 (core language, compiler, and runtime)
Task: T-149 (next core task after T-148)
Status: implemented in core-owned files; protected status files are untouched
and need the edits in §7.

## 1. What changed

`W0003` previously reported only an arm after an unguarded `_`, a duplicate
complete variant, or a duplicate scalar literal. The language specification and
ADR-0022 documented that duplicate partial nested patterns and overlapping
ranges were not analyzed. T-149 closes that gap with sound coverage checks in
the checker:

```vantyx
match pair:
    (1, _): ...   # covers (1, anything)
    (1, 2): ...   # W0003: the earlier arm already matches this shape
    _: ...

match n:
    1..=5: ...    # covers 1 through 5
    3..=4: ...    # W0003: fully inside the earlier range
    _: ...
```

The change is checker-only. Matching order, exhaustiveness, diagnostics other
than `W0003`, the interpreter, and native codegen are unchanged.

## 2. Supported semantics

- Integer ranges from unguarded arms are recorded as normalized inclusive
  intervals. A later range fully contained in the union of earlier ranges
  produces `W0003`. Partial overlap is legal and silent.
- An integer literal inside an earlier unguarded range produces `W0003`. A
  one-value range equal to an earlier unguarded literal also produces `W0003`.
- Partial tuple and variant patterns are compared recursively against earlier
  unguarded arms. An arm is unreachable when one earlier pattern matches every
  value it can match: `(1, _)` subsumes `(1, 2)`, `Some(1..=5)` subsumes
  `Some(3)`, and a binder in the earlier pattern subsumes a refutable nested
  pattern. Identical constructors and arities are required.
- Variant and tuple coverage is type-aware: `Value((a, b))` does not mark
  `Value` covered when the payload field is `Any`, and `(a, (b, c))` does not
  make a `(Int, Any)` match exhaustive, because the runtime value may have a
  different shape. Declared tuple and single-variant enum types still use
  recursive structural coverage.
- A new or-pattern is unreachable when every alternative is subsumed by some
  earlier unguarded arm; different alternatives may rely on different earlier
  arms. An earlier or-pattern subsumes a value when any of its alternatives
  does.
- Guarded arms contribute no coverage. A guarded arm still warns when an
  earlier unguarded pattern already subsumes it, because its guard can never be
  reached.
- When an earlier warning already explains the arm (for example a `_` arm or a
  covered variant), the new check is suppressed, so one arm does not receive
  two `W0003` diagnostics.
- The analysis is conservative: it does not combine several earlier non-or
  patterns (`(1, _)` plus `(_, 2)` is not proven to cover `(1, 2)`), does not
  combine several literals or a literal and a range into a larger covered
  interval, does not reason about range complements, and does not perform
  multi-dimensional interval union analysis for ranges nested inside different
  tuple or variant shapes. Nested payload subsumption is sound under `Any`:
  only `_` in an earlier payload covers a later binder, because a tuple or
  single-variant shape can fail on an `Any` value that the binder accepts. It
  never changes exhaustiveness, so `Int` matches still require `_`.

## 3. Remaining boundaries

- The warning is a single-pattern subsumption check, not a full Maranget
  usefulness algorithm. Nested coverage that only arises from combining
  several earlier shapes is not reported.
- Ranges remain legal and source-ordered; `W0003` is advisory and does not
  reject a program.
- No suppression attribute or `--allow` flag exists for warnings.
- The checker still does not report unreachable `if`/`while` conditions or
  unreachable code beyond `L0003`; this task is limited to `match` arms.

## 4. Implementation

| File | Change |
| --- | --- |
| `src/checker.rs` | Adds normalized `covered_ranges` to `MatchCoverage`, range/literal coverage queries, recursive tuple/variant/or subsumption, type-aware tuple/variant coverage, and the arm-level `W0003` emission with duplicate-warning suppression. |
| `src/checker.rs` tests | Adds 16 unit tests covering duplicate and subsumed partial tuples, partial variants, or-patterns, range containment, union coverage, partial overlap, literal-in-range, single-value ranges, wildcard-before-range single-warning behavior, guarded arms, and sound binder handling under `Any` payloads and tuple elements. |
| `docs/language_specification.md` | Updates the range and unreachable-arm rules. |
| `docs/decisions/ADR-0022-range-patterns.md` | Adds a T-149 amendment describing the new checks and their limits. |
| `tests/native.rs` | Shortens the Unix-socket fixture workspace names so the fixture path stays under the platform `sun_path` limit on long repository paths; test-only, no behavior change. |

No AST, parser, interpreter, IR, or C codegen change is required.

## 5. Verification

Executed on 2026-11-28 in
`/home/kali/Downloads/vantyx-core-trim` on `vantyx-core-agent` with
`CARGO_INCREMENTAL=0`:

| Command | Result |
| --- | --- |
| `cargo build` | passed |
| `cargo build --release` | passed |
| `cargo fmt --check --all` | passed |
| `cargo clippy --all-targets -- -D warnings` | passed |
| `cargo test --lib checker` | 80 passed |
| `cargo test` | 971 passed (477 library, 15 CLI, 56 AI, 194 e2e, 229 native) |
| `VANTYX_CC=gcc cargo test --test native` | 229 passed |
| Sanitized native suite (`tools/clang-sanitize.sh`, ASan/UBSan) | 229 passed |
| `python3 tools/test_differential_fuzz.py` | 9 passed |
| `python3 tools/differential_fuzz.py --iterations 100 --seed 1` | 100/100 cases agree |
| `python3 tools/fuzz_smoke.py --binary target/debug/vantyx` | OK: 9 depth/limit cases and 400 random/mutated inputs |
| Examples interpreter vs native | 5/5 identical stdout and exit status |
| `python3 tools/check_links.py` | 136 relative links in 233 Markdown files resolve |

## 6. Security and memory

- The change is a read-only analysis over the checked AST. It allocates a
  small normalized interval vector per `match` and performs no I/O.
- Interval conversion is overflow-checked: `end - 1` runs only after proving a
  non-empty exclusive range, and adjacency uses `saturating_add`, so the
  `i64::MIN`/`i64::MAX` boundaries cannot wrap.
- The analysis does not affect runtime behavior, generated C, or memory
  reclamation. No new unsafe code, libc surface, or process invocation.
- A false `W0003` would be a diagnostic-quality defect, not a miscompile: the
  arm remains in the program and matching is unchanged. The subsumption rules
  are deliberately restricted to identical constructors to keep the warning
  sound.

## 7. Shared-file proposals (not applied)

After applying the T-128 through T-148 proposals, the integration coordinator
should add:

- `TASKS.md`: a T-149 entry, "Coverage-based unreachable pattern warnings",
  with acceptance criteria for range containment, range unions, literal-in-
  range, single-value ranges, partial tuple/variant subsumption, or-pattern
  coverage, guarded-arm behavior, partial-overlap non-warnings, single-warning
  suppression, and the documented conservative limits; evidence is §5 and the
  commit hash after publication.
- `PROJECT_STATUS.md`: update the verified test baseline and the tooling
  bullet. `W0003` now reports unguarded `_`, duplicate complete variants and
  literals, duplicate or subsumed partial tuple/variant shapes, or-patterns
  whose alternatives are all covered, literals inside earlier ranges, and
  ranges contained in the union of earlier ranges; partial overlap and
  multi-pattern nested unions remain unanalyzed.
- `AGENTS.md`: update the baseline test counts and the checker/tooling
  description with the same warning summary.
- `ROADMAP.md` / `TASK_QUEUE.md`: mark the usefulness-based unreachable-warning
  part of the pattern-matching item complete, keeping a full usefulness
  algorithm and multi-pattern nested coverage as remaining work.

## 8. Platform and performance

- The change is platform-independent checker logic and was built and tested on
  Linux only; Windows and macOS verification is not claimed.
- The native special-file test used workspace names long enough to exceed the
  Unix domain socket `sun_path` limit when the repository was checked out under
  a long path. The fixture names are now short, which keeps the test portable
  across checkout locations; this does not affect production code.
- No performance claim is made. The analysis is linear in the number of
  patterns per `match` for literal/range queries and linear in the pattern tree
  for subsumption; interval lists are small and merged eagerly. No benchmark
  was run because this is a diagnostic-quality change, not an optimization.
