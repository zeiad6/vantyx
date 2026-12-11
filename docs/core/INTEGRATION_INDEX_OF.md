# Integration proposal: `index_of`

Date: 2026-11-28
Owner: Agent 01 (core language, compiler, and runtime)
Task: T-134
Status: implemented in core-owned files; the final gate evidence is recorded in
§5. Protected status files are untouched and need the edits in §7.

## 1. What changed

Vantyx had `contains` and `starts_with`/`ends_with`, but no way to find the
position of a substring. Callers had to write a scalar-by-scalar loop and
compare slices, which is quadratic in the interpreter and awkward in native
code. Vantyx now has:

- `index_of(text: Str, needle: Str) -> Int`

This is a pure standard-library addition. It adds no syntax, dependency, error
code, or new size limit. The interpreter remains the oracle and the native
backend implements identical behavior.

## 2. Semantics

- `index_of(text, needle)` returns the zero-based Unicode scalar index of the
  first occurrence of `needle` in `text`, or `-1` when it is absent.
- An empty needle matches at index `0`, including in an empty text.
- A needle longer than the text returns `-1`.
- The result is a Unicode scalar index, consistent with `len(Str)` and
  `s[i]`, not a byte offset. For example, `index_of("héllo", "llo")` is `2`,
  not `3`.
- The search is byte-exact and performs no Unicode normalization, case
  folding, locale handling, or grapheme-cluster matching.
- Arguments are evaluated exactly once, left to right, as for every builtin.
- A statically non-`Str` text or needle is checker error `E0301` with the
  argument role; wrong arity is `E0302`; a dynamically typed `Any` value of the
  wrong type raises runtime `R0005`; the native backend rejects a non-`Str` or
  `Any` argument with `E0401` and a concrete help message.
- The builtin allocates no result string. The native helper uses `strstr` and
  counts UTF-8 scalar lengths before the match; the interpreter uses
  `str::find` and counts the scalars in the prefix.

## 3. Implementation

| File | Change |
| --- | --- |
| `src/checker.rs` | Adds `index_of` to `BUILTINS`; checks two `Str` arguments and returns `Int` with role-specific `E0301` messages. |
| `src/ir.rs` | Lowers `index_of` only when both arguments are `IrType::Str`; otherwise `E0401` names the offending argument and suggests an annotation or `vantyx run`. |
| `src/interp.rs` | Checks arity and runtime types, finds the byte offset, and converts it to a Unicode scalar index; absence is `-1`. |
| `src/codegen_c.rs` | Emits `vantyx_text_index_of`; the helper uses `strstr` and the shared UTF-8 scalar-length table. Both arguments are bound to typed temporaries in source order. |
| `docs/language_specification.md` | Adds the signature and rules to the builtin table, the text section, the native supported list, and the limitations text. |
| `docs/security.md` | Adds `index_of` to the in-memory text boundary and states that it returns a scalar index, not a byte offset, and allocates no result string. |
| `docs/decisions/ADR-0028-text-builtins.md` | Appends a T-134 amendment recording semantics, diagnostics, implementation, and verification. |
| `tools/differential_fuzz.py` | Adds `str(index_of(...))` to the generated text expressions and fixed `index_of` cases to the string program. |

`src/ownership.rs` needs no change: every builtin is conservatively classified
as `MayEscape`, and `index_of` returns an `Int`, so it is not `Fresh`.

## 4. Tests

- `tests/e2e.rs::text_index_of_boundaries` — first occurrence, absence, empty
  text and empty needle, multibyte prefixes, repeated prefixes, a needle
  longer than the text, a match at the end, and a newline in the text.
- `tests/e2e.rs::text_index_of_rejects_non_str_arguments` — `E0301` for both
  the text and needle roles.
- `tests/e2e.rs::text_index_of_dynamic_arguments_fail_at_runtime` — a dynamic
  `Str` succeeds and a dynamic non-`Str` needle raises `R0005`.
- `tests/native.rs::text_index_of_boundaries_match` — the same boundary
  program in both engines, compared byte-for-byte.
- `tests/native.rs::dynamic_index_of_is_rejected_with_e0401` — an `Any` text is
  rejected at the native boundary.
- `tools/differential_fuzz.py` — text expressions can wrap `index_of` in
  `str`, and the string program prints ASCII, multibyte, and empty-needle
  cases.

## 5. Verification

On 2026-11-28, on the final tree:

- `cargo fmt --check --all` — clean.
- `cargo clippy --all-targets -- -D warnings` — clean.
- `cargo build` and `cargo build --release` — succeeded.
- `cargo test` — **861 passed, 0 failed**: 460 library unit + 15 CLI unit +
  56 AI integration + 156 end-to-end + 174 native.
- `python3 tools/test_differential_fuzz.py` — OK (9 self-tests).
- `python3 tools/differential_fuzz.py --iterations 100 --seed 1` — 100/100
  cases agreed, none rejected by both engines, including the new `index_of`
  generator cases.
- All five `examples/*.vtx` ran under the interpreter.
- `python3 tools/check_links.py` — every relative link resolves.
- `VANTYX_CC=gcc cargo test --test native` — 174 passed, 0 failed.
- Focused native tests under clang AddressSanitizer/UndefinedBehaviorSanitizer
  with leak detection disabled (`VANTYX_CC="$PWD/tools/clang-sanitize.sh"`):
  `text_index_of_boundaries_match` and `dynamic_index_of_is_rejected_with_e0401`
  passed.

The 56 AI integration tests and part of the library total come from Agent 02's
concurrent retry/trace work. The T-134 delta is three e2e tests, two native
tests, and the fuzzer text-generator coverage.

## 6. Compatibility and security

- `index_of` becomes a reserved builtin name, like every other builtin. A
  source file that previously declared a function or binding named `index_of`
  is now rejected with `E0202`; rename it. No program that did not use the name
  changes meaning.
- Text builtins stay in memory only. `index_of` adds no filesystem, network,
  environment, locale, or process access.
- The `-1` sentinel is not a valid index, but it is an ordinary `Int`; callers
  must check for it before using the result to index a string. There is no
  option type yet.
- The search is byte-exact and does not normalize text, so visually equivalent
  Unicode sequences may not match. It is not a security sanitizer.
- The native scan uses `strstr`, which may inspect bytes inside a multibyte
  sequence, but a valid UTF-8 needle cannot start with a continuation byte and
  ASCII bytes never occur inside a multibyte sequence, so a match starts at a
  scalar boundary. The returned index counts scalars, not bytes.
- No unsafe Rust and no new C allocation ownership rule.

## 7. Shared-file edits (integration coordinator only)

Apply these after the T-128 tuple edits, the T-129 trim edits, the T-132
repeat edits, and the T-133 lines edits. All counts assume that state: 856
tests before this change.

### 7.1 `TASKS.md`

Append after the T-133 section:

```markdown
### T-134 — Unicode scalar substring index builtin
- Priority: P2 (standard library: text processing)
- Status: VERIFIED locally on 2026-11-28; commit pending; CI pending
- Description: `contains` and affix tests could answer whether a substring
  exists, but not where. Callers had to write a scalar-by-scalar search.
  `index_of(text, needle)` returns the first Unicode scalar index or `-1`
  without new syntax or modules.
- Acceptance: `index_of(Str, Str) -> Int` returns the zero-based Unicode
  scalar index of the first occurrence, `-1` when absent, and `0` for an empty
  needle; the result is not a byte offset; arguments are evaluated once, left
  to right; static non-`Str` arguments are `E0301`, wrong arity is `E0302`,
  dynamic wrong-typed values raise `R0005`, and the native backend rejects
  non-`Str`/`Any` arguments with `E0401`. Both engines agree.
- Dependencies: ADR-0028 (amended).
- Implementation: `src/checker.rs` adds `index_of` and its two-argument type
  rule; `src/ir.rs` requires two `Str` arguments and returns `Int`;
  `src/interp.rs` converts `str::find`'s byte offset to a scalar index;
  `src/codegen_c.rs` adds `vantyx_text_index_of` using `strstr` and the shared
  UTF-8 scalar-length table with source-order argument temporaries; the
  specification, security notes, and ADR-0028 amendment record the semantics.
- Tests: three e2e tests (boundaries, static types, dynamic types), two native
  tests (differential boundaries, `E0401` dynamic rejection), and `index_of`
  coverage in the differential fuzz text generator and string program.
- Verification: 2026-11-28 — `cargo fmt --check --all` and
  `cargo clippy --all-targets -- -D warnings` clean; `cargo build` and
  `cargo build --release` succeeded; `cargo test` = 861 passed (460 library
  unit + 15 CLI unit + 56 AI integration + 156 e2e + 174 native, 0 failed);
  `VANTYX_CC=gcc cargo test --test native` = 174 passed; 9 fuzzer self-tests;
  100/100 differential cases on seed 1; all five examples ran; every relative
  link resolves; the focused native index_of tests also passed under clang
  AddressSanitizer/UndefinedBehaviorSanitizer with leak detection disabled.
- Scope limits: String needles only; no list search, start offset, reverse
  search, case folding, normalization, locale, or grapheme matching. The `-1`
  sentinel is an ordinary `Int`; there is no option type.
```

### 7.2 `PROJECT_STATUS.md`

(a) Line 3 (`Updated: ...`) — after the T-133 clause, insert:

```text
T-134 adds a Unicode scalar `index_of(Str, Str) -> Int` builtin in both
engines returning the first occurrence or `-1`, with an empty needle at `0`,
byte-exact non-normalizing search, and `E0301`/`E0302`/`R0005`/`E0401`
boundaries; the full 861-test gate passed: 460 library unit + 15 CLI unit +
56 AI integration + 156 e2e + 174 native, GCC native 174, sanitized native
174, 9 fuzzer self-tests, 100/100 differential fuzz on seed 1, all five
examples, and the link checker;
```

(b) Builtin inventory, line beginning `- Builtins: ...`: add `index_of` after
`ends_with`.

(c) Interpreter text bullet: after the `lines` sentence, add:

```text
`index_of` returns the zero-based Unicode scalar index of the first
occurrence of a needle, or `-1` when absent, with an empty needle matching at
`0` (T-134)
```

(d) Native text bullet: change `literal split, Rust-compatible line splitting,
ordered join, two-sided and one-sided trim, repetition, prefix/suffix tests`
to `literal split, Rust-compatible line splitting, ordered join, two-sided and
one-sided trim, repetition, prefix/suffix tests, scalar-index search`.

(e) Native supported-builtin inventory: add `index_of` after `ends_with`.

(f) Last verification paragraph beginning `` `cargo build`, `cargo build
--release` ``: prepend the T-134 sentence from (a), and update its counts from
`856` to `861`, e2e `153` to `156`, and native `172` to `174`. Keep the T-128,
T-129, T-132, and T-133 clauses and the rest of the historical evidence
unchanged.

(g) Test table:

- `cargo test` row: `856` → `861`; e2e `153` → `156`; native `172` → `174`;
  append `T-134 added three e2e and two differential native tests for
  scalar-index substring search`.
- `VANTYX_CC=gcc cargo test --test native` row: `172` → `174`.
- Native ASan/UBSan row: `172` → `174`.

(h) Text interpreter/native comparison row: after `line splitting with CRLF
and trailing-newline cases`, insert `scalar-index substring search`.

### 7.3 `docs/PROJECT_BASELINE.md`

(a) The `| Tests |` row: update the leading counts from
`460 library unit + 15 CLI unit + 56 AI integration + 153 end-to-end + 172
native = **856 passing**` to `460 library unit + 15 CLI unit + 56 AI
integration + 156 end-to-end + 174 native = **861 passing**`, and prepend the
T-134 evidence clause after the date. Apply the T-128, T-129, T-132, and T-133
clauses first if they are not yet present.

(b) The `| Interpreter |` row: change `UTF-8 text splitting (including
Rust-compatible lines), joining, two-sided and one-sided trimming, repetition,
affix tests, and replacement` to `UTF-8 text splitting (including
Rust-compatible lines), joining, two-sided and one-sided trimming, repetition,
affix tests, scalar-index substring search, and replacement`.

(c) Add a short T-134 sentence to the session summary: Unicode scalar
substring search with a `-1` sentinel and differential tests.

### 7.4 `AGENTS.md`

(a) Baseline count line: `856 passed (460 library unit + 15 CLI unit + 56 AI
integration + 153 e2e + 172 native)` → `861 passed (460 library unit + 15 CLI
unit + 56 AI integration + 156 e2e + 174 native)`, including the T-128 tuple,
T-129 trim, T-132 repeat, T-133 lines, and T-134 search tests.

(b) Native support paragraph, `text builtins` phrase: state that Unicode
scalar-index substring search is supported.

(c) Known gaps text-builtin sentence: note that `index_of` searches strings
only, returns a `-1` sentinel, and offers no start offset, reverse search, case
folding, normalization, locale, or grapheme matching.

### 7.5 `README.md` (optional)

The README does not enumerate `index_of`; no edit is required. If the standard
library list is expanded later, include `index_of` with the other text
builtins.
