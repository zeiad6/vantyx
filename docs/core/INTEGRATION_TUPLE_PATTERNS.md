# Integration proposal: native tuple patterns

Date: 2026-11-28
Owner: Agent 01 (core language, compiler, and runtime)
Task: T-144
Status: implemented and verified in core-owned files. Protected status files are
untouched and need the edits in §7. This task supersedes the tuple-pattern
boundary recorded by T-143 in `INTEGRATION_NATIVE_TUPLES.md`.

## 1. What changed

T-143 added native tuple values, field access, local destructuring, display,
and equality, but every tuple pattern in `match` still reached `E0401`. T-144
lowers tuple patterns through the typed IR and native backend, so ordinary
tuple matching now builds and runs with the same output as the interpreter:

```vantyx
enum Shape:
    Circle(radius: Int)
    Rect(w: Int, h: Int)

fn main():
    match (Circle(5), "c"):
        (Circle(radius), label):
            print("circle", radius, label)
        (Rect(w, h), label):
            print("rect", w, h, label)
```

The interpreter remains the semantic oracle. Exhaustiveness, arity, and type
checking stay in the checker; the native backend only lowers patterns the
checker accepted. There is no new syntax and no new error code.

## 2. Supported semantics

- Irrefutable tuple patterns bind every element: `(a, b):`, `(point, (n, text)):`.
  Bindings are ordinary immutable arm-scope locals; `_` ignores a position.
- Literal element patterns: `(1, text):`, `(true, text):`, `("a", n):`.
- Integer range element patterns: `(0..3, text):`, `(3..=5, text):`.
- Enum variant patterns inside tuples and tuple patterns inside variant
  payloads, including nested payload bindings.
- Nested tuple patterns at arbitrary checked depth, with binding paths that mix
  tuple indexes and enum payload fields.
- Guards on irrefutable and refutable tuple patterns, including nested
  bindings. A guard on an irrefutable tuple pattern declares its bindings inside
  the generated guard condition, so it reads the same values the arm body sees.
- Top-level or-patterns whose alternatives are tuple patterns, with the same
  shared binding names and types. Binding initialization follows the matched
  alternative.
- Match statements and match expressions, including tuple patterns over a call
  result. The scrutinee is evaluated once into a temporary as before.
- Tuple patterns work for tuples containing scalars, strings, structs, enums,
  lists, maps, and other tuples. Element tests reuse the existing literal,
  range, and enum condition generation.

## 3. Remaining `E0401` boundaries

- Top-level tuple destructuring (`let (a, b) = ...` outside a function) was
  implemented by T-145; see `INTEGRATION_TOP_LEVEL_TUPLE_DESTRUCTURING.md`.
- `Any`-typed tuple elements, tuple types containing `Any`, and `match` on
  `Any` remain rejected because the native backend has no `Any` representation.
- There is still no tuple mutation, tuple iteration, tuple spread, or named
  tuple fields. `for` binding destructuring was implemented by T-146; parameter
  destructuring by T-147; see `INTEGRATION_FOR_TUPLE_DESTRUCTURING.md` and
  `INTEGRATION_PARAMETER_TUPLE_DESTRUCTURING.md`.
- A tuple pattern cannot be used where the checker requires a single expression
  body in a match expression; that is the existing match-expression grammar,
  not a tuple restriction.

## 4. Implementation

| File | Change |
| --- | --- |
| `src/ir.rs` | Adds `IrPattern::Tuple`; generalizes `IrFieldPath` into enum payload steps and tuple-index steps; lowers tuple patterns with checked arity and types, including `PatternArg` bindings, wildcards, and nested patterns. |
| `src/codegen_c.rs` | Emits positional tuple tests for refutable elements, collects tuple-pattern bindings, resolves binding paths through tuple fields and enum payloads, declares bindings for guards on irrefutable patterns, and registers tuple element descriptors from patterns. |
| `tests/native.rs` | Replaces the tuple-pattern rejection test with four differential tests covering literals, ranges, nesting, enum payloads, guards, or-patterns, match expressions, value-semantics bindings, and a failing guard. |
| `tools/differential_fuzz.py` | Extends the tuple shape with irrefutable, literal, nested, guarded, or-pattern, and match-expression tuple patterns. |
| `docs/language_specification.md` | Moves tuple patterns into the supported native subset and updates the rejected/not-implemented lists. |
| `docs/type_system.md` | Updates the native subset description. |
| `docs/compiler_architecture.md` | Documents `IrPattern::Tuple` and mixed tuple/enum binding paths. |
| `docs/decisions/ADR-0059-tuple-types-and-destructuring.md` | Records native Stage 2 and the remaining top-level destructuring boundary. |
| `docs/core/INTEGRATION_NATIVE_TUPLES.md` | Marks the T-143 tuple-pattern boundary as superseded by T-144. |

`src/checker.rs`, `src/interp.rs`, `src/value.rs`, and `src/parser.rs` need no
change: tuple patterns, exhaustiveness, and interpreter semantics already exist
from T-128. No dependency, syntax, or error code was added.

### Lowering and codegen

A tuple pattern lowers to `IrPattern::Tuple { elements }`. Each binding records
the access path from the match scrutinee: `IrFieldPath::Tuple { index }` emits
`->vantyx_tN`, while `IrFieldPath::Variant { variant, field }` emits the
existing `->payload.<variant>.<field>`. Refutable elements produce conditions
such as `scrutinee->vantyx_t0 == 1`; irrefutable elements produce no condition,
so an all-binding tuple pattern remains an unguarded arm. Or-patterns keep the
existing shared-binding declaration and per-alternative assignment logic.

The guard fix is independent of tuples: an irrefutable pattern with bindings and
a guard previously returned the guard expression without declaring the bindings.
It now returns a GNU C statement expression that declares the bindings and then
evaluates the guard, so `(n, text) if n > 2:` compiles and reads the bound
values.

## 5. Verification

Executed on 2026-11-28 in `/tmp/opencode/vantyx-core-trim` on
`vantyx-core-agent` with `CARGO_INCREMENTAL=0`:

| Command | Result |
| --- | --- |
| `cargo build` / `cargo build --release` | clean |
| `cargo fmt --check --all` | clean |
| `cargo clippy --all-targets -- -D warnings` | clean |
| `cargo test --test native tuple` | 12 passed |
| `cargo test` | 929 passed (460 library unit + 15 CLI unit + 56 AI integration + 182 e2e + 216 native) |
| `VANTYX_CC=gcc cargo test --test native` | 216 passed |
| Full sanitized native suite (`ASAN_OPTIONS=detect_leaks=0:abort_on_error=1`, `UBSAN_OPTIONS=halt_on_error=1:print_stacktrace=1`, `VANTYX_CC=tools/clang-sanitize.sh`) | 216 passed |
| `python3 tools/test_differential_fuzz.py` | 9 tests passed |
| `python3 tools/differential_fuzz.py --iterations 100 --seed 1` | 100/100 agree |
| `python3 tools/fuzz_smoke.py --binary target/debug/vantyx` | 9 depth/limit cases and 400 random/mutated inputs |
| All five examples, interpreter and native | identical output |
| `python3 tools/check_links.py` | 136 links in 227 files resolve |

Full gate: PASSED on 2026-11-28.

## 6. Security and memory

- Pattern matching only reads tuple fields and enum payloads that the checker
  proved present. Bindings are C locals holding existing values; no new heap
  allocation, copy loop, or ownership transfer is introduced.
- Guard conditions use a scoped GNU C statement expression. The guard and arm
  body each declare their own bindings, so no binding outlives its arm and no
  pointer is retained after the match.
- Tuple values remain intentionally leaked in v0.1, like other native
  aggregates. T-144 adds no reclamation path and claims none.
- No new libc surface, file I/O, process invocation, or unsafe Rust was added.
  Generated C remains GNU C11 over libc/libm.
- The native `Any` boundary is unchanged: `match` on `Any` and `Any` tuple
  elements are rejected before pattern lowering.

## 7. Shared-file proposals (not applied)

The protected status files still end at the pre-T-128 baseline. The integration
coordinator should add, after applying the T-128 through T-143 proposals:

- `TASKS.md`: a T-144 entry, "Native tuple patterns", with acceptance criteria
  for literal, range, nested, enum, guard, and or-pattern combinations, plus
  the remaining top-level destructuring boundary; evidence is §5 and the commit
  hash after publication.
- `PROJECT_STATUS.md`: update the verified baseline from 926 to 929 tests
  (460 library unit + 15 CLI unit + 56 AI integration + 182 e2e + 216 native),
  add native tuple patterns to the native support summary, and remove tuple
  match patterns from the native rejection list.
- `AGENTS.md`: update the baseline test counts and the native support/rejection
  bullets the same way.
- `ROADMAP.md` / `TASK_QUEUE.md`: mark native tuple patterns complete and leave
  top-level tuple destructuring and tuple reclamation as remaining work.

## 8. Platform and performance

- The change uses the existing C11 backend and libc-only runtime. It adds no
  platform-specific API and was built and tested on Linux only, so Windows and
  macOS verification is not claimed.
- No performance claim is made. Tuple patterns compile to direct field reads
  and scalar comparisons; an irrefutable pattern adds no runtime test. No
  benchmark was run because this is a feature-coverage change, not an
  optimization.

## 9. Remaining work

- Native top-level tuple destructuring was implemented by T-145; see
  `INTEGRATION_TOP_LEVEL_TUPLE_DESTRUCTURING.md`.
- Tuple destructuring in function parameters was implemented by T-147; see
  `INTEGRATION_PARAMETER_TUPLE_DESTRUCTURING.md`. `for` binding destructuring
  was implemented by T-146; see `INTEGRATION_FOR_TUPLE_DESTRUCTURING.md`.
- Tuple reclamation is part of the staged ADR-0056 work and is not attempted
  here.
