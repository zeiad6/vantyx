# Integration proposal: native top-level tuple destructuring

Date: 2026-11-28
Owner: Agent 01 (core language, compiler, and runtime)
Task: T-145
Status: implemented and verified in core-owned files. Protected status files are
untouched and need the edits in §7. This task supersedes the top-level
destructuring boundary recorded by T-143 in `INTEGRATION_NATIVE_TUPLES.md` and
by T-144 in `INTEGRATION_TUPLE_PATTERNS.md`.

## 1. What changed

T-143 added native tuple values and local destructuring but rejected every
file-scope destructuring binding with `E0401`. T-145 registers each name bound
by a top-level pattern as a global, evaluates the initializer once into a local
temporary in the top-level entry, and emits ordered `GlobalInit` statements
from that temporary. Ordinary file-scope destructuring now builds and runs with
the same output as the interpreter:

```vantyx
let (left, right) = (1, "one")
let (count, (flag, label)) = (2, (true, "two"))
var (total, _) = (4, 99)

print(left, right, count, flag, label, total)
total = total + 1
print(total)
```

The interpreter remains the semantic oracle. The checker still owns tuple
arity, element types, mutability, duplicate names, and `Any` shape rules; the
native backend only lowers patterns the checker accepted. There is no new
syntax and no new error code.

## 2. Supported semantics

- File-scope `let`/`var` destructuring with names, wildcards, and nested tuple
  patterns: `let (a, (b, c)) = ...`, `var (x, _) = ...`.
- The initializer is evaluated exactly once, into a local temporary in the
  generated top-level entry, before any bound global is initialized.
- Bound globals are initialized in pattern order. A later declaration sees the
  same values the interpreter sees, and a read of a not-yet-initialized global
  still raises `R0009` with the same first error line.
- Optional tuple annotations: `let (a, b): (Int, Str) = ...`. Each binding
  receives the annotated element type.
- One-element tuples: `let (single,) = (8,)`.
- Initializers may be tuple literals, calls returning tuples, global reads,
  struct/enum/list/map values, and nested tuples. A failing initializer exits
  with the same runtime error as the interpreter before any binding is
  initialized.
- `var` bindings are ordinary mutable globals and can be assigned from
  functions or top-level code. `let` bindings keep their checker-enforced
  immutability.
- A wildcard position binds nothing, so a `Unit` element is allowed when it is
  ignored: `let (_, value) = (print("side"), 1)` evaluates the call and binds
  `value`.
- Functions declared before or after the destructuring can read the resulting
  globals through the normal global lookup and initialization check.

## 3. Remaining `E0401` boundaries

- A named `Unit` binding is rejected with the existing `Unit`-global message,
  matching an ordinary `let x = print(...)` at file scope. A `Unit` wildcard is
  allowed because it binds nothing.
- `Any`-typed initializers, tuple elements of type `Any`, and `match` on `Any`
  remain rejected because the native backend has no `Any` representation.
- Tuple destructuring in function parameters was implemented by T-147; see
  `INTEGRATION_PARAMETER_TUPLE_DESTRUCTURING.md`. `for` binding destructuring
  was implemented by T-146; see `INTEGRATION_FOR_TUPLE_DESTRUCTURING.md`.
- There is still no tuple mutation, tuple iteration, tuple spread, or named
  tuple fields.

## 4. Implementation

| File | Change |
| --- | --- |
| `src/ir.rs` | Handles `StmtKind::LetPattern` in the global collection pass, adds `collect_global_pattern`, lowers top-level patterns with `lower_global_pattern`, and keeps the existing local path unchanged. |
| `tests/native.rs` | Replaces the top-level rejection test with four differential/boundary tests covering nested patterns, annotations, one-element tuples, mutation, calls, side effects, runtime errors, `R0009` ordering, and the `Unit` binding boundary. |
| `tools/differential_fuzz.py` | Adds file-scope destructuring and mutation to the tuple shape, then calls `main()` explicitly because top-level statements are the entry. |
| `docs/language_specification.md` | Documents file-scope destructuring semantics and moves it into the native subset. |
| `docs/type_system.md` | Updates the native subset description. |
| `docs/compiler_architecture.md` | Documents global registration and ordered `GlobalInit` lowering. |
| `docs/decisions/ADR-0059-tuple-types-and-destructuring.md` | Records native Stage 3. |
| `docs/core/INTEGRATION_NATIVE_TUPLES.md` | Marks the T-143 top-level boundary as superseded. |
| `docs/core/INTEGRATION_TUPLE_PATTERNS.md` | Marks the T-144 top-level boundary as superseded. |

`src/checker.rs`, `src/interp.rs`, `src/value.rs`, `src/codegen_c.rs`, and
`src/parser.rs` need no change: the checker, interpreter, and C backend already
support the required values and `GlobalInit` statements. No dependency, syntax,
or error code was added.

### Lowering

The collection pass resolves the pattern type from the annotation or the
initializer's inferred type, converts it to `IrType`, and walks the pattern in
order. Each name is added to `global_names` and `global_types` and receives an
`IrGlobal`; wildcards are skipped. This happens before function bodies are
lowered, so forward references to the new globals resolve.

The lowering pass evaluates the initializer into a fresh local temporary with
an ordinary `Let`, then walks the pattern again. A name emits `GlobalInit` from
the temporary field; a nested tuple emits a nested local temporary and recurses.
The generated top-level entry therefore has the same observable order as the
interpreter: initializer effects first, then binding initialization in pattern
order, then the remaining top-level statements.

## 5. Verification

Executed on 2026-11-28 in `/tmp/opencode/vantyx-core-trim` on
`vantyx-core-agent` with `CARGO_INCREMENTAL=0`:

| Command | Result |
| --- | --- |
| `cargo build` | clean |
| `cargo build --release` | clean |
| `cargo fmt --check --all` | clean |
| `cargo clippy --all-targets -- -D warnings` | clean |
| `cargo test --test native top_level_tuple` | 4 passed |
| `cargo test` | 932 passed (460 library unit + 15 CLI unit + 56 AI integration + 182 e2e + 219 native) |
| `VANTYX_CC=gcc cargo test --test native` | 219 passed |
| Full sanitized native suite (`ASAN_OPTIONS=detect_leaks=0:abort_on_error=1`, `UBSAN_OPTIONS=halt_on_error=1:print_stacktrace=1`, `VANTYX_CC=tools/clang-sanitize.sh`) | 219 passed |
| `python3 tools/test_differential_fuzz.py` | 9 tests passed |
| `python3 tools/differential_fuzz.py --iterations 20 --seed 1` | 20/20 agree |
| `python3 tools/differential_fuzz.py --iterations 100 --seed 1` | 100/100 agree |
| `python3 tools/fuzz_smoke.py --binary target/debug/vantyx` | 9 depth/limit cases and 400 random/mutated inputs |
| All five examples, interpreter and native | identical output |
| `python3 tools/check_links.py` | 136 links in 228 files resolve |

Full gate: PASSED on 2026-11-28.

## 6. Security and memory

- The initializer is evaluated exactly once into a local temporary; bindings are
  plain global assignments from already-computed fields. No new heap
  allocation, copy loop, or ownership transfer is introduced beyond the tuple
  values the initializer already creates.
- The generated top-level entry uses the existing `GlobalInit` path, so each
  global's initialization flag is set immediately after its value. A read
  before initialization still fails through `vantyx_check_init`, preserving
  `R0009` rather than exposing a zero value.
- Tuple values remain intentionally leaked in v0.1, like other native
  aggregates. T-145 adds no reclamation path and claims none.
- No new libc surface, file I/O, process invocation, or unsafe Rust was added.
  Generated C remains GNU C11 over libc/libm.
- The native `Any` boundary is unchanged: `Any` tuple elements are rejected
  before pattern lowering, and no dynamic shape check is compiled.

## 7. Shared-file proposals (not applied)

The protected status files still end at the pre-T-128 baseline. The integration
coordinator should add, after applying the T-128 through T-144 proposals:

- `TASKS.md`: a T-145 entry, "Native top-level tuple destructuring", with
  acceptance criteria for nested patterns, annotations, one-element tuples,
  mutation, evaluation order, `R0009`, and the `Unit` binding boundary; evidence
  is §5 and the commit hash after publication.
- `PROJECT_STATUS.md`: update the verified baseline from 929 to 932 tests
  (460 library unit + 15 CLI unit + 56 AI integration + 182 e2e + 219 native),
  add top-level tuple destructuring to the native support summary, and remove
  it from the native rejection list.
- `AGENTS.md`: update the baseline test counts and the native support/rejection
  bullets the same way.
- `ROADMAP.md` / `TASK_QUEUE.md`: mark top-level tuple destructuring complete
  and leave tuple reclamation as the remaining tuple item (`for` bindings are
  complete after T-146 and parameter patterns after T-147).

## 8. Platform and performance

- The change uses the existing C11 backend and libc-only runtime. It adds no
  platform-specific API and was built and tested on Linux only, so Windows and
  macOS verification is not claimed.
- No performance claim is made. Top-level destructuring is a one-time startup
  sequence: one tuple evaluation, one local temporary, and one assignment per
  named binding. No benchmark was run because this is a feature-coverage
  change, not an optimization.

## 9. Remaining work

- Tuple destructuring in function parameters was implemented by T-147; see
  `INTEGRATION_PARAMETER_TUPLE_DESTRUCTURING.md`. `for` binding destructuring
  was implemented by T-146; see `INTEGRATION_FOR_TUPLE_DESTRUCTURING.md`.
- Tuple reclamation is part of the staged ADR-0056 work and is not attempted
  here.
- Named `Unit` globals remain rejected; supporting them would require a
  concrete representation decision for `Unit` globals, not a tuple change.
