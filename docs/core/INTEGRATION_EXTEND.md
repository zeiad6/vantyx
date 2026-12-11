# Integration proposal: bulk list append with `extend`

Date: 2026-11-28
Owner: Agent 01 (core language, compiler, and runtime)
Task: T-137
Status: implemented in core-owned files; the final gate evidence is recorded in
§5. Protected status files are untouched and need the edits in §7.

## 1. What changed

Appending another list required a `for` loop and one `push` per element. Vantyx
now has:

- `extend(list: List[T], values: List[T]) -> Unit`

This is a pure standard-library addition. It adds no syntax, dependency, or
error code. The interpreter remains the oracle and the native backend
implements identical behavior.

## 2. Semantics

- `extend` appends every element of `values` in order; the source list is
  unchanged.
- The source is snapshotted at call time, so `extend(xs, xs)` doubles the list
  instead of looping.
- Mutations are visible through every alias of the destination.
- Both arguments are evaluated exactly once, left to right.
- The destination buffer grows through the same checked allocation path as
  `push`; no new error code is introduced.
- `extend([], values)` adopts the element type of `values`, and
  `extend(list, [])` lets the empty literal adopt the destination element type,
  mirroring `push`'s empty-list rule. A bare `extend([], [])` remains
  `List[Any]` and is rejected natively.
- The interpreter validates every source value against the destination's
  element contract before mutating. A wrong-typed value through an `Any` alias
  raises `R0005` with `extend` named in the message and leaves the destination
  unchanged. The contract is not strengthened by the check.
- A statically non-list argument or mismatched element type is checker error
  `E0301` with the argument role; wrong arity is `E0302`. A dynamically typed
  `Any` argument is accepted by the checker; the interpreter dispatches on the
  runtime value and raises `R0005` for a non-list argument. The native backend
  rejects `Any` arguments and untyped empty-list literals with `E0401` and a
  concrete help message.

## 3. Implementation

| File | Change |
| --- | --- |
| `src/checker.rs` | Adds `extend` to `BUILTINS`; adds the two-argument rule with empty-list inference in both directions, list-target/list-source checks, and the element-type check. |
| `src/ir.rs` | Lowers `extend` only for two `List` arguments with the same element type; otherwise `E0401` names the offending argument and suggests an annotation or `vantyx run`. |
| `src/interp.rs` | Snapshots the source values, validates each against the destination contract, then appends; type errors name the argument role. |
| `src/codegen_c.rs` | Emits `vantyx_list_extend_raw`, which captures the source length, checks the length sum for overflow, reserves through the checked path, and `memcpy`s the snapshotted range. |
| `docs/language_specification.md` | Adds the signature, the empty-literal inference clause, the append prose, and `extend` to the native supported list. |
| `docs/type_system.md` | Adds `extend` to the empty-literal inference and contract-checked mutation lists. |
| `docs/security.md` | Records atomic validation, the checked reserve path, and the non-overlapping self-extension copy. |
| `docs/decisions/ADR-0009-native-collections.md` | Appends a T-137 update for the native helper and alias behavior. |
| `docs/decisions/ADR-0057-container-element-contracts.md` | Records that `extend` validates before mutating without strengthening the contract. |
| `tools/differential_fuzz.py` | Adds `extend` with a fresh list and self-extension to the collection program shape. |

`src/ownership.rs` needs no change: every builtin is conservatively classified
as `MayEscape`, and `extend` returns `Unit`.

## 4. Tests

- `tests/e2e.rs::extend_appends_in_order_and_aliases` — empty destination,
  multiple appends, empty source, self-extension, alias visibility, string
  elements, nested lists, and a nested-list alias.
- `tests/e2e.rs::extend_rejects_static_errors` — non-list target, non-list
  source, mismatched element types through a variable, and wrong arity.
- `tests/e2e.rs::extend_dynamic_values_work_or_fail_at_runtime` — dynamic
  `Any` destination and source successes, a wrong-typed element (`R0005`), a
  non-list source (`R0005`), and a non-list destination (`R0005`).
- `tests/native.rs::extend_appends_in_order_matches` — the boundary program in
  both engines, compared byte-for-byte.
- `tests/native.rs::extend_evaluation_order_matches` — side-effecting target
  and source expressions prove left-to-right evaluation.
- `tests/native.rs::extend_empty_literal_inference_matches` — `extend(xs, [])`,
  `extend([], values)`, and a discarded `extend([], values)` compile and agree
  natively.
- `tests/native.rs::dynamic_extend_is_rejected_with_e0401` — `Any` target,
  `Any` source, and bare empty-literal arguments are rejected at the native
  boundary.
- `tools/differential_fuzz.py` — the collection shape extends the list with a
  fresh list and then with itself.

## 5. Verification

Executed on 2026-11-28 in `/tmp/opencode/vantyx-core-trim` on
`vantyx-core-agent` with `CARGO_INCREMENTAL=0`:

| Command | Result |
| --- | --- |
| `cargo fmt --check --all` | clean |
| `cargo clippy --all-targets -- -D warnings` | clean |
| `cargo build` | success |
| `cargo build --release` | success |
| `cargo test` | 885 passed: 460 library unit + 15 CLI unit + 56 AI integration + 167 e2e + 187 native |
| `python3 tools/test_differential_fuzz.py` | OK |
| `python3 tools/differential_fuzz.py --iterations 100 --seed 1` | 100/100 cases agree, 0 rejected by both engines |
| `for f in examples/*.vtx; do ./target/debug/vantyx run "$f"; done` | all five examples ran |
| `python3 tools/check_links.py` | every relative link resolves |
| `VANTYX_CC=gcc cargo test --test native` | 187 passed |
| Sanitized focused native (`ASAN_OPTIONS=detect_leaks=0:abort_on_error=1`, `UBSAN_OPTIONS=halt_on_error=1:print_stacktrace=1`, `VANTYX_CC=tools/clang-sanitize.sh`) | `extend_` 4 passed, `dynamic_extend` 1 passed |

Focused runs before the gate also passed: the three e2e tests, the four native
tests, clippy, the fuzzer self-tests, a 20-iteration seed-1 fuzz run (20/20
agree), and a 10-iteration seed-7 run (10/10 agree).

## 6. Compatibility and security

- `extend` becomes a reserved builtin name, like every other builtin. A source
  file that previously declared a function or binding named `extend` is now
  rejected with `E0202`; rename it. No program that did not use that name
  changes meaning.
- `extend` is an in-memory collection mutation. It adds no filesystem,
  network, environment, or process access.
- The interpreter validates the complete source range before mutating, so a
  contract failure cannot leave a partially extended destination.
- Native self-extension is alias-safe: the source length is captured first, the
  reserve may reallocate the shared buffer, and the two copied ranges are
  adjacent and non-overlapping.
- The length sum is checked against `INT64_MAX` before the reserve, and the
  reserve keeps the existing capacity-overflow and `SIZE_MAX` checks.
- `extend` is O(source length) in time and allocation; repeated extension is
  amortized O(1) per element. The destination buffer is not reclaimed in v0.1.
- No unsafe Rust and no new C allocation ownership rule.

## 7. Shared-file edits (integration coordinator only)

Apply these after the T-128 through T-136 edits. All counts assume that state:
878 tests before this change.

### 7.1 `TASKS.md`

Append after the T-136 section:

```markdown
### T-137 — Bulk list append
- Priority: P2 (standard library: collections)
- Status: VERIFIED locally on 2026-11-28; commit pending; CI pending
- Description: appending another list required a `for` loop and one `push` per
  element. `extend` appends all elements in order with one checked growth and
  snapshots the source so self-extension is well-defined.
- Acceptance: `extend(List[T], List[T]) -> Unit` appends in order, evaluates
  arguments once left to right, snapshots the source, preserves alias
  visibility, grows through the checked allocation path, validates every source
  value against the destination contract before mutating (`R0005`), infers the
  element type for an empty destination or source literal, and rejects `Any`
  arguments natively with `E0401`. Both engines agree.
- Dependencies: ADR-0009 (amended), ADR-0057 (amended).
- Implementation: `src/checker.rs` adds the builtin and both empty-literal
  inference directions; `src/ir.rs` requires two lists with the same element
  type; `src/interp.rs` snapshots and validates before appending;
  `src/codegen_c.rs` adds `vantyx_list_extend_raw` with an overflow check and a
  non-overlapping snapshotted copy; the specification, type-system notes,
  security notes, and ADRs record the semantics.
- Tests: three e2e tests (append/alias/self-extension, static types/arity,
  dynamic values and contracts), four native tests (boundaries, evaluation
  order, empty-literal inference, three `E0401` rejections), and bounded
  `extend`/self-extension coverage in the differential fuzz collection shape.
- Verification: PENDING_GATE_TASKS
- Scope limits: No append of a single value (use `push`), no insertion at an
  index (use `insert`), no deduplication, no batch contract relaxation, and no
  reclamation of the grown buffer in v0.1.
```

### 7.2 `PROJECT_STATUS.md`

(a) Line 3 (`Updated: ...`) — after the T-136 clause, insert:

```text
T-137 adds `extend(List[T], List[T])`, which snapshots the source, validates
every element against the destination contract before mutating, grows through
the checked allocation path, and supports self-extension and empty-literal
inference; the full 885-test gate passed: 460 library unit + 15 CLI unit +
56 AI integration + 167 e2e + 187 native, GCC native 187, sanitized focused
native tests, 9 fuzzer self-tests, 100/100 differential fuzz on seed 1, all five
examples, and the link checker;
```

(b) Builtin inventory, line beginning `- Builtins: ...`: add `extend` after
`insert`.

(c) Interpreter list bullet: after the T-136 sentence, add:

```text
`extend` appends a whole list, snapshots the source for self-extension, and
validates every element against the destination contract before mutating
(T-137)
```

(d) Native list bullet: add `extend` after positional insert/removal.

(e) Native supported-builtin inventory: add `extend` after `insert`.

(f) Last verification paragraph beginning `` `cargo build`, `cargo build
--release` ``: prepend the T-137 sentence from (a), and update its counts from
`878` to `885`, e2e `164` to `167`, and native `183` to `187`. Keep the T-128
through T-136 clauses and the rest of the historical evidence unchanged.

(g) Test table:

- `cargo test` row: `878` → `885`; e2e `164` → `167`; native `183` → `187`;
  append `T-137 added three e2e and four differential native tests for bulk
  list append`.
- `VANTYX_CC=gcc cargo test --test native` row: `183` → `187`.
- Native ASan/UBSan row: `183` → `187`.

(h) List interpreter/native comparison row: after slicing, insert
`bulk append with self-extension and atomic contract checks`.

### 7.3 `docs/PROJECT_BASELINE.md`

(a) The `| Tests |` row: update the leading counts from
`460 library unit + 15 CLI unit + 56 AI integration + 164 end-to-end + 183
native = **878 passing**` to `460 library unit + 15 CLI unit + 56 AI
integration + 167 end-to-end + 187 native = **885 passing**`, and prepend the
T-137 evidence clause after the date. Apply the T-128 through T-136 clauses
first if they are not yet present.

(b) The `| Interpreter |` row: after the T-136 slicing clause, insert `, bulk
list append with source snapshotting and atomic contract checks (T-137)`.

(c) Add a short T-137 sentence to the session summary: bulk list append with
source snapshotting, atomic contract validation, and differential tests.

### 7.4 `AGENTS.md`

(a) Baseline count line: `878 passed (460 library unit + 15 CLI unit + 56 AI
integration + 164 e2e + 183 native)` → `885 passed (460 library unit + 15 CLI
unit + 56 AI integration + 167 e2e + 187 native)`, including the T-128 tuple,
T-129 trim, T-132 repeat, T-133 lines, T-134 search, T-135 positional list,
T-136 slicing, and T-137 append tests.

(b) Native support paragraph, list builtins phrase: state that bulk list
append is supported.

(c) Known gaps collection sentence: note that `extend` requires another list,
snapshots the source, grows the destination buffer, and does not reclaim it in
v0.1.

### 7.5 `README.md` (optional)

The README does not enumerate `extend`; no edit is required. If the standard
library list is expanded later, include it with the list builtins.
