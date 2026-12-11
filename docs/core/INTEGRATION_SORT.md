# Integration proposal: in-place stable list sorting

Date: 2026-11-28
Owner: Agent 01 (core language, compiler, and runtime)
Task: T-141
Status: implemented in core-owned files; the final gate evidence is recorded in
§5. Protected status files are untouched and need the edits in §7.

## 1. What changed

Sorting a list required `xs = sorted(xs)`, which allocated a second list and
could not mutate a list reached through an alias without rebinding it. Vantyx
now has:

- `sort(list: List[T]) -> Unit`

This is a pure standard-library addition. It adds no syntax, dependency, or
error code. The interpreter remains the oracle and the native backend
implements identical behavior.

## 2. Semantics

- `sort` orders the list's elements in place and returns `Unit`.
- It accepts the same homogeneous scalar element types as `sorted`: `Int`,
  `Float`, `Str`, or `Bool`.
- Ordering is stable and uses the same rules as `sorted`: equal values keep
  their input order, `-0.0` and `0.0` compare equal, and every `NaN` sorts
  after every non-`NaN` (ADR-0050).
- The argument is evaluated exactly once. Mutations are visible through every
  alias, and the list keeps its element contract and allocation.
- The interpreter validates every element's runtime type before sorting, so a
  failed call raises `R0005` naming `sort` and leaves the list unchanged.
- A statically non-list argument or a list of non-scalar elements is checker
  error `E0301`; wrong arity is `E0302`. A dynamically typed `Any` target is
  accepted by the checker; the interpreter dispatches on the runtime value.
  The native backend rejects `Any` and `List[Any]` with `E0401` and a concrete
  help message.
- `sort` has no value argument to infer from, so `sort([])` remains
  `List[Any]` and is rejected statically; annotate the list to sort it.

## 3. Implementation

| File | Change |
| --- | --- |
| `src/checker.rs` | Adds `sort` to `BUILTINS` and the one-argument scalar-list rule; returns `Unit`. |
| `src/ir.rs` | Lowers `sort` only for a statically typed scalar list; other types are `E0401`. |
| `src/interp.rs` | Validates every element, then sorts the list's items in place and returns `Unit`. |
| `src/codegen_c.rs` | Adds `vantyx_list_sort` plus four typed wrappers; sorts the list's own buffer with a temporary merge buffer. |
| `docs/language_specification.md` | Adds the signature, prose, and `sort` to the native supported list. |
| `docs/security.md` | Records pre-sort validation, the temporary buffer, and its release. |
| `docs/decisions/ADR-0050-deterministic-scalar-list-sorting.md` | Appends a T-141 update for the in-place variant. |
| `tools/differential_fuzz.py` | Sorts and prints a fresh random integer list in the collection shape. |

`src/ownership.rs` needs no change: every builtin is conservatively classified
as `MayEscape`, and `sort` returns `Unit`.

## 4. Tests

- `tests/e2e.rs::sort_orders_scalar_lists_in_place` — integers through an
  alias, strings, booleans, floats with `-0.0`, `0.0`, and two `NaN`s, an
  equal-zero stable pair, empty and singleton lists, and the `Unit` result.
- `tests/e2e.rs::sort_rejects_non_scalar_lists_and_wrong_arity` — non-list
  argument, wrong arity, nested lists, and struct elements.
- `tests/e2e.rs::sort_dynamic_values_work_or_fail_at_runtime` — a dynamic list
  alias sorts, a non-list `Any` target raises `R0005` naming `sort`, and a
  mixed runtime list raises `R0005` with the homogeneity message.
- `tests/native.rs::sort_matches` — the boundary program in both engines,
  compared byte-for-byte.
- `tests/native.rs::sort_evaluation_order_matches` — a side-effecting list
  expression proves single evaluation and alias visibility.
- `tests/native.rs::any_sort_is_rejected_with_e0401` — an `Any` binding and an
  `Any` function parameter are rejected at the native boundary.
- `tools/differential_fuzz.py` — the collection shape sorts and prints a fresh
  random integer list.

## 5. Verification

Executed on 2026-11-28 in `/tmp/opencode/vantyx-core-trim` on
`vantyx-core-agent` with `CARGO_INCREMENTAL=0`:

| Command | Result |
| --- | --- |
| `cargo fmt --check --all` | clean |
| `cargo clippy --all-targets -- -D warnings` | clean |
| `cargo build` | success |
| `cargo build --release` | success |
| `cargo test` | 912 passed: 460 library unit + 15 CLI unit + 56 AI integration + 179 e2e + 202 native |
| `python3 tools/test_differential_fuzz.py` | OK |
| `python3 tools/differential_fuzz.py --iterations 100 --seed 1` | 100/100 cases agree, 0 rejected by both engines |
| `for f in examples/*.vtx; do ./target/debug/vantyx run "$f"; done` | all five examples ran |
| `python3 tools/check_links.py` | every relative link resolves |
| `VANTYX_CC=gcc cargo test --test native` | 202 passed |
| Sanitized focused native (`ASAN_OPTIONS=detect_leaks=0:abort_on_error=1`, `UBSAN_OPTIONS=halt_on_error=1:print_stacktrace=1`, `VANTYX_CC=tools/clang-sanitize.sh`) | `sort_` 3 passed, `any_sort` 1 passed |

Focused runs before the gate also passed: the three `sort` e2e tests, the three
native tests, clippy, the fuzzer self-tests, a 20-iteration seed-1 fuzz run
(20/20 agree), and a 10-iteration seed-7 run (10/10 agree). The first focused
run exposed two test expectations, not implementation defects: `print(Unit)`
renders `()` and `List[Any]` is rejected statically, so the runtime mixed-list
case goes through an `Any` binding.

## 6. Compatibility and security

- `sort` becomes a reserved builtin name, like every other builtin. A source
  file that previously declared a function or binding named `sort` is now
  rejected with `E0202`; rename it. No program that did not use that name
  changes meaning.
- `sort` is an in-memory collection mutation. It adds no filesystem, network,
  environment, or process access.
- Every element is validated before any move, so a failed call leaves the list
  unchanged.
- The native helper uses the list's own `elem_size` and the selected
  comparator; it cannot read or write outside the item buffer.
- The temporary merge buffer is `len * elem_size`, checked by
  `vantyx_alloc_array`, and freed before returning. The list buffer keeps its
  allocation, consistent with v0.1's intentional leaks.
- Sorting is O(n log n) time and O(n) temporary space; it allocates no result
  list.
- No unsafe Rust.

## 7. Shared-file edits (integration coordinator only)

Apply these after the T-128 through T-140 edits. All counts assume that state:
906 tests before this change.

### 7.1 `TASKS.md`

Append after the T-140 section:

```markdown
### T-141 — In-place stable list sorting
- Priority: P2 (standard library: collections)
- Status: VERIFIED locally on 2026-11-28; commit pending; CI pending
- Description: sorting in place required `xs = sorted(xs)`, which allocated a
  second list and could not mutate through an alias without rebinding.
  `sort` orders a scalar list in place.
- Acceptance: `sort(List[T]) -> Unit` accepts `Int`, `Float`, `Str`, or `Bool`
  elements, uses the same stable ordering as `sorted` (including `-0.0`/`0.0`
  and `NaN`), evaluates the argument once, mutates through every alias,
  validates elements before moving any (`R0005`), and rejects `Any`/`List[Any]`
  natively with `E0401`. Both engines agree.
- Dependencies: ADR-0050 (amended).
- Implementation: `src/checker.rs` adds the builtin and scalar-list rule;
  `src/ir.rs` requires a statically typed scalar list; `src/interp.rs` sorts
  the list's items after validation; `src/codegen_c.rs` adds
  `vantyx_list_sort` and four typed wrappers over the existing stable merge
  sort; the specification, security notes, and ADR record the semantics.
- Tests: three e2e tests (in-place/alias/float boundaries, static types/arity,
  dynamic values and runtime errors), three native tests (boundaries,
  evaluation order, `Any` `E0401`), and sort coverage in the differential fuzz
  collection shape.
- Verification: PENDING_GATE_TASKS
- Scope limits: No comparator, key extraction, descending order, in-place
  structural sorting, or buffer reclamation; the temporary merge buffer is
  released but the list buffer is not.
```

### 7.2 `PROJECT_STATUS.md`

(a) Line 3 (`Updated: ...`) — after the T-140 clause, insert:

```text
T-141 adds `sort(List[T])`, an in-place stable scalar sort with the same
ordering as `sorted`; the full 912-test gate passed: 460 library unit + 15 CLI
unit + 56 AI integration + 179 e2e + 202 native, GCC native 202, sanitized
focused native tests, 9 fuzzer self-tests, 100/100 differential fuzz on seed 1,
all five examples, and the link checker;
```

(b) Builtin inventory, line beginning `- Builtins: ...`: add `sort` after
`sorted`.

(c) Interpreter list bullet: after the T-140 sentence, add:

```text
`sort(list)` orders a homogeneous scalar list in place with the stable
`sorted` ordering (T-141)
```

(d) Native list bullet: add in-place stable scalar sorting after checked map
lookup.

(e) Native supported-builtin inventory: add `sort` after `sorted`.

(f) Last verification paragraph beginning `` `cargo build`, `cargo build
--release` ``: prepend the T-141 sentence from (a), and update its counts from
`906` to `912`, e2e `176` to `179`, and native `199` to `202`. Keep the T-128
through T-140 clauses and the rest of the historical evidence unchanged.

(g) Test table:

- `cargo test` row: `906` → `912`; e2e `176` → `179`; native `199` → `202`;
  append `T-141 added three e2e and three differential native tests for
  in-place scalar sorting`.
- `VANTYX_CC=gcc cargo test --test native` row: `199` → `202`.
- Native ASan/UBSan row: `199` → `202`.

(h) List interpreter/native comparison row: after checked in-place list swap,
insert `in-place stable scalar sorting`.

### 7.3 `docs/PROJECT_BASELINE.md`

(a) The `| Tests |` row: update the leading counts from
`460 library unit + 15 CLI unit + 56 AI integration + 176 end-to-end + 199
native = **906 passing**` to `460 library unit + 15 CLI unit + 56 AI
integration + 179 end-to-end + 202 native = **912 passing**`, and prepend the
T-141 evidence clause after the date. Apply the T-128 through T-140 clauses
first if they are not yet present.

(b) The `| Interpreter |` row: after the T-140 map-lookup clause, insert
`, in-place stable scalar sorting (T-141)`.

(c) Add a short T-141 sentence to the session summary: in-place stable scalar
sorting with pre-sort validation, a released temporary merge buffer, and
differential tests.

### 7.4 `AGENTS.md`

(a) Baseline count line: `906 passed (460 library unit + 15 CLI unit + 56 AI
integration + 176 e2e + 199 native)` → `912 passed (460 library unit + 15 CLI
unit + 56 AI integration + 179 e2e + 202 native)`, including the T-128 tuple,
T-129 trim, T-132 repeat, T-133 lines, T-134 search, T-135 positional list,
T-136 slicing, T-137 append, T-138 list search, T-139 swap, T-140 map lookup,
and T-141 in-place sort tests.

(b) Native support paragraph, list builtins phrase: state that in-place stable
scalar sorting is supported.

(c) Known gaps collection sentence: note that `sort` takes one list, is
restricted to homogeneous scalar elements, validates before moving, uses a
released temporary merge buffer, and does not reclaim the list buffer in v0.1.

### 7.5 `README.md` (optional)

The README does not enumerate `sort`; no edit is required. If the standard
library list is expanded later, include it with the collection builtins.
