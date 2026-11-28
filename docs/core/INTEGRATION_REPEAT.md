# Integration proposal: `repeat`

Date: 2026-11-28
Owner: Agent 01 (core language, compiler, and runtime)
Task: T-132
Status: implemented in core-owned files; the final gate evidence is recorded in
§5. Protected status files are untouched and need the edits in §7.

## 1. What changed

The text family could split, join, trim, test affixes, and replace, but it
could not build a repeated string. Callers had to write a loop and concatenate,
or join a list of copies. Vantyx now has:

- `repeat(text: Str, count: Int) -> Str`

This is a pure standard-library addition. It adds no syntax, dependency, error
code, or new size limit. The interpreter remains the oracle and the native
backend implements identical behavior.

## 2. Semantics

- `repeat(text, count)` concatenates `count` copies of `text`.
- `count <= 0` yields `""`; an empty text yields `""` for any count.
- A count of `1` yields text identical to the input.
- The result is checked before allocation. If the byte length of the result
  cannot be represented (`text.len() * count` overflows `usize`/`size_t`), the
  call raises `R0016` with `` `repeat` result is too large ``. It never wraps,
  silently truncates, or falls through to the generic allocation-overflow
  diagnostic.
- Results are otherwise bounded by available memory, like `split`, `join`, and
  `replace`. There is no streaming API or output cap.
- Arguments are evaluated exactly once, left to right, as for every builtin.
- A statically non-`Str` text or non-`Int` count is checker error `E0301` with
  the argument role; wrong arity is `E0302`; a dynamically typed `Any` value of
  the wrong type raises runtime `R0005`; the native backend rejects a non-`Str`
  text or non-`Int` count, including `Any`, with `E0401` and a concrete help
  message.
- The native helper returns the input pointer for a count of `1` and a shared
  empty string for a non-positive count or empty text. Otherwise it allocates
  exactly one result and copies the text `count` times.
- The interpreter uses `String::with_capacity` after the checked multiply, so
  it does not repeatedly grow or copy the result.

## 3. Implementation

| File | Change |
| --- | --- |
| `src/checker.rs` | Adds `repeat` to `BUILTINS`; checks two arguments, requiring `Str` text and `Int` count with role-specific `E0301` messages. |
| `src/ir.rs` | Lowers `repeat` only when the text is `IrType::Str` and the count is `IrType::Int`; otherwise `E0401` names the offending argument and suggests an annotation or `vantyx run`. |
| `src/interp.rs` | Checks arity and runtime types, handles non-positive/empty cases, then uses `usize::try_from` and `checked_mul` before building the result. |
| `src/codegen_c.rs` | Emits `vantyx_text_repeat`; the C helper checks `count <= 0`, empty text, and `count > SIZE_MAX / length` before `vantyx_alloc_array`, then copies with `memcpy`. Arguments are bound to typed temporaries in source order. |
| `docs/language_specification.md` | Adds the signature and semantics to the builtin table, the text section, the native supported list, and the limitations text. |
| `docs/security.md` | Adds `repeat` to the in-memory text boundary, allocation note, and text-processing rules. |
| `docs/decisions/ADR-0028-text-builtins.md` | Appends a T-132 amendment recording semantics, diagnostics, implementation, and verification. |
| `tools/differential_fuzz.py` | Adds `repeat` with bounded counts to the generated text expressions and prints count-3 and count-0 cases in the string program. |

`src/ownership.rs` needs no change: every builtin is conservatively classified
as `MayEscape`, and `repeat` can return its input pointer in the native
count-of-one path, so it is not `Fresh`.

## 4. Tests

- `tests/e2e.rs::text_repeat_boundaries` — ASCII and multibyte repetition,
  byte length, zero, negative, empty text, and a count of one.
- `tests/e2e.rs::text_repeat_rejects_unrepresentable_result` — `R0016` before
  allocation for a count that overflows the result length.
- `tests/e2e.rs::text_repeat_dynamic_arguments_fail_at_runtime` — a dynamic
  `Str` succeeds and a dynamic non-`Int` count raises `R0005` with the argument
  role.
- `tests/e2e.rs::text_repeat_rejects_static_type_and_arity_errors` — `E0301`
  for both argument roles and `E0302` for one and three arguments.
- `tests/native.rs::text_repeat_boundaries_match` — the same boundary program
  in both engines, compared byte-for-byte.
- `tests/native.rs::text_repeat_overflow_matches` — both engines exit 2 with
  `R0016` and the same message, with no partial stdout.
- `tests/native.rs::dynamic_repeat_is_rejected_with_e0401` — an `Any` text is
  rejected at the native boundary with `E0401`.
- `tests/native.rs::text_builtins_evaluate_arguments_left_to_right` — extended
  with a side-effecting `Str` and a side-effecting `Int` around `repeat`.
- `tools/differential_fuzz.py` — the text expression generator adds `repeat`
  with counts 0–3, and the string program prints repeated text with counts 3
  and 0, so the differential fuzz gate exercises both engines.

## 5. Verification

On 2026-11-28, on the final tree:

- `cargo fmt --check --all` — clean.
- `cargo clippy --all-targets -- -D warnings` — clean.
- `cargo build --release` — succeeded.
- `cargo test` — **851 passed, 0 failed**: 460 library unit + 15 CLI unit +
  56 AI integration + 150 end-to-end + 170 native.
- `python3 tools/test_differential_fuzz.py` — OK (9 self-tests).
- `python3 tools/differential_fuzz.py --iterations 100 --seed 1` — 100/100
  cases agreed, none rejected by both engines, including the new `repeat`
  generator cases.
- All five `examples/*.vtx` ran under the interpreter.
- `python3 tools/check_links.py` — every relative link resolves.

- `VANTYX_CC=gcc cargo test --test native` — 170 passed, 0 failed.
- Focused native tests under clang AddressSanitizer/UndefinedBehaviorSanitizer
  with leak detection disabled (`VANTYX_CC="$PWD/tools/clang-sanitize.sh"`):
  the two `text_repeat` tests, `dynamic_repeat_is_rejected_with_e0401`, and
  `text_builtins_evaluate_arguments_left_to_right` passed.

The 56 AI integration tests and part of the library total come from Agent 02's
concurrent retry/trace work. The T-132 delta is four e2e tests, three native
tests, and the fuzzer text-generator coverage.

## 6. Compatibility and security

- `repeat` becomes a reserved builtin name, like every other builtin. A source
  file that previously declared a function or binding named `repeat` is now
  rejected with `E0202` (`cannot redeclare built-in function` or `cannot shadow
  built-in function`); rename it. No program that did not use the name changes
  meaning.
- Text builtins stay in memory only. `repeat` adds no filesystem, network,
  environment, locale, or process access.
- `repeat` is not a security sanitizer and does not normalize or validate text.
- The checked multiply prevents a wrapped length from under-allocating and
  then overflowing during the copy. A count that is representable but larger
  than memory still fails at allocation (interpreter abort; native exit 2),
  which is the same limitation as `split`, `join`, and `replace`.
- No unsafe Rust and no new C allocation ownership rule: results are ordinary
  leaked v0.1 native strings.

## 7. Shared-file edits (integration coordinator only)

Apply these after the T-128 tuple edits from
`docs/core/INTEGRATION_TUPLES.md` and the T-129 trim edits from
`docs/core/INTEGRATION_TRIM.md`. All counts assume that state: 844 tests before
this change.

### 7.1 `TASKS.md`

Append after the T-129 section:

```markdown
### T-132 — Bounded text repetition builtin
- Priority: P2 (standard library: text processing)
- Status: VERIFIED locally on 2026-11-28; commit pending; CI pending
- Description: The text family could not build a repeated string without a
  loop and concatenation. `repeat(text, count)` provides bounded repetition
  with the same diagnostics and argument-evaluation rules as the other text
  builtins.
- Acceptance: `repeat(Str, Int) -> Str` concatenates `count` copies; a count
  at or below zero and an empty text yield `""`; a count of one is textually
  identical to the input; a result whose byte length cannot be represented
  raises `R0016` before allocation; arguments are evaluated once, left to
  right; static non-`Str`/non-`Int` arguments are `E0301`, wrong arity is
  `E0302`, dynamic wrong-typed values raise `R0005`, and the native backend
  rejects non-`Str`/non-`Int`/`Any` arguments with `E0401`. Both engines agree.
- Dependencies: ADR-0028 (amended).
- Implementation: `src/checker.rs` adds `repeat` and its two-argument type
  rule; `src/ir.rs` requires `Str` and `Int`; `src/interp.rs` checks arity,
  types, and multiplication overflow; `src/codegen_c.rs` adds
  `vantyx_text_repeat` with the same pre-allocation length check and
  source-order argument temporaries; the specification, security notes, and
  ADR-0028 amendment record the semantics.
- Tests: four e2e tests (boundaries, overflow, dynamic types, static
  type/arity), three native tests (differential boundaries, differential
  overflow, `E0401` dynamic rejection), and `repeat` coverage in the existing
  left-to-right argument differential test.
- Verification: 2026-11-28 — `cargo fmt --check --all` and
  `cargo clippy --all-targets -- -D warnings` clean; `cargo build --release`
  succeeded; `cargo test` = 851 passed (460 library unit + 15 CLI unit + 56 AI
  integration + 150 e2e + 170 native, 0 failed); `VANTYX_CC=gcc cargo test
  --test native` = 170 passed; 9 fuzzer self-tests; 100/100 differential cases
  on seed 1; all five examples ran; every relative link resolves; the focused
  native repeat and argument-order tests also passed under clang
  AddressSanitizer/UndefinedBehaviorSanitizer with leak detection disabled.
- Scope limits: Only whole-string repetition; no separator, padding,
  formatting, truncation, streaming, or output cap. Results are bounded by
  available memory.
```

### 7.2 `PROJECT_STATUS.md`

(a) Line 3 (`Updated: ...`) — after the T-129 clause, insert:

```text
T-132 adds a bounded `repeat(Str, Int) -> Str` text builtin in both engines
with pre-allocation length-overflow detection (`R0016`), source-order
argument evaluation, and `E0301`/`E0302`/`R0005`/`E0401` boundaries; the full
851-test gate passed: 460 library unit + 15 CLI unit + 56 AI integration +
150 e2e + 170 native, GCC native 170, sanitized native 170, 9 fuzzer
self-tests, 100/100 differential fuzz on seed 1, all five examples, and the
link checker;
```

(b) Builtin inventory, line beginning `- Builtins: ...`: add `repeat` after
`replace`.

(c) Interpreter text bullet: after the `trim_start`/`trim_end` sentence, add:

```text
`repeat` concatenates a string a requested number of times and raises
`R0016` before allocating when the result length cannot be represented
(T-132)
```

(d) Native text bullet: change `literal split, ordered join, two-sided and
one-sided trim, prefix/suffix tests` to `literal split, ordered join, two-sided
and one-sided trim, repetition, prefix/suffix tests`.

(e) Native supported-builtin inventory: add `repeat` after `replace`.

(f) Last verification paragraph beginning `` `cargo build`, `cargo build
--release` ``: prepend the T-132 sentence from (a), and update its counts from
`844` to `851`, e2e `146` to `150`, and native `167` to `170`. Keep the T-128
and T-129 clauses and the rest of the historical evidence unchanged.

(g) Test table:

- `cargo test` row: `844` → `851`; e2e `146` → `150`; native `167` → `170`;
  append `T-132 added four e2e and three differential native tests for text
  repetition, overflow, and dynamic-type boundaries`.
- `VANTYX_CC=gcc cargo test --test native` row: `167` → `170`.
- Native ASan/UBSan row: `167` → `170`.

(h) Text interpreter/native comparison row: after
`one-sided leading/trailing/all-whitespace/empty trims`, insert
`repetition boundaries and overflow`.

### 7.3 `docs/PROJECT_BASELINE.md`

(a) The `| Tests |` row: update the leading counts from
`460 library unit + 15 CLI unit + 56 AI integration + 146 end-to-end + 167
native = **844 passing**` to `460 library unit + 15 CLI unit + 56 AI
integration + 150 end-to-end + 170 native = **851 passing**`, and prepend the
T-132 evidence clause after the date. Apply the T-128 and T-129 clauses first
if they are not yet present.

(b) The `| Interpreter |` row: change `UTF-8 text splitting, joining,
two-sided and one-sided trimming, affix tests, and replacement` to `UTF-8 text
splitting, joining, two-sided and one-sided trimming, repetition, affix tests,
and replacement`.

(c) Add a short T-132 sentence to the session summary: bounded text repetition
with pre-allocation overflow detection and differential boundary tests.

### 7.4 `AGENTS.md`

(a) Baseline count line: `844 passed (460 library unit + 15 CLI unit + 56 AI
integration + 146 e2e + 167 native)` → `851 passed (460 library unit + 15 CLI
unit + 56 AI integration + 150 e2e + 170 native)`, including the T-128 tuple,
T-129 trim, and T-132 repeat tests.

(b) Native support paragraph, `text builtins` phrase: state that repetition
with checked lengths is supported.

(c) Known gaps text-builtin sentence: note that repetition is whole-string
only, with no separator, padding, formatting, truncation, or streaming, and
that a representable but memory-exhausting result still fails at allocation.

### 7.5 `README.md` (optional)

The README does not enumerate `repeat`; no edit is required. If the standard
library list is expanded later, include `repeat` with the other text builtins.
