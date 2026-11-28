# Integration proposal: tuple destructuring in `for` bindings

Date: 2026-11-28
Owner: Agent 01 (core language, compiler, and runtime)
Task: T-146
Status: implemented and verified in core-owned files. Protected status files are
untouched and need the edits in §7. This task supersedes the `for`-binding
boundary recorded by T-143 in `INTEGRATION_NATIVE_TUPLES.md`, by T-144 in
`INTEGRATION_TUPLE_PATTERNS.md`, and by T-145 in
`INTEGRATION_TOP_LEVEL_TUPLE_DESTRUCTURING.md`.

## 1. What changed

T-145 completed file-scope destructuring, but a loop could still bind only one
name. Iterating a list of pairs therefore required an index or a temporary
tuple. T-146 accepts the same `LetPattern` grammar in a `for` binding:

```vantyx
let pairs: List[(Int, Str)] = [(1, "one"), (2, "two")]

for (number, name) in pairs:
    print(number, name)

for (a, (b, c)) in [(1, (2, "x"))]:
    print(a, b, c)

for _ in range(3):
    print("tick")
```

The interpreter remains the semantic oracle. The checker resolves the iterable
element type and checks the pattern against it; the native backend lowers the
pattern to a hidden loop temporary plus the existing local destructuring
statements. There is no new syntax, type, or error code.

## 2. Supported semantics

- A `for` binding may be a single name, `_`, or a tuple pattern with nested
  tuples and wildcards: `for (key, value) in pairs:`,
  `for (a, (b, c)) in rows:`, `for (single,) in ones:`, `for _ in items:`.
- The iterable expression is evaluated exactly once before the loop starts.
- Each iterated value must have a tuple type of the same arity. A statically
  known mismatch is `E0301`; an `Any` iterable is checked at runtime and a
  non-tuple or wrong-arity element raises `R0005` before the body runs.
- Loop bindings are immutable. Assigning to a name bound by the loop pattern is
  `E0203`, matching a single-name loop variable.
- A pattern name shadows an outer binding in the loop scope; the outer binding
  is unchanged after the loop.
- List, string, map-key, and `range(...)` iteration all accept a pattern. A
  tuple pattern over a non-tuple element type (for example `Str` or `Int`) is
  rejected by the checker.
- `break`, `continue`, mutation of outer `var` bindings, calls, side effects,
  and runtime errors inside the body behave as before.
- `_` as the whole binding evaluates the iterable and runs the body without
  introducing a readable name.

## 3. Remaining `E0401` boundaries

- Tuple destructuring in function parameters was implemented by T-147; see
  `INTEGRATION_PARAMETER_TUPLE_DESTRUCTURING.md`.
- `Any`-typed tuple elements, tuple types containing `Any`, and `match` on
  `Any` remain rejected because the native backend has no `Any` representation.
- There is still no tuple mutation, tuple iteration, tuple spread, or named
  tuple fields.
- A `for` iterable that lowers to `List[Any]` (for example an unannotated empty
  list) remains a native `E0401` boundary, exactly as before this change.

## 4. Implementation

| File | Change |
| --- | --- |
| `src/ast.rs` | `StmtKind::For` carries a `LetPattern` instead of a name and span. |
| `src/parser.rs` | `for` parses a binding pattern with the existing `LetPattern` element parser; the one-tuple help text is now context-neutral. |
| `src/checker.rs` | Resolves the element type, then checks the loop pattern with a `PatternContext::ForElement` wording for `E0301`. |
| `src/interp.rs` | Collects the pattern bindings for each iterated value with `collect_let_bindings` and binds them immutably in a fresh loop scope. |
| `src/lint.rs` | Declares loop pattern names untracked, preserving the existing policy that loop variables are not reported by `L0001`/`L0002`. |
| `src/ir.rs` | `lower_for`/`lower_for_range` keep the existing loop statements; a non-name pattern binds a hidden temporary and prepends `lower_let_pattern` statements to the body. |
| `tests/e2e.rs` | Four tests: end-to-end behavior, static errors, `Any` shape errors, and loop lint policy. |
| `tests/native.rs` | Three tests: differential behavior, runtime-error agreement, and the `Any` tuple-element `E0401` boundary. |
| `tools/differential_fuzz.py` | The tuple shape now iterates tuple lists, nested tuples, wildcards, `range(...)`, and tuple-key maps. |
| `docs/language_specification.md` | Documents loop binding patterns and updates the native subset. |
| `docs/type_system.md` | Updates the native tuple subset. |
| `docs/compiler_architecture.md` | Documents the hidden-temporary lowering. |
| `docs/decisions/ADR-0059-tuple-types-and-destructuring.md` | Records native Stage 4. |
| `docs/core/INTEGRATION_*_TUPLES*.md` | Marks the earlier `for`-binding boundaries as superseded. |

`src/codegen_c.rs` needs no change: the existing `ForRange`/`ForList`/`ForStr`/
`ForMap` statements already emit a single C loop variable and a body block, and
the prepended destructuring statements are ordinary `Let` statements.

### Lowering

`lower_for_binding` handles a plain name by declaring it directly, exactly as
before. Any other pattern allocates a fresh hidden temporary, declares it with
the element type, and calls the existing `lower_let_pattern` to declare the
pattern names and emit field reads into a prefix statement list. The body is
lowered with those names in scope and the prefix is prepended. The loop
statement therefore still names one C variable; the pattern work happens at the
top of the body.

The interpreter pushes one loop scope per iteration, collects the bindings from
the value and the pattern, and binds each name with `Type::Any`, matching the
previous single-name path. A shape mismatch returns `R0005` before the body and
before any name in that iteration is bound.

## 5. Verification

Executed on 2026-11-28 in `/tmp/opencode/vantyx-core-trim` on
`vantyx-core-agent` with `CARGO_INCREMENTAL=0`:

| Command | Result |
| --- | --- |
| `cargo build` | clean |
| `cargo build --release` | clean |
| `cargo fmt --check --all` | clean |
| `cargo clippy --all-targets -- -D warnings` | clean |
| `cargo test --test e2e for_loop_` | 4 passed |
| `cargo test --test native for_loop` | 3 passed |
| `cargo test` | 939 passed (460 library unit + 15 CLI unit + 56 AI integration + 186 e2e + 222 native) |
| `VANTYX_CC=gcc cargo test --test native` | 222 passed |
| Full sanitized native suite (`ASAN_OPTIONS=detect_leaks=0:abort_on_error=1`, `UBSAN_OPTIONS=halt_on_error=1:print_stacktrace=1`, `VANTYX_CC=tools/clang-sanitize.sh`) | 222 passed |
| `python3 tools/test_differential_fuzz.py` | 9 tests passed |
| `python3 tools/differential_fuzz.py --iterations 20 --seed 1` | 20/20 agree |
| `python3 tools/differential_fuzz.py --iterations 100 --seed 1` | 100/100 agree |
| `python3 tools/fuzz_smoke.py --binary target/debug/vantyx` | OK: 9 depth/limit cases and 400 random/mutated inputs produced controlled diagnostics |
| All five examples, interpreter and native | 5/5 build and match byte for byte |
| `python3 tools/check_links.py` | 136 links in 230 files, all resolve |

Full gate: PASSED on 2026-11-28. Manual probes additionally confirmed
`Unit` tuple elements, nested-block shadowing, and same-block shadowing
rejection (`E0202`) agree with the checker in both engines.

## 6. Security and memory

- The iterable is evaluated once; each element is read once into the hidden
  temporary, and each pattern name is an ordinary local assignment from a
  tuple field. No new heap allocation, copy loop, or ownership transfer is
  introduced beyond the tuple values the iterable already produces.
- The native path reuses the existing `ForList` bounds check, `ForMap` key
  snapshot, `ForStr` UTF-8 stepping, and `ForRange` checked count. The
  destructuring prefix runs inside the loop body after the element is bound, so
  a malformed pattern cannot read past a tuple: the checker guarantees arity
  and the IR verifier path rejects mismatched tuple types.
- Tuple values remain intentionally leaked in v0.1, like other native
  aggregates. T-146 adds no reclamation path and claims none.
- No new libc surface, file I/O, process invocation, or unsafe Rust was added.
  Generated C remains GNU C11 over libc/libm.
- The native `Any` boundary is unchanged: dynamic element types are rejected
  before loop lowering, and no dynamic shape check is compiled.

## 7. Shared-file proposals (not applied)

The protected status files still end at the pre-T-128 baseline. The integration
coordinator should add, after applying the T-128 through T-145 proposals:

- `TASKS.md`: a T-146 entry, "Tuple destructuring in `for` bindings", with
  acceptance criteria for names, wildcards, nested patterns, one-tuples,
  list/string/map/range iteration, immutability, `Any` shape errors, shadowing,
  `break`/`continue`, and the native `E0401` boundary; evidence is §5 and the
  commit hash after publication.
- `PROJECT_STATUS.md`: update the verified baseline from 932 to 939 tests
  (460 library unit + 15 CLI unit + 56 AI integration + 186 e2e + 222 native),
  add `for` binding destructuring to the native support summary, and keep tuple
  parameters in the rejection/remaining list.
- `AGENTS.md`: update the baseline test counts and the native support/rejection
  bullets the same way.
- `ROADMAP.md` / `TASK_QUEUE.md`: mark tuple destructuring in `for` bindings
  complete and leave tuple reclamation as the remaining tuple item (parameter
  destructuring is completed by T-147).

## 8. Platform and performance

- The change uses the existing C11 backend and libc-only runtime. It adds no
  platform-specific API and was built and tested on Linux only, so Windows and
  macOS verification is not claimed.
- No performance claim is made. A tuple-pattern loop adds one hidden local and
  one field read per bound name per iteration; a single-name loop keeps the
  original code path and generated C. No benchmark was run because this is a
  feature-coverage change, not an optimization.

## 9. Remaining work

- Tuple destructuring in function parameters was implemented by T-147; see
  `INTEGRATION_PARAMETER_TUPLE_DESTRUCTURING.md`.
- Tuple reclamation is part of the staged ADR-0056 work and is not attempted
  here.
- Named `Unit` globals remain rejected; `Unit` tuple elements in loop bindings
  are supported like other tuple elements, including a readable `Unit` name.
