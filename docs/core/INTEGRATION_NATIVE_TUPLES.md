# Integration proposal: native tuple Stage 1

Date: 2026-11-28
Owner: Agent 01 (core language, compiler, and runtime)
Task: T-143
Status: implemented in core-owned files; the final gate evidence is recorded in
§5. Protected status files are untouched and need the edits in §7. T-144 later
implements native tuple patterns; see `INTEGRATION_TUPLE_PATTERNS.md`.

## 1. What changed

Tuples were interpreter-only after T-128: every tuple type, literal, field
access, and destructuring binding reached `E0401` in the native backend. T-143
implements native tuple Stage 1 so ordinary tuple programs build and run with
the same output as the interpreter:

```vantyx
fn split(n: Int) -> (Int, Str):
    return (n, "x")

fn main():
    let pair: (Int, Str) = split(1)
    print(pair)
    print(pair.1)
    let (number, text) = pair
    print(number + 1, text)
```

This is a native backend coverage change, not new language syntax. The
interpreter remains the semantic oracle; every supported construct is compared
byte-for-byte, and the remaining tuple constructs are still rejected with
`E0401`.

While testing tuple equality, T-143 also fixed a pre-existing native enum
equality divergence: the native enum path short-circuited on pointer identity,
but the interpreter compares enum payloads elementwise. An enum holding NaN was
therefore equal to itself natively and unequal in the interpreter. The enum
equality path now matches the interpreter, and a differential test covers
`e == e`, `e != e`, separately constructed NaN enums, and tuples containing
such enums. Lists, maps, and structs keep their interpreter-matching
pointer-identity shortcut.

## 2. Supported semantics

- Tuple types: `(T, U, ...)` and `(T,)` in annotations, parameters, return
  types, struct fields, enum payloads, list elements, map keys, and map values.
  `()` remains `Unit`; no zero-element tuple type is created.
- Tuple literals `(a, b)` and `(a,)` evaluate elements left to right exactly
  once. The result is a fresh heap-allocated tuple value.
- Element access `pair.0`, `pair.1`, chained `nested.1.0`, and access through a
  call, list index, map lookup, struct field, or a tuple bound from an enum
  payload by `match`. The base expression is evaluated once. Enum payload
  fields are not directly accessible with `.`; that is an existing language
  rule (`E0304`), not a tuple limitation.
- Local `let`/`var` destructuring, including nesting and `_`:
  `let (a, (b, c)) = init`, `var (x, _) = init`. The initializer is evaluated
  once into a temporary before any name is bound. `var` bindings are
  assignable; tuple elements themselves remain immutable.
- Display uses parentheses, quotes nested strings, and keeps the trailing comma
  for one-element tuples. `type(tuple)` is `"Tuple"`. Interpolation and `str`
  use the same rendering.
- Structural equality and inequality compare element by element. A tuple
  containing NaN is not equal to itself, matching the interpreter; a tuple is
  never equal to a list, struct, enum, or another arity.
- Tuples work as map keys through the existing linear structural-key path and
  as `contains`/`index_of` inputs through list element descriptors. `sorted`
  still accepts only `Int`/`Float`/`Str`/`Bool` lists, so a tuple list is
  `E0301`, unchanged by this task.
- Tuple values nested in structs, enums, lists, and maps participate in those
  types' display, equality, and construction behavior. Like the containing
  aggregates, they are intentionally leaked in v0.1.

## 3. Remaining `E0401` boundaries

- Tuple patterns in `match` arms were implemented by T-144; see
  `INTEGRATION_TUPLE_PATTERNS.md`.
- Top-level tuple destructuring (`let (a, b) = ...` outside a function) was
  implemented by T-145; see `INTEGRATION_TOP_LEVEL_TUPLE_DESTRUCTURING.md`.
- `Any`-typed tuple elements, tuple types containing `Any`, and dynamically
  typed tuple operations are rejected because the native backend has no `Any`
  representation. Programs that need them must use `vantyx run`. A `Unit`
  binding is rejected like any other `Unit` global, while a `Unit` wildcard
  position is allowed.
- There is still no tuple mutation, tuple iteration, tuple spread, or named
  tuple fields. `for` binding destructuring was implemented by T-146; parameter
  destructuring by T-147; see `INTEGRATION_FOR_TUPLE_DESTRUCTURING.md` and
  `INTEGRATION_PARAMETER_TUPLE_DESTRUCTURING.md`.

## 4. Implementation

| File | Change |
| --- | --- |
| `src/ir.rs` | Adds `IrType::Tuple`, `IrExprKind::Tuple`, and `IrExprKind::TupleField`; lowers tuple types, literals, field access, equality, and local `let`/`var` destructuring; keeps tuple match patterns and top-level destructuring at `E0401`. |
| `src/codegen_c.rs` | Adds per-tuple C struct definitions and forward declarations, tuple construction and field access, display and equality helpers, `VANTYX_T_TUPLE` descriptors, descriptor collection, zero values, and display/equality dispatch; makes enum equality elementwise so NaN payloads match the interpreter. |
| `tests/native.rs` | Replaces the blanket tuple-rejection test with nine differential/rejection tests covering construction, access, destructuring, display, equality, nesting, evaluation order, runtime errors, NaN payloads, `Any` elements, tuple patterns, and top-level destructuring. |
| `tools/differential_fuzz.py` | Adds a thirteenth `tuple_program` shape covering construction, access, destructuring, display, equality, collection nesting, and map keys. |
| `docs/language_specification.md` | Documents the native tuple subset and updates the supported/rejected/not-implemented lists. |
| `docs/type_system.md` | Updates the native subset description. |
| `docs/compiler_architecture.md` | Adds structural tuples to the IR lowering guarantees and implemented-feature list. |
| `docs/memory_model.md` | Records tuple layout, allocation, display, equality, and map-key behavior. |
| `docs/security.md` | Records tuple allocation, equality, display, and map-key limits and the enum NaN equality rule. |
| `docs/decisions/ADR-0059-tuple-types-and-destructuring.md` | Records native Stage 1, its layout, and the remaining boundaries. |
| `docs/decisions/ADR-0012-native-enums.md` | Records elementwise enum equality and the NaN parity rule. |

`src/checker.rs`, `src/interp.rs`, and `src/value.rs` need no change: the
interpreter already implements tuple types, values, destructuring, patterns,
display, and equality from T-128. No dependency, syntax, or error code was
added.

### Native layout

Each distinct tuple type gets a heap-allocated C struct with one positional
field per element. The struct name is derived from the tuple descriptor index,
so nested tuples use stable, collision-free names. Construction allocates a
zeroed struct and assigns elements in source order. Tuple descriptors use
`VANTYX_T_TUPLE` rather than reusing the struct kind because struct equality
short-circuits identical pointers, while tuple equality must stay elementwise
for NaN. The equality runtime still pushes tuple pairs on its visited-pair
stack, so cycles that pass through a mutable container terminate with the same
coinductive result as the interpreter.

Tuple display deliberately does not track tuple identity: the interpreter's
tuple display does not either, and adding a tuple identity frame would change
cyclic display output. Display depth is capped at 64, matching the interpreter.

## 5. Verification

Focused checks executed on 2026-11-28 in `/tmp/opencode/vantyx-core-trim` on
`vantyx-core-agent` with `CARGO_INCREMENTAL=0`:

| Command | Result |
| --- | --- |
| `cargo build` / `cargo build --release` | clean |
| `cargo fmt --check --all` | clean |
| `cargo clippy --all-targets -- -D warnings` | clean |
| `cargo test --test native tuple` | 9 passed |
| `cargo test` | 926 passed (460 library unit + 15 CLI unit + 56 AI integration + 182 e2e + 213 native) |
| `VANTYX_CC=gcc cargo test --test native` | 213 passed |
| Full sanitized native suite (`ASAN_OPTIONS=detect_leaks=0:abort_on_error=1`, `UBSAN_OPTIONS=halt_on_error=1:print_stacktrace=1`, `VANTYX_CC=tools/clang-sanitize.sh`) | 213 passed |
| `python3 tools/test_differential_fuzz.py` | 9 tests passed |
| `python3 tools/differential_fuzz.py --iterations 100 --seed 1` | 100/100 agree |
| `python3 tools/fuzz_smoke.py --binary target/debug/vantyx` | 9 depth/limit cases and 400 random/mutated inputs |
| All five examples, interpreter and native | identical output |
| `python3 tools/check_links.py` | 136 links in 227 files resolve |

Full gate: PASSED on 2026-11-28.

## 6. Security and memory

- Every tuple value is allocated with the checked runtime allocator and is
  intentionally leaked in v0.1, like native strings, structs, enums, lists, and
  maps. T-143 adds no reclamation path and claims none.
- Display and equality are bounded: display stops at depth 64, equality stops
  at depth 64 and uses the existing 128-frame visited-pair stack. Enum and
  tuple equality do not trust pointer identity, so NaN payloads compare
  elementwise as in the interpreter.
- Tuple map keys use the existing linear structural-equality path, so they are
  O(n) per lookup and do not enter the fixed-seed scalar hash index.
- The native boundary still rejects every `Any` path. A tuple containing an
  `Any` element cannot be represented, so no dynamic tuple operation can bypass
  static checking.
- No new libc surface, file I/O, process invocation, or unsafe Rust was added.
  Generated C remains GNU C11 over libc/libm.

## 7. Shared-file proposals (not applied)

The protected status files still end at the pre-T-128 baseline. The integration
coordinator should add:

- `TASKS.md`: a T-143 entry, "Native tuple Stage 1", with acceptance criteria
  for tuple types, literals, field access, local `let`/`var` destructuring,
  display, equality, nesting, differential tests, and the remaining `E0401`
  boundaries; evidence is §5 and commit hash after publication.
- `PROJECT_STATUS.md`: update the verified baseline from 918 to 926 tests
  (460 library unit + 15 CLI unit + 56 AI integration + 182 e2e + 213 native),
  add native tuple Stage 1 to the native support summary, move tuple match
  patterns and top-level tuple destructuring to the native rejection list, and
  record the elementwise enum equality fix.
- `AGENTS.md`: update the baseline test counts and the native support/rejection
  bullets the same way.
- `ROADMAP.md` / `TASK_QUEUE.md`: mark tuple native Stage 1 complete and leave
  tuple match patterns, top-level destructuring, and tuple reclamation as
  remaining work.

## 8. Platform and performance

- The change uses the existing C11 backend and libc-only runtime. It adds no
  platform-specific API; it was built and tested on Linux only, so Windows and
  macOS verification is not claimed.
- No performance claim is made. Tuple construction is one allocation per
  literal, field access is a direct struct read, and display/equality reuse the
  existing builder and structural-comparison paths. No benchmark was run
  because the change adds a feature rather than optimizing an existing one.

## 9. Remaining work

- Native tuple match patterns, including nested and literal tuple patterns,
  were implemented by T-144; see `INTEGRATION_TUPLE_PATTERNS.md`.
- Native top-level tuple destructuring was implemented by T-145; see
  `INTEGRATION_TOP_LEVEL_TUPLE_DESTRUCTURING.md`.
- Tuple reclamation is part of the staged ADR-0056 work and is not attempted
  here.
