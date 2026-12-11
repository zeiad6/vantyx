# Integration proposal: list enumeration with `enumerate`

Date: 2026-11-28
Owner: Agent 01 (core language, compiler, and runtime)
Task: T-150
Status: implemented and verified in core-owned files. Protected status files are
untouched and need the edits in §7.

## 1. What changed

Vantyx had tuple types, tuple destructuring, and list builtins, but no builtin
that paired each element with its position. T-150 adds one list builtin in both
engines:

```vantyx
let names = ["a", "b", "c"]
print(enumerate(names))        # [(0, "a"), (1, "b"), (2, "c")]

for (index, name) in enumerate(names):
    print(index, name)         # 0 a / 1 b / 2 c
```

`enumerate(list)` returns a new `List[(Int, T)]` whose tuples hold the
zero-based index and the element. It composes with the existing tuple
destructuring in `for` bindings, local `let`, parameters, and `match`.

## 2. Supported semantics

- `enumerate(list: List[T]) -> List[(Int, T)]` requires exactly one argument.
- Indexes are zero-based `Int` values in list order, so the result has the same
  length as the input.
- The input list is unchanged. Elements are shallow-copied into the new tuples,
  so nested lists, maps, structs, and enums remain shared with the source list
  exactly as through `reverse`, `slice`, or any other list copy.
- The result list's element contract is `(Int, T)`; writing an incompatible
  value through a dynamic alias still fails with `R0005` under the existing
  container contracts (ADR-0057).
- The checker types a statically known non-list argument as `E0301` with
  `` `enumerate` expects a List, found `T` `` and a wrong arity as `E0302`.
- `Any` arguments are accepted by the checker and checked at runtime with
  `R0005`, like other builtins. The native backend rejects any program that
  reaches an `Any` value with `E0401`, so dynamic calls remain
  interpreter-only.
- An untyped empty list literal (`enumerate([])`) is accepted by the
  interpreter as `List[(Int, Any)]` and prints `[]`; the native backend rejects
  the `Any` element type with `E0401`, like every other untyped empty
  collection.
- Arguments are evaluated exactly once before the list check, matching every
  other builtin.

## 3. Remaining boundaries

- There is no iterator protocol, lazy sequence, or generator: `enumerate`
  materializes a new list.
- There is no `enumerate(start=...)`, `zip`, `map`, `filter`, or general
  iterator combinators.
- The result elements are tuples; there are still no named tuple fields,
  tuple spread, tuple mutation, or tuple iteration.
- Native `enumerate` with a dynamically typed (`Any`) argument remains rejected
  with `E0401`.
- The builtin does not deduplicate, sort, or otherwise reorder the input.

## 4. Implementation

| File | Change |
| --- | --- |
| `src/checker.rs` | Adds `enumerate` to `BUILTINS` and types it as `List[T] -> List[(Int, T)]`, with `E0301`/`E0302` diagnostics. |
| `src/interp.rs` | Builds `(index, value)` tuples in list order and returns a new `List` whose element contract is `(Int, elem_ty)`. |
| `src/ir.rs` | Verifies the lowered argument is a `List` and types the result as `List[(Int, T)]`; `Any` is rejected by the existing `E0401` boundary. |
| `src/codegen_c.rs` | Lowers `enumerate` to a new `vantyx_list_enumerate` runtime helper that allocates each synthesized tuple, stores the index in the first field, and copies the source element into the second field at `offsetof(..., vantyx_t1)`. Adds `<stddef.h>` for `offsetof`. |
| `tests/e2e.rs` | Four tests: index pairing across scalars, nested lists, and tuple destructuring; static type/arity errors; dynamic `Any` runtime checks. |
| `tests/native.rs` | Three tests: differential parity across strings, ranges, bools, floats, nested lists, structs, enums, tuples, empty annotated lists, aliasing, and evaluation order; the `Any`/`E0401` boundary; the untyped-empty-list `E0401` boundary. |
| `tools/differential_fuzz.py` | The collections shape now prints `enumerate(xs)` and destructures it in a `for` loop. |
| `docs/language_specification.md` | Documents the builtin, its result type, aliasing rule, and native support. |

### Runtime helper

`vantyx_list_enumerate` allocates the result with pointer-sized elements and
the synthesized tuple descriptor, reserves the input length, then for each
input element allocates one zeroed tuple struct, writes the `int64_t` index into
the first field, `memcpy`s the source element into the second field, and pushes
the tuple pointer. Element sizes and offsets come from the same C types the
list literal and tuple constructor use, so `Bool`, `Int`, `Float`, `Str`,
`List`, `Map`, `Struct`, `Enum`, and nested `Tuple` elements all copy
correctly. The helper is bounded by the existing list capacity checks and
reports allocation growth failures through `vantyx_list_reserve`.

## 5. Verification

Executed on 2026-11-28 in `/home/kali/Downloads/vantyx-core-trim` on
`vantyx-core-agent`:

| Command | Result |
| --- | --- |
| `cargo build` | clean |
| `cargo build --release` | clean |
| `cargo fmt --check --all` | clean |
| `cargo clippy --all-targets -- -D warnings` | clean |
| `cargo test --test e2e enumerate` | 4 passed |
| `cargo test --test native enumerate` | 3 passed |
| `cargo test` | 978 passed (477 library unit + 15 CLI unit + 56 AI integration + 198 e2e + 232 native) |
| `VANTYX_CC=gcc cargo test --test native` | 232 passed |
| Sanitized native suite (`ASAN_OPTIONS=detect_leaks=0:abort_on_error=1`, `UBSAN_OPTIONS=halt_on_error=1`, `VANTYX_CC=tools/clang-sanitize.sh`) | 232 passed |
| All five `examples/*.vtx` interpreter vs native | byte-identical output |
| `python3 tools/test_differential_fuzz.py` | 9 tests passed |
| `python3 tools/differential_fuzz.py --iterations 100 --seed 1` | 100/100 agree |
| `python3 tools/fuzz_smoke.py --binary target/debug/vantyx` | OK (9 depth/limit cases + 400 inputs) |
| `python3 tools/check_links.py` | 136 links in 234 Markdown files resolve |

Manual probes confirmed interpreter/native agreement for strings, ranges,
bools, floats including `-0.0` and `NaN`, nested lists with shared mutation,
structs, enums, tuple elements, annotated empty lists, tuple equality, and
`for (index, value)` destructuring.

## 6. Security and memory

- The helper reads only within the source list's initialized elements and
  writes within a freshly allocated tuple struct sized from the same type.
- Length, element size, and tuple size come from checked Rust-side types; no
  user-controlled size reaches `memcpy` without the list's own bounds checks.
- Indexes are `int64_t` positions produced by the loop counter, so they cannot
  exceed the source length.
- The result list and tuples are intentionally leaked in v0.1, consistent with
  every other native allocation. T-150 adds no reclamation path and claims
  none.
- No new libc surface, file I/O, process invocation, or unsafe Rust was added.
- The interpreter allocates one `Vec` of tuples plus the list wrapper; values
  are cloned shallowly, so no deep copy or cycle traversal occurs.

## 7. Shared-file proposals (not applied)

The protected status files still end at the pre-T-128 baseline. The integration
coordinator should add, after applying the T-128 through T-149 proposals:

- `TASKS.md`: a T-150 entry, "List enumeration with `enumerate`", with
  acceptance criteria for zero-based index pairing, `List[(Int, T)]` typing,
  tuple destructuring in `for` bindings, shallow aliasing, empty annotated
  lists, static `E0301`/`E0302`, dynamic `R0005`, native parity, and the
  `Any`/untyped-empty `E0401` boundaries; evidence is §5 and the commit hash
  after publication.
- `PROJECT_STATUS.md`: update the verified baseline to the count in §5, add
  `enumerate` to the list builtin summary, and keep iterators/generators,
  `zip`/`map`/`filter`, and named tuple fields in the gaps list.
- `AGENTS.md`: update the baseline test counts and the native support bullet
  with `enumerate` under tuple-producing list builtins.
- `ROADMAP.md` / `TASK_QUEUE.md`: record list enumeration as complete under the
  standard-library item; leave lazy iteration and combinators as remaining
  work.

## 8. Platform and performance

- The change uses the existing C11 backend and libc-only runtime. It adds no
  platform-specific API and was built and tested on Linux only, so Windows and
  macOS verification is not claimed.
- No performance claim is made. `enumerate` is a single linear pass that
  allocates one result list and one tuple per element. No benchmark was run
  because this is a feature-coverage change, not an optimization.

## 9. Remaining work

- Lazy iterators, generators, `zip`, `map`, `filter`, and range-style
  combinators are not implemented.
- Dynamic `Any` arguments remain interpreter-only.
- Tuple elements remain immutable and unnamed; there is no tuple spread or
  tuple iteration.
