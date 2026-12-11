# Integration proposal: tuple destructuring in function parameters

Date: 2026-11-28
Owner: Agent 01 (core language, compiler, and runtime)
Task: T-147
Status: implemented and verified in core-owned files. Protected status files are
untouched and need the edits in §7. This task supersedes the parameter
destructuring boundary recorded by T-143 in `INTEGRATION_NATIVE_TUPLES.md`, by
T-144 in `INTEGRATION_TUPLE_PATTERNS.md`, by T-145 in
`INTEGRATION_TOP_LEVEL_TUPLE_DESTRUCTURING.md`, and by T-146 in
`INTEGRATION_FOR_TUPLE_DESTRUCTURING.md`.

## 1. What changed

T-146 completed tuple destructuring in `for` bindings, but a function parameter
could still bind only one name. Returning a pair therefore forced either a
temporary binding or a struct. T-147 accepts the same `LetPattern` grammar in a
parameter position:

```vantyx
fn add((a, b): (Int, Int)) -> Int:
    return a + b

fn describe((value, (text, flag)): (Int, (Str, Bool))) -> Str:
    if flag:
        return text
    return str(value)

fn ignore(_: Int, (_, value): (Int, Str)) -> Str:
    return value

print(add((2, 3)))
```

A parameter is still one positional argument of its annotated type. The
pattern only binds names inside the callee. The interpreter remains the
semantic oracle, and the native backend lowers the same shape for the static
subset. There is no new syntax, type, or error code.

## 2. Supported semantics

- A parameter may be a plain name, `_`, or a tuple pattern with nested tuples
  and wildcards: `(a, b)`, `(a, (b, c))`, `(single,)`, `(_, value)`.
- The parameter remains one positional argument. Calls are unchanged:
  `add((2, 3))`. Function calls do not support named arguments generally, so a
  destructured parameter has no named-argument form.
- An annotated parameter type must be a tuple of the same arity. A non-tuple
  annotation or an arity mismatch is `E0301` with a parameter-specific help
  message.
- An unannotated parameter has type `Any`. Its runtime value is shape-checked
  before any name is bound; a non-tuple or wrong-arity argument raises `R0005`.
  This matches unannotated `let` destructuring.
- Each bound name receives the corresponding element type. The names are
  immutable, so assigning to one is `E0203`, matching a plain parameter.
- Duplicate names within one pattern or across the whole parameter list are
  `E0202`. A bound name that shadows a builtin function is also `E0202`, as for
  a plain parameter.
- `main` must still take zero parameters (`E0308`), including a destructured
  parameter.
- `_` binds nothing. A whole-parameter `_` still consumes its argument and is
  not reported by `L0004`.
- `L0004` is reported per bound name, so an unused tuple element can be
  replaced by `_` without changing the call site. Names with a leading
  underscore keep the existing intentional-unused policy.
- Argument expressions are evaluated left to right at the call site exactly as
  before. Validation and binding happen after all arguments are evaluated,
  matching ordinary parameters.
- Recursion, modules, guards, loops, and all existing body constructs work with
  destructured parameters because the names are ordinary immutable locals.
- A parameter whose type is a tuple containing `Any`, or whose type is `Any`,
  remains a native `E0401` boundary; the interpreter supports it.

## 3. Remaining `E0401` boundaries

- `Any`-typed parameters, including every unannotated destructured parameter,
  are rejected natively because the backend has no dynamic value
  representation.
- Tuple types containing `Any`, `List[Any]`, `Map[Any, *]`, `Any` enum
  payloads, and `match` on `Any` remain rejected.
- There is still no tuple mutation, tuple iteration, tuple spread, or named
  tuple fields.
- Tuple reclamation is part of the staged ADR-0056 work and is not attempted
  here.

## 4. Implementation

| File | Change |
| --- | --- |
| `src/ast.rs` | `Param` carries a `LetPattern` instead of a single name; `LetPattern::names()` and `label()` provide ordered bindings and a diagnostic label. |
| `src/parser.rs` | A parameter parses the existing `parse_let_pattern_element`, so names, `_`, nested tuples, and one-tuples share the binding grammar; a unit test asserts the parsed shape and ordered names. |
| `src/checker.rs` | `ParamSig` carries the pattern; signature collection walks every bound name for builtin-shadow and duplicate checks; function checking declares each name with its element type through `check_let_pattern` with a `Parameter` context. |
| `src/interp.rs` | Each argument is validated once, then a plain-name pattern keeps the old bind path and a tuple pattern reuses `collect_let_bindings`; shape errors surface as `R0005`. |
| `src/lint.rs` | Every name bound by a parameter pattern is declared as a parameter, so `L0004` applies per name. |
| `src/ir.rs` | A destructured parameter keeps its single C parameter under a fresh hidden local name and prepends the existing local destructuring statements; a plain-name parameter keeps its original name and emits no prelude. |
| `tests/e2e.rs` | Four tests: behavior, static errors, runtime `Any` shape errors, and per-name lint reporting. |
| `tests/native.rs` | Four tests: differential behavior, `Unit` element plus call-site evaluation order, body runtime-error agreement, and the `Any`-parameter `E0401` boundary. |
| `tools/differential_fuzz.py` | The tuple shape now declares destructured parameters, a nested parameter, a wildcard parameter, and a recursive tuple-parameter function. |
| `docs/language_specification.md` | Documents parameter patterns, the native subset, and the lint behavior. |
| `docs/type_system.md` | Documents parameter typing and immutability. |
| `docs/compiler_architecture.md` | Documents the hidden-parameter lowering. |
| `docs/linting.md` | Documents per-name `L0004` reporting for tuple parameters. |
| `docs/decisions/ADR-0059-tuple-types-and-destructuring.md` | Records native Stage 5. |

`src/codegen_c.rs` needs no change: the C signature still has one parameter per
source parameter, and the prepended destructuring statements are ordinary `Let`
statements over `TupleField` reads.

### Lowering

The checker stores the source pattern in `ParamSig` and a source-shaped label
such as `(a, b)` for diagnostics. Signature collection checks every pattern
name, then `check_function` declares the names with the element types resolved
from the annotated tuple type. The interpreter validates the argument against
the parameter type, then binds either the plain name or the collected pattern
bindings.

The IR keeps `IrParam` as one C parameter. For a destructured parameter it
chooses a fresh hidden local name, declares that name with the tuple type, and
calls the existing `lower_let_pattern` into a function prelude. The prelude runs
before the user body, so later locals can shadow the bound names exactly as in
the interpreter. A plain-name parameter is emitted exactly as before, so
existing native output and the call ABI are unchanged.

## 5. Verification

Executed on 2026-11-28 in `/tmp/opencode/vantyx-core-trim` on
`vantyx-core-agent` with `CARGO_INCREMENTAL=0`:

| Command | Result |
| --- | --- |
| `cargo build` | clean |
| `cargo build --release` | clean |
| `cargo fmt --check --all` | clean |
| `cargo clippy --all-targets -- -D warnings` | clean |
| `cargo test --test e2e parameter_tuple` | 4 passed |
| `cargo test --test native parameter_tuple` | 4 passed |
| `cargo test --lib parser::tests::parses_tuple_parameter_patterns` | 1 passed |
| `cargo test` | 948 passed (461 library unit + 15 CLI unit + 56 AI integration + 190 e2e + 226 native) |
| `VANTYX_CC=gcc cargo test --test native` | 226 passed |
| Full sanitized native suite (`ASAN_OPTIONS=detect_leaks=0:abort_on_error=1`, `UBSAN_OPTIONS=halt_on_error=1:print_stacktrace=1`, `VANTYX_CC=tools/clang-sanitize.sh`) | 226 passed |
| `python3 tools/test_differential_fuzz.py` | 9 tests passed |
| `python3 tools/differential_fuzz.py --iterations 100 --seed 1` | 100/100 agree |
| `python3 tools/fuzz_smoke.py --binary target/debug/vantyx` | OK |
| All five examples, interpreter and native | 5/5 build and match byte for byte |

Manual probes additionally confirmed nested tuples, one-element tuples,
wildcard parameters, recursive tuple parameters, `Unit` elements, call-site
evaluation order, static arity/type errors, duplicate and builtin-shadow
diagnostics, `main` rejection, and `Any` shape errors in the interpreter.

## 6. Security and memory

- A destructured parameter reuses the argument value. The interpreter clones
  the value into each binding through the existing binding path; the native
  backend reads tuple fields into ordinary locals. No new heap allocation,
  copy loop, or ownership transfer is introduced beyond what the caller
  already produced.
- The checker guarantees arity for statically typed parameters. The native IR
  path rejects a mismatched tuple type as an internal error rather than
  emitting an out-of-bounds field read. Dynamic shapes are checked by the
  interpreter before any name is bound.
- Tuple values remain intentionally leaked in v0.1, like other native
  aggregates. T-147 adds no reclamation path and claims none.
- No new libc surface, file I/O, process invocation, or unsafe Rust was added.
  Generated C remains GNU C11 over libc/libm.
- The hidden C parameter name comes from the existing fresh-temporary counter,
  so it cannot collide with later temporaries. The `__vantyx_tmp` namespace is
  already reserved by the backend; this change does not widen the pre-existing
  user-identifier caveat.
- The native `Any` boundary is unchanged: dynamic parameter types are rejected
  before lowering, and no dynamic shape check is compiled.

## 7. Shared-file proposals (not applied)

The protected status files still end at the pre-T-128 baseline. The integration
coordinator should add, after applying the T-128 through T-146 proposals:

- `TASKS.md`: a T-147 entry, "Tuple destructuring in function parameters", with
  acceptance criteria for names, wildcards, nested patterns, one-tuples,
  annotated and `Any` parameters, immutability, duplicate/builtin checks,
  `main` rejection, per-name `L0004`, recursion, and the native `E0401`
  boundary; evidence is §5 and the commit hash after publication.
- `PROJECT_STATUS.md`: update the verified baseline from 939 to 948 tests
  (461 library unit + 15 CLI unit + 56 AI integration + 190 e2e + 226 native),
  add parameter destructuring to the native support summary, and remove tuple
  parameter destructuring from the remaining-gaps list while keeping tuple
  reclamation, mutation, iteration, spread, and named fields.
- `AGENTS.md`: update the baseline test counts and the native support/rejection
  bullets the same way.
- `ROADMAP.md` / `TASK_QUEUE.md`: mark tuple parameter destructuring complete
  and leave tuple reclamation as the remaining tuple item.

## 8. Platform and performance

- The change uses the existing C11 backend and libc-only runtime. It adds no
  platform-specific API and was built and tested on Linux only, so Windows and
  macOS verification is not claimed.
- No performance claim is made. A destructured parameter adds one field read
  per bound name at function entry and no per-call allocation; a plain-name
  parameter keeps the original code path and generated C. No benchmark was run
  because this is a feature-coverage change, not an optimization.

## 9. Remaining work

- Tuple reclamation, mutation, iteration, spread, and named fields are not
  implemented.
- Dynamic (`Any`) tuple parameters remain interpreter-only.
- Named `Unit` globals remain rejected; a `Unit` tuple element in a parameter
  is supported like other tuple elements, including a readable `Unit` name.
