# Integration proposal: half-open list and string slicing

Date: 2026-11-28
Owner: Agent 01 (core language, compiler, and runtime)
Task: T-136
Status: implemented in core-owned files; the final gate evidence is recorded in
§5. Protected status files are untouched and need the edits in §7.

## 1. What changed

Vantyx could index a list or a string and search a string with `index_of`, but
there was no way to take a sublist or substring without a manual loop. Vantyx
now has one overloaded builtin:

- `slice(list: List[T], start: Int, end: Int) -> List[T]`
- `slice(text: Str, start: Int, end: Int) -> Str`

This is a pure standard-library addition. It adds no syntax, dependency, or
error code. The interpreter remains the oracle and the native backend
implements identical behavior.

## 2. Semantics

### 2.1 Range

- `slice` returns the half-open range `start .. end-1`.
- The valid range is `0 <= start <= end <= len(target)`; `start == end` is an
  empty result.
- An invalid range raises `R0003` with
  `slice range A..B is out of bounds for a list of length N` or
  `... for a string of length N`. The target kind and length are included.
- List lengths count elements; string lengths count Unicode scalar values, so
  a multi-byte character is never split.

### 2.2 List results

- The result is a new list; the source is unchanged.
- Elements are shallow-copied, so nested lists, maps, structs, and enums stay
  shared exactly as through any other list copy.
- The new list inherits the source's element contract, so later writes through
  the slice are checked like writes through the source.
- `slice([], 0, 0)` has no value argument to infer from, so it remains
  `List[Any]` and is rejected by the native backend with `E0401`; annotate the
  source list to slice it natively.

### 2.3 String results

- The result is a fresh string containing the selected scalar values.
- An empty range yields `""`.
- Bounds count scalar values, matching `len(Str)`, `s[i]`, and `index_of`.

### 2.4 Shared rules

- Arguments are evaluated exactly once, left to right: target, start, end.
- A statically non-list/non-`Str` target or non-`Int` bound is checker error
  `E0301` with the argument role; wrong arity is `E0302`.
- A dynamically typed `Any` target or bound is accepted by the checker; the
  interpreter dispatches on the runtime value and raises `R0005` for a wrong
  type. The native backend rejects `Any` targets and bounds with `E0401` and a
  concrete help message.
- Both results are fresh allocations. The source is never mutated, so slicing
  is not visible through aliases of the source.

## 3. Implementation

| File | Change |
| --- | --- |
| `src/checker.rs` | Adds `slice` to `BUILTINS`; adds the three-argument rule returning `List[T]` for a list target, `Str` for a string target, and `Any` for an `Any` target; role-specific `E0301` messages. |
| `src/ir.rs` | Lowers `slice` only for `IrType::List` or `IrType::Str` with `IrType::Int` bounds; otherwise `E0401` names the offending argument and suggests an annotation or `vantyx run`. |
| `src/interp.rs` | Checks arity and runtime types, validates the range, returns `Value::list_typed` with the source contract or a new `Str` from the scalar range. |
| `src/codegen_c.rs` | Emits `vantyx_list_slice` or `vantyx_text_slice`; the list helper reuses the checked reserve path and `memcpy`s the range, and the string helper maps scalar bounds to byte offsets and allocates a new string. |
| `docs/language_specification.md` | Adds both signatures to the builtin table, the range and result prose, and `slice` to the native supported list. |
| `docs/type_system.md` | Records that a list slice inherits the source element contract. |
| `docs/security.md` | Adds `slice` bounds checks and the pre-allocation validation note. |
| `docs/memory_model.md` | Records that slicing returns a fresh string or list buffer and leaves the source untouched. |
| `docs/decisions/ADR-0009-native-collections.md` | Appends a T-136 update for the two native helpers. |
| `docs/decisions/ADR-0057-container-element-contracts.md` | Records contract inheritance for slices. |
| `tools/differential_fuzz.py` | Adds bounded list and string `slice` calls to the collection program shape. |

`src/ownership.rs` needs no change: every builtin is conservatively classified
as `MayEscape`, and slicing allocates a fresh value that is intentionally
leaked in v0.1 like every other native allocation.

## 4. Tests

- `tests/e2e.rs::slice_list_and_string_boundaries` — full, middle, empty, and
  end ranges; aliasing of the source after a later mutation; nested-list
  shallow copies; Unicode scalar bounds; `len` of a slice; empty string.
- `tests/e2e.rs::slice_rejects_static_errors` — non-list/non-`Str` target,
  non-`Int` start and end, and wrong arity.
- `tests/e2e.rs::slice_dynamic_values_work_or_fail_at_runtime` — dynamic list
  and string targets through `Any`, plus `R0005` for a wrong-typed start, end,
  and target.
- `tests/e2e.rs::slice_out_of_range_reports_the_range` — start past the end,
  end past the length, reversed bounds, negative start, and both string cases
  with the exact `R0003` message.
- `tests/native.rs::slice_list_and_string_matches` — the boundary program in
  both engines, compared byte-for-byte.
- `tests/native.rs::slice_evaluation_order_matches` — side-effecting target,
  start, and end expressions prove left-to-right evaluation in both engines.
- `tests/native.rs::slice_out_of_range_headlines_match` — list and string
  range errors have identical first lines.
- `tests/native.rs::dynamic_slice_is_rejected_with_e0401` — `Any` list, `Any`
  string, and untyped empty-list targets are rejected at the native boundary.
- `tools/differential_fuzz.py` — the collection shape slices the list at a
  bounded range and slices the text at `0..len` and `1..len`.

## 5. Verification

Executed on 2026-11-28 in `/tmp/opencode/vantyx-core-trim` on
`vantyx-core-agent` with `CARGO_INCREMENTAL=0`:

| Command | Result |
| --- | --- |
| `cargo fmt --check --all` | clean |
| `cargo clippy --all-targets -- -D warnings` | clean |
| `cargo build` | success |
| `cargo build --release` | success |
| `cargo test` | 878 passed: 460 library unit + 15 CLI unit + 56 AI integration + 164 e2e + 183 native |
| `python3 tools/test_differential_fuzz.py` | OK |
| `python3 tools/differential_fuzz.py --iterations 100 --seed 1` | 100/100 cases agree, 0 rejected by both engines |
| `for f in examples/*.vtx; do ./target/debug/vantyx run "$f"; done` | all five examples ran |
| `python3 tools/check_links.py` | every relative link resolves |
| `VANTYX_CC=gcc cargo test --test native` | 183 passed |
| Sanitized focused native (`ASAN_OPTIONS=detect_leaks=0:abort_on_error=1`, `UBSAN_OPTIONS=halt_on_error=1:print_stacktrace=1`, `VANTYX_CC=tools/clang-sanitize.sh`) | `slice_` 4 passed, `dynamic_slice` 1 passed |

Focused runs before the gate also passed: the four e2e tests, the four native
tests, clippy, the fuzzer self-tests, and a 20-iteration seed-1 fuzz run
(20/20 agree).

## 6. Compatibility and security

- `slice` becomes a reserved builtin name, like every other builtin. A source
  file that previously declared a function or binding named `slice` is now
  rejected with `E0202`; rename it. No program that did not use that name
  changes meaning.
- Slicing is read-only with respect to its target. It adds no filesystem,
  network, environment, or process access.
- Bounds are validated before any allocation or copy, so a bad range cannot
  read past the source buffer. The list helper copies exactly `end - start`
  elements after reserving that many slots; the string helper maps scalar
  bounds to byte offsets, with `end == len` mapped to the terminator.
- The string helper never splits a UTF-8 sequence because both bounds are
  scalar offsets derived from the same scan.
- The list result keeps the source element descriptor/contract. Slicing cannot
  introduce a wrong-typed element, so no runtime contract check is needed.
- Slicing is O(end - start) in time and allocation. It does not shrink or
  mutate the source, and the result is not reclaimed in v0.1.
- No unsafe Rust and no new C allocation ownership rule.

## 7. Shared-file edits (integration coordinator only)

Apply these after the T-128 tuple edits, the T-129 trim edits, the T-132
repeat edits, the T-133 lines edits, the T-134 `index_of` edits, and the T-135
positional-mutation edits. All counts assume that state: 870 tests before this
change.

### 7.1 `TASKS.md`

Append after the T-135 section:

```markdown
### T-136 — Half-open list and string slicing
- Priority: P2 (standard library: collections and text)
- Status: VERIFIED locally on 2026-11-28; commit pending; CI pending
- Description: `slice` returns a sublist or substring for a half-open range
  without a manual loop, sharing one checked range rule for lists and strings.
- Acceptance: `slice(List[T], Int, Int) -> List[T]` and
  `slice(Str, Int, Int) -> Str` accept `0 <= start <= end <= len`, count
  Unicode scalar values for strings, evaluate arguments once left to right,
  leave the source unchanged, preserve the list element contract, and raise
  `R0003` with the range and target length on an invalid range. The native
  backend implements both overloads and rejects `Any` targets or bounds with
  `E0401`. Both engines agree.
- Dependencies: ADR-0009 (amended), ADR-0057 (amended).
- Implementation: `src/checker.rs` adds the overloaded rule; `src/ir.rs`
  requires a static list or string and `Int` bounds; `src/interp.rs` validates
  the range and builds a new typed list or string; `src/codegen_c.rs` adds
  `vantyx_list_slice` and `vantyx_text_slice`; the specification, type-system
  notes, security notes, memory-model notes, and ADRs record the semantics.
- Tests: four e2e tests (boundaries, static types/arity, dynamic values,
  out-of-range), four native tests (boundaries, evaluation order, error
  headlines, three `E0401` rejections), and bounded `slice` coverage in the
  differential fuzz collection shape.
- Verification: PENDING_GATE_TASKS
- Scope limits: No step, negative, or open-ended ranges, no in-place slicing,
  no string views, and no reclamation of the new buffer in v0.1.
```

### 7.2 `PROJECT_STATUS.md`

(a) Line 3 (`Updated: ...`) — after the T-135 clause, insert:

```text
T-136 adds half-open `slice` for lists and strings with Unicode scalar bounds,
fresh results, inherited list contracts, `R0003` range checks, and `E0401`
native boundaries; the full 878-test gate passed: 460 library unit + 15 CLI
unit + 56 AI integration + 164 e2e + 183 native, GCC native 183, sanitized
native 183, 9 fuzzer self-tests, 100/100 differential fuzz on seed 1, all five
examples, and the link checker;
```

(b) Builtin inventory, line beginning `- Builtins: ...`: add `slice` after
`remove_at`.

(c) Interpreter list bullet: after the T-135 sentence, add:

```text
`slice` returns a new list for a half-open range, preserves the element
contract, and never mutates the source (T-136)
```

(d) Interpreter text bullet: after `index_of`, add:

```text
`slice` returns a substring by Unicode scalar range (T-136)
```

(e) Native list bullet: add `slice` after positional insert/removal.

(f) Native supported-builtin inventory: add `slice` after `remove_at`.

(g) Last verification paragraph beginning `` `cargo build`, `cargo build
--release` ``: prepend the T-136 sentence from (a), and update its counts from
`870` to `878`, e2e `160` to `164`, and native `179` to `183`. Keep the T-128,
T-129, T-132, T-133, T-134, and T-135 clauses and the rest of the historical
evidence unchanged.

(h) Test table:

- `cargo test` row: `870` → `878`; e2e `160` → `164`; native `179` → `183`;
  append `T-136 added four e2e and four differential native tests for
  half-open list and string slicing`.
- `VANTYX_CC=gcc cargo test --test native` row: `179` → `183`.
- Native ASan/UBSan row: `179` → `183`.

(i) List interpreter/native comparison row: after positional insertion and
removal, insert `half-open list and string slicing with Unicode bounds`.

### 7.3 `docs/PROJECT_BASELINE.md`

(a) The `| Tests |` row: update the leading counts from
`460 library unit + 15 CLI unit + 56 AI integration + 160 end-to-end + 179
native = **870 passing**` to `460 library unit + 15 CLI unit + 56 AI
integration + 164 end-to-end + 183 native = **878 passing**`, and prepend the
T-136 evidence clause after the date. Apply the T-128 through T-135 clauses
first if they are not yet present.

(b) The `| Interpreter |` row: after the T-135 positional insertion/removal
clause, insert `, half-open list and string slicing with Unicode scalar bounds
(T-136)`.

(c) Add a short T-136 sentence to the session summary: half-open list and
string slicing with checked ranges, inherited list contracts, and differential
tests.

### 7.4 `AGENTS.md`

(a) Baseline count line: `870 passed (460 library unit + 15 CLI unit + 56 AI
integration + 160 e2e + 179 native)` → `878 passed (460 library unit + 15 CLI
unit + 56 AI integration + 164 e2e + 183 native)`, including the T-128 tuple,
T-129 trim, T-132 repeat, T-133 lines, T-134 search, T-135 positional list,
and T-136 slicing tests.

(b) Native support paragraph, list builtins phrase: state that half-open list
and string slicing is supported.

(c) Known gaps collection sentence: note that `slice` is half-open only, does
not accept negative or open-ended bounds, allocates a fresh result, and does
not reclaim it in v0.1.

### 7.5 `README.md` (optional)

The README does not enumerate `slice`; no edit is required. If the standard
library list is expanded later, include it with the list and text builtins.
