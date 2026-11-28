# Integration proposal: Unicode whitespace splitting

Date: 2026-11-28
Owner: Agent 01 (core language, compiler, and runtime)
Task: T-142
Status: implemented in core-owned files; the final gate evidence is recorded in
§5. Protected status files are untouched and need the edits in §7.

## 1. What changed

Splitting text into fields required `split(text, " ")` plus manual removal of
empty fields, and `split` alone cannot express runs of mixed Unicode
whitespace. Vantyx now has:

- `split_whitespace(text: Str) -> List[Str]`

This is a pure standard-library addition. It adds no syntax, dependency, or
error code. The interpreter remains the oracle and the native backend
implements identical behavior.

## 2. Semantics

- `split_whitespace` splits on maximal runs of Unicode `White_Space` and omits
  leading, trailing, and repeated whitespace, so it never produces empty
  fields.
- It uses exactly the same explicit `White_Space` table as `trim`,
  `trim_start`, and `trim_end`: U+0009–U+000D, U+0020, U+0085, U+00A0,
  U+1680, U+2000–U+200A, U+2028, U+2029, U+202F, U+205F, and U+3000.
- An empty or all-whitespace input yields `[]`. Zero-width and format
  characters such as U+200B stay inside their field.
- The argument is evaluated exactly once and must be `Str`. A statically known
  non-`Str` argument is `E0301`; wrong arity is `E0302`; a dynamically typed
  `Any` value of the wrong type raises `R0005` naming `split_whitespace`; the
  native backend rejects `Any` and non-`Str` arguments with `E0401`.
- The result is a fresh `List[Str]`; each field is a newly allocated string.
  The input is unchanged.

## 3. Implementation

| File | Change |
| --- | --- |
| `src/checker.rs` | Adds `split_whitespace` to `BUILTINS` and the one-argument `Str -> List[Str]` rule. |
| `src/ir.rs` | Lowers `split_whitespace` only for a `Str` argument; other types are `E0401`. |
| `src/interp.rs` | Dispatches to `str::split_whitespace` after the runtime `Str` check. |
| `src/codegen_c.rs` | Adds `vantyx_text_split_whitespace`, sharing `vantyx_text_is_whitespace` and the UTF-8 decoder. |
| `docs/language_specification.md` | Adds the signature, prose, and native supported list entry. |
| `docs/security.md` | Records the shared whitespace table and allocation behavior. |
| `docs/decisions/ADR-0028-text-builtins.md` | Appends a T-142 amendment. |
| `tools/differential_fuzz.py` | Splits and prints mixed-whitespace text in the string shape. |

`src/ownership.rs` needs no change: every builtin is conservatively classified
as `MayEscape`, and the result is a fresh list.

## 4. Tests

- `tests/e2e.rs::split_whitespace_uses_unicode_white_space` — mixed ASCII
  whitespace, empty and all-whitespace input, a single field, U+00A0 and
  U+2003 separators, a U+200B non-separator, and non-ASCII fields.
- `tests/e2e.rs::split_whitespace_rejects_non_str_arguments` — non-`Str`
  argument and wrong arity.
- `tests/e2e.rs::split_whitespace_dynamic_values_work_or_fail_at_runtime` — a
  dynamic `Str` succeeds and a dynamic non-`Str` raises `R0005` naming
  `split_whitespace`.
- `tests/native.rs::split_whitespace_matches` — the boundary program in both
  engines, compared byte-for-byte.
- `tests/native.rs::split_whitespace_evaluation_order_matches` — a
  side-effecting text expression proves single evaluation.
- `tests/native.rs::dynamic_split_whitespace_is_rejected_with_e0401` — an
  `Any` binding and an `Any` function parameter are rejected at the native
  boundary.
- `tools/differential_fuzz.py` — the string shape splits and prints
  mixed-whitespace text.

## 5. Verification

Executed on 2026-11-28 in `/tmp/opencode/vantyx-core-trim` on
`vantyx-core-agent` with `CARGO_INCREMENTAL=0`:

| Command | Result |
| --- | --- |
| `cargo fmt --check --all` | clean |
| `cargo clippy --all-targets -- -D warnings` | clean |
| `cargo build` | success |
| `cargo build --release` | success |
| `cargo test` | 918 passed: 460 library unit + 15 CLI unit + 56 AI integration + 182 e2e + 205 native |
| `python3 tools/test_differential_fuzz.py` | OK |
| `python3 tools/differential_fuzz.py --iterations 100 --seed 1` | 100/100 cases agree, 0 rejected by both engines |
| `for f in examples/*.vtx; do ./target/debug/vantyx run "$f"; done` | all five examples ran |
| `python3 tools/check_links.py` | every relative link resolves |
| `VANTYX_CC=gcc cargo test --test native` | 205 passed |
| Sanitized focused native (`ASAN_OPTIONS=detect_leaks=0:abort_on_error=1`, `UBSAN_OPTIONS=halt_on_error=1:print_stacktrace=1`, `VANTYX_CC=tools/clang-sanitize.sh`) | `split_whitespace` 3 passed |

Focused runs before the gate also passed: the three `split_whitespace` e2e
tests, the three native tests, clippy, the fuzzer self-tests, a 20-iteration
seed-1 fuzz run (20/20 agree), and a 10-iteration seed-11 run (10/10 agree).

## 6. Compatibility and security

- `split_whitespace` becomes a reserved builtin name, like every other
  builtin. A source file that previously declared a function or binding named
  `split_whitespace` is now rejected with `E0202`; rename it. No program that
  did not use that name changes meaning.
- The builtin operates only on in-memory text. It adds no filesystem, network,
  environment, or process access.
- The native helper allocates one string per field proportional to the input
  size and never reads outside the NUL-terminated input.
- There is no streaming API or output-size cap; a very large input can exhaust
  memory, and native allocation failures terminate with exit 2.
- No unsafe Rust.

## 7. Shared-file edits (integration coordinator only)

Apply these after the T-128 through T-141 edits. All counts assume that state:
912 tests before this change.

### 7.1 `TASKS.md`

Append after the T-141 section:

```markdown
### T-142 — Unicode whitespace splitting
- Priority: P2 (standard library: text)
- Status: VERIFIED locally on 2026-11-28; commit pending; CI pending
- Description: `split(text, " ")` preserves empty fields and cannot express
  runs of mixed Unicode whitespace. `split_whitespace` splits on the same
  `White_Space` set as `trim` and omits empty fields.
- Acceptance: `split_whitespace(Str) -> List[Str]` splits on runs of Unicode
  `White_Space`, yields `[]` for empty and all-whitespace input, keeps
  zero-width characters inside fields, evaluates the argument once, rejects
  static non-`Str` arguments with `E0301` and wrong arity with `E0302`, raises
  `R0005` for dynamic non-`Str` values, and rejects `Any`/non-`Str` natively
  with `E0401`. Both engines agree.
- Dependencies: ADR-0028 (amended).
- Implementation: `src/checker.rs` adds the builtin and rule; `src/ir.rs`
  requires `Str`; `src/interp.rs` uses `str::split_whitespace`;
  `src/codegen_c.rs` adds `vantyx_text_split_whitespace` over the shared
  whitespace table and UTF-8 decoder; the specification, security notes, and
  ADR record the semantics.
- Tests: three e2e tests (Unicode boundaries, static types/arity, dynamic
  values and runtime errors), three native tests (boundaries, evaluation order,
  `Any` `E0401`), and `split_whitespace` coverage in the differential fuzz
  string shape.
- Verification: PENDING_GATE_TASKS
- Scope limits: No separator argument, regex, grapheme clusters, line-ending
  normalization, or output-size cap.
```

### 7.2 `PROJECT_STATUS.md`

(a) Line 3 (`Updated: ...`) — after the T-141 clause, insert:

```text
T-142 adds `split_whitespace(Str)`, which splits on runs of the same Unicode
`White_Space` set as `trim` and omits empty fields; the full 918-test gate
passed: 460 library unit + 15 CLI unit + 56 AI integration + 182 e2e + 205
native, GCC native 205, sanitized focused native tests, 9 fuzzer self-tests,
100/100 differential fuzz on seed 1, all five examples, and the link checker;
```

(b) Builtin inventory, line beginning `- Builtins: ...`: add
`split_whitespace` after `split`.

(c) Interpreter list bullet: after the T-141 sentence, add:

```text
`split_whitespace(text)` splits on runs of Unicode `White_Space` and omits
empty fields (T-142)
```

(d) Native list bullet: add Unicode whitespace splitting after in-place stable
scalar sorting.

(e) Native supported-builtin inventory: add `split_whitespace` after `split`.

(f) Last verification paragraph beginning `` `cargo build`, `cargo build
--release` ``: prepend the T-142 sentence from (a), and update its counts from
`912` to `918`, e2e `179` to `182`, and native `202` to `205`. Keep the T-128
through T-141 clauses and the rest of the historical evidence unchanged.

(g) Test table:

- `cargo test` row: `912` → `918`; e2e `179` → `182`; native `202` → `205`;
  append `T-142 added three e2e and three differential native tests for
  Unicode whitespace splitting`.
- `VANTYX_CC=gcc cargo test --test native` row: `202` → `205`.
- Native ASan/UBSan row: `202` → `205`.

(h) List interpreter/native comparison row: after in-place stable scalar
sorting, insert `Unicode whitespace splitting`.

### 7.3 `docs/PROJECT_BASELINE.md`

(a) The `| Tests |` row: update the leading counts from
`460 library unit + 15 CLI unit + 56 AI integration + 179 end-to-end + 202
native = **912 passing**` to `460 library unit + 15 CLI unit + 56 AI
integration + 182 end-to-end + 205 native = **918 passing**`, and prepend the
T-142 evidence clause after the date. Apply the T-128 through T-141 clauses
first if they are not yet present.

(b) The `| Interpreter |` row: after the T-141 in-place sort clause, insert
`, Unicode whitespace splitting (T-142)`.

(c) Add a short T-142 sentence to the session summary: `split_whitespace` over
the shared Unicode `White_Space` table with differential tests.

### 7.4 `AGENTS.md`

(a) Baseline count line: `912 passed (460 library unit + 15 CLI unit + 56 AI
integration + 179 e2e + 202 native)` → `918 passed (460 library unit + 15 CLI
unit + 56 AI integration + 182 e2e + 205 native)`, including the T-128 tuple,
T-129 trim, T-132 repeat, T-133 lines, T-134 search, T-135 positional list,
T-136 slicing, T-137 append, T-138 list search, T-139 swap, T-140 map lookup,
T-141 in-place sort, and T-142 whitespace-splitting tests.

(b) Native support paragraph, text builtins phrase: state that
`split_whitespace` shares the Unicode `White_Space` table with `trim`.

(c) Known gaps text-builtins sentence: note that `split_whitespace` takes no
separator argument, has no output-size cap, and does not normalize line
endings or grapheme clusters.

### 7.5 `README.md` (optional)

The README does not enumerate `split_whitespace`; no edit is required. If the
standard library list is expanded later, include it with the text builtins.
