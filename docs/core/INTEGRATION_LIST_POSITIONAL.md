# Integration proposal: positional list insertion and removal

Date: 2026-11-28
Owner: Agent 01 (core language, compiler, and runtime)
Task: T-135
Status: implemented in core-owned files; the final gate evidence is recorded in
§5. Protected status files are untouched and need the edits in §7.

## 1. What changed

Vantyx lists had `push` and `pop` for the end, list index assignment for
replacement, and `remove` only for maps. Inserting or deleting at an arbitrary
position required rebuilding the list element by element. Vantyx now has:

- `insert(list: List[T], index: Int, value: T) -> Unit`
- `remove_at(list: List[T], index: Int) -> T`

This is a pure standard-library addition. It adds no syntax, dependency, or
error code. The interpreter remains the oracle and the native backend
implements identical behavior.

## 2. Semantics

### 2.1 `insert`

- Inserts `value` immediately before `index`.
- `index == len(list)` appends, so it is equivalent to `push` at the end.
- The valid range is `0 <= index <= len(list)`.
- A negative index, or an index greater than the length, raises `R0003` with
  `index N is out of bounds for a list of length M`, matching list indexing.
- A direct empty list literal as the first argument adopts the element type of
  `value`, as `push` does: `insert([], 0, 1)` is `List[Int]`.
- The interpreter validates `value` against the list's runtime element
  contract before mutating; a wrong-typed value through an `Any` alias raises
  `R0005` with `insert` named in the message.
- The inserted value is visible through every alias of the list.

### 2.2 `remove_at`

- Removes and returns the element at `index`; the remaining elements keep
  their relative order.
- The valid range is `0 <= index < len(list)`.
- A negative index, an index equal to the length, or any index into an empty
  list raises `R0003` with the same bounds wording.
- Removal cannot introduce a wrong-typed element, so no element-contract
  validation is needed.
- The removal is visible through every alias of the list.

### 2.3 Shared rules

- Both builtins require an `Int` index.
- Arguments are evaluated exactly once, left to right: list, index, then value
  for `insert`; list then index for `remove_at`.
- Bounds are checked before `insert` validates the value, so when both are
  invalid the bounds error is reported.
- Neither operation shrinks the list's allocated buffer. Removed elements are
  not reclaimed in v0.1, consistent with native leaks and interpreter
  reference counting.
- A statically non-list first argument, non-`Int` index, or wrong-typed value
  is checker error `E0301` with the argument role; wrong arity is `E0302`; a
  dynamically typed `Any` value of the wrong type raises runtime `R0005`; the
  native backend rejects a non-list or non-`Int` index with `E0401` and a
  concrete help message.

## 3. Implementation

| File | Change |
| --- | --- |
| `src/checker.rs` | Adds `insert` and `remove_at` to `BUILTINS`; adds the three-argument insertion rule with empty-list inference and the two-argument removal rule; role-specific `E0301` messages. |
| `src/ir.rs` | Lowers both only for `IrType::List` with an `IrType::Int` index and an assignable inserted value; otherwise `E0401` names the offending argument and suggests an annotation or `vantyx run`. |
| `src/interp.rs` | Checks arity, list and index types, bounds, and (for `insert`) the element contract; uses `Vec::insert` and `Vec::remove`. |
| `src/codegen_c.rs` | Emits `vantyx_list_insert_raw` and `vantyx_list_remove_at_raw`; insertion reserves through the checked growth path, shifts the tail with `memmove`, and copies a caller-local value; removal copies the element out before compacting. |
| `docs/language_specification.md` | Adds the signatures and rules to the builtin table, the empty-literal inference list, the collection prose, and the native supported list. |
| `docs/type_system.md` | Adds `insert` to the empty-literal inference and contract-checked mutation lists. |
| `docs/security.md` | Adds positional list mutation to the bounds-check note and records the reserve/`memmove` behavior. |
| `docs/decisions/ADR-0009-native-collections.md` | Appends a T-135 update recording representation, bounds, aliasing, and leak behavior. |
| `docs/decisions/ADR-0057-container-element-contracts.md` | Adds `insert` to the list of contract-checked mutations. |
| `tools/differential_fuzz.py` | Adds bounded `insert` and `remove_at` calls to the collection program shape. |

`src/ownership.rs` needs no change: every builtin is conservatively classified
as `MayEscape`, and neither operation returns a fresh owned allocation.
`remove_at` returns an existing element, which is a shallow value like `pop`.

## 4. Tests

- `tests/e2e.rs::list_insert_and_remove_at_boundaries` — empty list, front,
  middle, end append, removal at front/middle/end, string elements, nested
  lists, and alias visibility.
- `tests/e2e.rs::list_insert_and_remove_at_reject_static_errors` — non-list
  arguments, non-`Int` indexes, wrong-typed values, and wrong arity.
- `tests/e2e.rs::list_insert_and_remove_at_dynamic_values_fail_at_runtime` —
  dynamic success through an `Any` alias, a wrong-typed inserted value
  (`R0005`), and a wrong-typed index (`R0005`).
- `tests/e2e.rs::list_insert_and_remove_at_out_of_range` — insert past the
  end, negative insert, removal at the length, and removal from an empty list
  (`R0003` with the exact message).
- `tests/native.rs::list_insert_and_remove_at_boundaries_match` — the same
  boundary program in both engines, compared byte-for-byte.
- `tests/native.rs::list_positional_mutation_evaluation_order_matches` —
  side-effecting index and value expressions prove left-to-right evaluation.
- `tests/native.rs::list_positional_mutation_out_of_range_headlines_match` —
  insert and `remove_at` runtime bounds errors have identical first lines.
- `tests/native.rs::dynamic_insert_is_rejected_with_e0401` and
  `dynamic_remove_at_is_rejected_with_e0401` — `Any` arguments are rejected at
  the native boundary.
- `tools/differential_fuzz.py` — the collection shape inserts at a bounded
  index and removes at a bounded index, then prints the list.

## 5. Verification

Executed on 2026-11-28 in `/tmp/opencode/vantyx-core-trim` on
`vantyx-core-agent` with `CARGO_INCREMENTAL=0`:

| Command | Result |
| --- | --- |
| `cargo fmt --check --all` | clean |
| `cargo clippy --all-targets -- -D warnings` | clean |
| `cargo build` | success |
| `cargo build --release` | success |
| `cargo test` | 870 passed: 460 library unit + 15 CLI unit + 56 AI integration + 160 e2e + 179 native |
| `python3 tools/test_differential_fuzz.py` | OK |
| `python3 tools/differential_fuzz.py --iterations 100 --seed 1` | 100/100 cases agree, 0 rejected by both engines |
| `for f in examples/*.vtx; do ./target/debug/vantyx run "$f"; done` | all five examples ran |
| `python3 tools/check_links.py` | every relative link resolves |
| `VANTYX_CC=gcc cargo test --test native` | 179 passed |
| Sanitized focused native (`ASAN_OPTIONS=detect_leaks=0:abort_on_error=1`, `UBSAN_OPTIONS=halt_on_error=1:print_stacktrace=1`, `VANTYX_CC=tools/clang-sanitize.sh`) | `list_insert_and_remove_at` 1 passed, `list_positional_mutation` 2 passed, `dynamic_insert` 1 passed, `dynamic_remove_at` 1 passed |

Focused runs before the gate also passed: the four e2e tests, the five native
tests, clippy, the fuzzer self-tests, and a 20-iteration seed-1 fuzz run
(20/20 agree).

## 6. Compatibility and security

- `insert` and `remove_at` become reserved builtin names, like every other
  builtin. A source file that previously declared a function or binding named
  `insert` or `remove_at` is now rejected with `E0202`; rename it. No program
  that did not use those names changes meaning.
- Both operations are in-memory collection mutations. They add no filesystem,
  network, environment, or process access.
- Bounds checks happen before any shift or write. `insert` reserves capacity
  through the existing overflow-checked path before shifting, and the inserted
  value is a caller-local copy, so a reallocation cannot leave a dangling
  source pointer.
- `memmove`, not `memcpy`, is used for overlapping tails. The element size and
  shift counts are derived from the checked list header and cannot exceed the
  allocated buffer for a valid list.
- Insertion and removal are O(n) in the tail length. Repeated front insertion
  is quadratic; there is no deque, linked list, or batch insertion API.
- Removed elements are not reclaimed in v0.1. `remove_at` returns the element,
  so the caller still observes it; native storage beyond the new length is
  retained until the leaked buffer is abandoned.
- No unsafe Rust and no new C allocation ownership rule.

## 7. Shared-file edits (integration coordinator only)

Apply these after the T-128 tuple edits, the T-129 trim edits, the T-132
repeat edits, the T-133 lines edits, and the T-134 `index_of` edits. All
counts assume that state: 861 tests before this change.

### 7.1 `TASKS.md`

Append after the T-134 section:

```markdown
### T-135 — Positional list insertion and removal
- Priority: P2 (standard library: collections)
- Status: VERIFIED locally on 2026-11-28; commit pending; CI pending
- Description: `push` and `pop` cover the end of a list, but inserting or
  removing at an arbitrary position required rebuilding the list. `insert` and
  `remove_at` provide checked positional mutation without new syntax.
- Acceptance: `insert(List[T], Int, T) -> Unit` inserts before the index and
  accepts `index == len`; `remove_at(List[T], Int) -> T` removes and returns
  the element; both require `Int` indexes, evaluate arguments once left to
  right, preserve alias visibility and element order, raise `R0003` with the
  list length on an invalid index, `insert` enforces the element contract with
  `R0005`, and the native backend rejects non-list/`Any` arguments with
  `E0401`. Both engines agree.
- Dependencies: ADR-0009 (amended), ADR-0057 (amended).
- Implementation: `src/checker.rs` adds both builtins and their type rules,
  including empty-list element inference for `insert`; `src/ir.rs` requires a
  static list, `Int` index, and assignable inserted value; `src/interp.rs`
  checks bounds and contracts and uses `Vec::insert`/`Vec::remove`;
  `src/codegen_c.rs` adds `vantyx_list_insert_raw` and
  `vantyx_list_remove_at_raw` with checked reserve, `memmove`, and local value
  copies; the specification, security notes, and ADRs record the semantics.
- Tests: four e2e tests (boundaries, static types/arity, dynamic values,
  out-of-range), five native tests (boundaries, evaluation order, error
  headlines, and two `E0401` rejections), and bounded `insert`/`remove_at`
  coverage in the differential fuzz collection shape.
- Verification: PENDING_GATE_TASKS
- Scope limits: No in-place sort, deque, linked list, batch insertion, or
  removal of all matching values. Both operations shift the tail and are O(n);
  removed storage is not reclaimed in v0.1.
```

### 7.2 `PROJECT_STATUS.md`

(a) Line 3 (`Updated: ...`) — after the T-134 clause, insert:

```text
T-135 adds checked positional list mutation with `insert(List[T], Int, T)` and
`remove_at(List[T], Int) -> T`, both preserving order and aliases, with
`R0003` bounds checks, interpreter element contracts, and `E0401` native
boundaries; the full 870-test gate passed: 460 library unit + 15 CLI unit +
56 AI integration + 160 e2e + 179 native, GCC native 179, sanitized native
179, 9 fuzzer self-tests, 100/100 differential fuzz on seed 1, all five
examples, and the link checker;
```

(b) Builtin inventory, line beginning `- Builtins: ...`: add `insert` after
`push` and `remove_at` after `pop`.

(c) Interpreter list bullet: after the `pop` sentence, add:

```text
`insert` inserts before an index and accepts the length as an append;
`remove_at` removes and returns an element at an index; both bounds-check
with `R0003`, preserve order and aliases, and `insert` enforces the element
contract (T-135)
```

(d) Native list bullet: change `push`, `pop`, `sorted`, `reverse` to
`push`, positional insert/removal, `pop`, `sorted`, `reverse`.

(e) Native supported-builtin inventory: add `insert` after `push` and
`remove_at` after `pop`.

(f) Last verification paragraph beginning `` `cargo build`, `cargo build
--release` ``: prepend the T-135 sentence from (a), and update its counts from
`861` to `870`, e2e `156` to `160`, and native `174` to `179`. Keep the
T-128, T-129, T-132, T-133, and T-134 clauses and the rest of the historical
evidence unchanged.

(g) Test table:

- `cargo test` row: `861` → `870`; e2e `156` → `160`; native `174` → `179`;
  append `T-135 added four e2e and five differential native tests for
  positional list insertion and removal`.
- `VANTYX_CC=gcc cargo test --test native` row: `174` → `179`.
- Native ASan/UBSan row: `174` → `179`.

(h) List interpreter/native comparison row: after `pop` and aliasing, insert
`positional insertion and removal with bounds and evaluation-order cases`.

### 7.3 `docs/PROJECT_BASELINE.md`

(a) The `| Tests |` row: update the leading counts from
`460 library unit + 15 CLI unit + 56 AI integration + 156 end-to-end + 174
native = **861 passing**` to `460 library unit + 15 CLI unit + 56 AI
integration + 160 end-to-end + 179 native = **870 passing**`, and prepend the
T-135 evidence clause after the date. Apply the T-128, T-129, T-132, T-133,
and T-134 clauses first if they are not yet present.

(b) The `| Interpreter |` row: after `runtime checks for dynamic `Any` values
(T-103, ADR-0050)` and before `and `reverse` for any element type returning a
new shallow-copied list (T-117)`, insert `, positional list insertion and
removal with `insert` and `remove_at` (T-135)`.

(c) Add a short T-135 sentence to the session summary: checked positional
list insertion and removal with bounds checks, contract validation, and
differential tests.

### 7.4 `AGENTS.md`

(a) Baseline count line: `861 passed (460 library unit + 15 CLI unit + 56 AI
integration + 156 e2e + 174 native)` → `870 passed (460 library unit + 15 CLI
unit + 56 AI integration + 160 e2e + 179 native)`, including the T-128 tuple,
T-129 trim, T-132 repeat, T-133 lines, T-134 search, and T-135 positional list
tests.

(b) Native support paragraph, list builtins phrase: state that positional
list insertion and removal are supported.

(c) Known gaps collection sentence: note that `insert` and `remove_at` shift
the tail in O(n), do not shrink capacity, and do not reclaim removed elements.

### 7.5 `README.md` (optional)

The README does not enumerate `insert` or `remove_at`; no edit is required. If
the standard library list is expanded later, include both with the other list
builtins.
