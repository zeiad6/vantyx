# Integration proposal: checked in-place list swapping

Date: 2026-11-28
Owner: Agent 01 (core language, compiler, and runtime)
Task: T-139
Status: implemented in core-owned files; the final gate evidence is recorded in
§5. Protected status files are untouched and need the edits in §7.

## 1. What changed

Reordering two elements required a temporary variable and two index
assignments, and neither assignment could be expressed without repeating the
list expression. Vantyx now has:

- `swap(list: List[T], first: Int, second: Int) -> Unit`

This is a pure standard-library addition. It adds no syntax, dependency, or
error code. The interpreter remains the oracle and the native backend
implements identical behavior.

## 2. Semantics

- `swap` exchanges the elements at `first` and `second` in place; the list is
  mutated and `Unit` is returned.
- Both indexes must satisfy `0 <= index < len(list)`. They are checked in
  argument order (`first`, then `second`), and an invalid index raises `R0003`
  with that index and the list length. A failed call leaves the list unchanged.
- `first == second` is a no-op.
- All three arguments are evaluated exactly once, left to right.
- Mutations are visible through every alias.
- Swapping only moves elements that were already validated against the list's
  element contract, so it cannot introduce a wrong-typed value and does not
  change the contract.
- A statically non-list target or non-`Int` index is checker error `E0301`
  with the argument role; wrong arity is `E0302`. A dynamically typed `Any`
  target or index is accepted by the checker; the interpreter dispatches on
  the runtime value and raises `R0005` naming the argument role. The native
  backend rejects `Any` targets and indexes with `E0401` and a concrete help
  message.
- `swap` has no value argument to infer from, so `swap([], 0, 0)` remains
  `List[Any]` and is rejected natively; annotate the list to swap it natively.

## 3. Implementation

| File | Change |
| --- | --- |
| `src/checker.rs` | Adds `swap` to `BUILTINS` and the three-argument rule: list target check and `Int` checks for both indexes with roles. |
| `src/ir.rs` | Lowers `swap` only for a statically typed list and two `Int` indexes; other types are `E0401`. |
| `src/interp.rs` | Validates both indexes in order, then calls `Vec::swap`; type errors name the argument role. |
| `src/codegen_c.rs` | Emits `vantyx_list_swap_raw`, which bounds-checks both indexes and exchanges bytes without a temporary allocation. |
| `docs/language_specification.md` | Adds the signature, the swap prose, and `swap` to the native supported list. |
| `docs/security.md` | Records the bounds checks and the allocation-free byte-wise exchange. |
| `docs/decisions/ADR-0009-native-collections.md` | Appends a T-139 update for native lowering and the helper. |
| `docs/decisions/ADR-0057-container-element-contracts.md` | Records that swapping preserves the element contract. |
| `tools/differential_fuzz.py` | Adds two in-range swaps to the collection shape and two out-of-range swaps to the runtime-error shape. |

`src/ownership.rs` needs no change: every builtin is conservatively classified
as `MayEscape`, and `swap` returns `Unit`.

## 4. Tests

- `tests/e2e.rs::swap_reorders_elements_in_place` — first/last swap, equal
  indexes, alias visibility, strings, nested lists, structs, and a one-element
  list.
- `tests/e2e.rs::swap_rejects_static_errors` — non-list target, non-`Int`
  first index, non-`Int` second index, and wrong arity.
- `tests/e2e.rs::swap_dynamic_values_work_or_fail_at_runtime` — dynamic target
  and dynamic indexes, a non-list target (`R0005`), wrong-typed indexes
  (`R0005`), first/second/both out-of-range indexes (`R0003`), and a no-op
  through dynamic arguments.
- `tests/native.rs::swap_matches` — the boundary program in both engines,
  compared byte-for-byte.
- `tests/native.rs::swap_evaluation_order_matches` — side-effecting list and
  index expressions prove left-to-right evaluation.
- `tests/native.rs::swap_out_of_range_headlines_match` — first, second, and
  both out-of-range calls fail with the same `R0003` headline in both engines.
- `tests/native.rs::dynamic_swap_is_rejected_with_e0401` — `Any` target, `Any`
  first index, `Any` second index, and a bare empty-list literal are rejected
  at the native boundary.
- `tools/differential_fuzz.py` — the collection shape swaps the ends and two
  interior elements; the runtime-error shape can select a first-index or
  second-index out-of-range swap.

## 5. Verification

Executed on 2026-11-28 in `/tmp/opencode/vantyx-core-trim` on
`vantyx-core-agent` with `CARGO_INCREMENTAL=0`:

| Command | Result |
| --- | --- |
| `cargo fmt --check --all` | clean |
| `cargo clippy --all-targets -- -D warnings` | clean |
| `cargo build` | success |
| `cargo build --release` | success |
| `cargo test` | 899 passed: 460 library unit + 15 CLI unit + 56 AI integration + 173 e2e + 195 native |
| `python3 tools/test_differential_fuzz.py` | OK |
| `python3 tools/differential_fuzz.py --iterations 100 --seed 1` | 100/100 cases agree, 0 rejected by both engines |
| `for f in examples/*.vtx; do ./target/debug/vantyx run "$f"; done` | all five examples ran |
| `python3 tools/check_links.py` | every relative link resolves |
| `VANTYX_CC=gcc cargo test --test native` | 195 passed |
| Sanitized focused native (`ASAN_OPTIONS=detect_leaks=0:abort_on_error=1`, `UBSAN_OPTIONS=halt_on_error=1:print_stacktrace=1`, `VANTYX_CC=tools/clang-sanitize.sh`) | `swap_` 4 passed, `dynamic_swap` 1 passed |

Focused runs before the gate also passed: the three `swap` e2e tests, the four
native tests, clippy, the fuzzer self-tests, a 20-iteration seed-1 fuzz run
(20/20 agree), and a 10-iteration seed-7 run (10/10 agree).

## 6. Compatibility and security

- `swap` becomes a reserved builtin name, like every other builtin. A source
  file that previously declared a function or binding named `swap` is now
  rejected with `E0202`; rename it. No program that did not use that name
  changes meaning.
- `swap` is an in-memory collection mutation. It adds no filesystem, network,
  environment, or process access.
- Both indexes are validated before any mutation, so a failed call leaves the
  list unchanged.
- The native helper checks `0 <= index < len` before computing element
  addresses, so the byte exchange cannot leave the allocation.
- The byte-wise exchange uses one `char` temporary on the stack, works for any
  element size, and adds no allocation or ownership rule.
- `swap` is O(element size) and does not shrink or grow the buffer. The buffer
  is not reclaimed in v0.1.
- No unsafe Rust.

## 7. Shared-file edits (integration coordinator only)

Apply these after the T-128 through T-138 edits. All counts assume that state:
892 tests before this change.

### 7.1 `TASKS.md`

Append after the T-138 section:

```markdown
### T-139 — In-place list swap
- Priority: P2 (standard library: collections)
- Status: VERIFIED locally on 2026-11-28; commit pending; CI pending
- Description: reordering two list elements required a temporary variable and
  repeated index assignments. `swap` exchanges two checked positions in place
  for any supported element type.
- Acceptance: `swap(List[T], Int, Int) -> Unit` exchanges two in-bounds
  indexes, evaluates arguments once left to right, treats equal indexes as a
  no-op, validates both indexes before mutating (`R0003`), preserves alias
  visibility and the element contract, and rejects `Any`/`List[Any]` arguments
  natively with `E0401`. Both engines agree.
- Dependencies: ADR-0009 (amended), ADR-0057 (amended).
- Implementation: `src/checker.rs` adds the builtin and index roles;
  `src/ir.rs` requires a statically typed list and two Int indexes;
  `src/interp.rs` validates before `Vec::swap`; `src/codegen_c.rs` adds
  `vantyx_list_swap_raw` with bounds checks and an allocation-free byte
  exchange; the specification, security notes, and ADRs record the semantics.
- Tests: three e2e tests (reorder/alias/structs, static types/arity, dynamic
  values and runtime errors), four native tests (boundaries, evaluation order,
  error headlines, four `E0401` rejections), and in-range/out-of-range swap
  coverage in the differential fuzz shapes.
- Verification: PENDING_GATE_TASKS
- Scope limits: No swap by value, no rotate/move primitive, no comparator, and
  no buffer reclamation in v0.1.
```

### 7.2 `PROJECT_STATUS.md`

(a) Line 3 (`Updated: ...`) — after the T-138 clause, insert:

```text
T-139 adds `swap(List[T], Int, Int)`, which checks both indexes before an
allocation-free in-place exchange; the full 899-test gate passed: 460 library
unit + 15 CLI unit + 56 AI integration + 173 e2e + 195 native, GCC native 195,
sanitized focused native tests, 9 fuzzer self-tests, 100/100 differential fuzz
on seed 1, all five examples, and the link checker;
```

(b) Builtin inventory, line beginning `- Builtins: ...`: add `swap` after
`insert`.

(c) Interpreter list bullet: after the T-138 sentence, add:

```text
`swap(list, first, second)` exchanges two checked in-bounds indexes (T-139)
```

(d) Native list bullet: add in-place swap after list search.

(e) Native supported-builtin inventory: add `swap` after `insert`.

(f) Last verification paragraph beginning `` `cargo build`, `cargo build
--release` ``: prepend the T-139 sentence from (a), and update its counts from
`892` to `899`, e2e `170` to `173`, and native `191` to `195`. Keep the T-128
through T-138 clauses and the rest of the historical evidence unchanged.

(g) Test table:

- `cargo test` row: `892` → `899`; e2e `170` → `173`; native `191` → `195`;
  append `T-139 added three e2e and four differential native tests for
  in-place list swap`.
- `VANTYX_CC=gcc cargo test --test native` row: `191` → `195`.
- Native ASan/UBSan row: `191` → `195`.

(h) List interpreter/native comparison row: after structural list search,
insert `checked in-place list swap`.

### 7.3 `docs/PROJECT_BASELINE.md`

(a) The `| Tests |` row: update the leading counts from
`460 library unit + 15 CLI unit + 56 AI integration + 170 end-to-end + 191
native = **892 passing**` to `460 library unit + 15 CLI unit + 56 AI
integration + 173 end-to-end + 195 native = **899 passing**`, and prepend the
T-139 evidence clause after the date. Apply the T-128 through T-138 clauses
first if they are not yet present.

(b) The `| Interpreter |` row: after the T-138 list-search clause, insert `,
checked in-place list swap (T-139)`.

(c) Add a short T-139 sentence to the session summary: in-place list swap with
bounds checks, allocation-free exchange, and differential tests.

### 7.4 `AGENTS.md`

(a) Baseline count line: `892 passed (460 library unit + 15 CLI unit + 56 AI
integration + 170 e2e + 191 native)` → `899 passed (460 library unit + 15 CLI
unit + 56 AI integration + 173 e2e + 195 native)`, including the T-128 tuple,
T-129 trim, T-132 repeat, T-133 lines, T-134 search, T-135 positional list,
T-136 slicing, T-137 append, T-138 list search, and T-139 swap tests.

(b) Native support paragraph, list builtins phrase: state that in-place list
swap is supported.

(c) Known gaps collection sentence: note that `swap` takes two indexes, is
bounds-checked, allocates no temporary buffer, and does not reclaim the list
buffer in v0.1.

### 7.5 `README.md` (optional)

The README does not enumerate `swap`; no edit is required. If the standard
library list is expanded later, include it with the list builtins.
