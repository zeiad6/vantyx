# Integration proposal: `lines`

Date: 2026-11-28
Owner: Agent 01 (core language, compiler, and runtime)
Task: T-133
Status: implemented in core-owned files; the final gate evidence is recorded in
§5. Protected status files are untouched and need the edits in §7.

## 1. What changed

`split(text, "\n")` is literal and lossless, so it preserves a trailing empty
field and leaves the `\r` in CRLF input. That is the wrong default for reading
a file or stream line by line. Vantyx now has:

- `lines(text: Str) -> List[Str]`

This is a pure standard-library addition. It adds no syntax, dependency, error
code, or new size limit. The interpreter remains the oracle and the native
backend implements identical behavior.

## 2. Semantics

The rules match Rust's `str::lines`:

- Lines end at `\n` or `\r\n`. One `\r` immediately before a `\n` is removed.
- A lone `\r` is not a terminator and stays in the line.
- A trailing newline does not add a final empty element.
- `""` yields `[]`; `"\n"` yields `[""]`; `"a\n"` yields `["a"]`;
  `"a\n\n"` yields `["a", ""]`; `"a\r\nb"` yields `["a", "b"]`;
  `"a\r"` yields `["a\r"]`; `"\r\n"` yields `[""]`; `"\r"` yields `["\r"]`.
- `lines` is deliberately different from `split(text, "\n")`, which preserves
  every empty field and does not strip `\r`.
- Arbitrary UTF-8 content is preserved. The scan only looks for the ASCII bytes
  `\n` and `\r`, which cannot appear inside a multibyte UTF-8 sequence.
- A statically non-`Str` argument is checker error `E0301` with the argument
  role; wrong arity is `E0302`; a dynamically typed `Any` value that is not a
  `Str` raises runtime `R0005`; the native backend rejects a non-`Str` or `Any`
  argument with `E0401` and a concrete help message.
- The interpreter returns a fresh `List[Str]`; the native helper allocates one
  list plus one copied string per line. Results are bounded by available
  memory, like `split`.

## 3. Implementation

| File | Change |
| --- | --- |
| `src/checker.rs` | Adds `lines` to `BUILTINS`; checks one `Str` argument and returns `List[Str]` with an `E0301` role message. |
| `src/ir.rs` | Lowers `lines` only for `IrType::Str` to `List[Str]`; otherwise `E0401` names the argument and suggests an annotation or `vantyx run`. |
| `src/interp.rs` | Checks arity and runtime type, then maps `str::lines` into a typed `List[Str]`. |
| `src/codegen_c.rs` | Emits `vantyx_text_lines`; the helper scans with `memchr`, strips one `\r` before a `\n`, omits the trailing empty segment, copies each line, and builds a `List[Str]` with the standard list runtime. |
| `docs/language_specification.md` | Adds the signature and rules to the builtin table, the text section, the native supported list, and the limitations text. |
| `docs/security.md` | Adds `lines` to the in-memory text boundary and allocation note, and states its non-normalizing line rules. |
| `docs/decisions/ADR-0028-text-builtins.md` | Appends a T-133 amendment recording semantics, diagnostics, implementation, and verification. |
| `tools/differential_fuzz.py` | Adds `join(lines(...), "-")` to the generated text expressions and fixed `lines` cases to the string program. |

`src/ownership.rs` needs no change: every builtin is conservatively classified
as `MayEscape`, and `lines` always allocates a fresh list, so it is not
`Fresh`.

## 4. Tests

- `tests/e2e.rs::text_lines_boundaries` — empty input, bare newline, trailing
  newline, repeated newline, CRLF, lone `\r`, `\r\n`, mixed separators, and
  multibyte UTF-8.
- `tests/e2e.rs::text_lines_rejects_non_str_arguments` — `E0301` with the
  argument role.
- `tests/e2e.rs::text_lines_dynamic_arguments_fail_at_runtime` — a dynamic
  `Str` succeeds and a dynamic non-`Str` raises `R0005`.
- `tests/native.rs::text_lines_boundaries_match` — the same boundary program in
  both engines, compared byte-for-byte.
- `tests/native.rs::dynamic_lines_is_rejected_with_e0401` — an `Any` argument
  is rejected at the native boundary.
- `tools/differential_fuzz.py` — text expressions can wrap `lines` in `join`,
  and the string program prints `lines` results for ASCII, CRLF, and empty
  cases.

## 5. Verification

On 2026-11-28, on the final tree:

- `cargo fmt --check --all` — clean.
- `cargo clippy --all-targets -- -D warnings` — clean.
- `cargo build` and `cargo build --release` — succeeded.
- `cargo test` — **856 passed, 0 failed**: 460 library unit + 15 CLI unit +
  56 AI integration + 153 end-to-end + 172 native.
- `python3 tools/test_differential_fuzz.py` — OK (9 self-tests).
- `python3 tools/differential_fuzz.py --iterations 100 --seed 1` — 100/100
  cases agreed, none rejected by both engines, including the new `lines`
  generator cases.
- All five `examples/*.vtx` ran under the interpreter.
- `python3 tools/check_links.py` — every relative link resolves.
- `VANTYX_CC=gcc cargo test --test native` — 172 passed, 0 failed.
- Focused native tests under clang AddressSanitizer/UndefinedBehaviorSanitizer
  with leak detection disabled (`VANTYX_CC="$PWD/tools/clang-sanitize.sh"`):
  `text_lines_boundaries_match` and `dynamic_lines_is_rejected_with_e0401`
  passed.

The 56 AI integration tests and part of the library total come from Agent 02's
concurrent retry/trace work. The T-133 delta is three e2e tests, two native
tests, and the fuzzer text-generator coverage.

## 6. Compatibility and security

- `lines` becomes a reserved builtin name, like every other builtin. A source
  file that previously declared a function or binding named `lines` is now
  rejected with `E0202`; rename it. No program that did not use the name
  changes meaning.
- Text builtins stay in memory only. `lines` adds no filesystem, network,
  environment, locale, or process access.
- `lines` is not a general line-ending normalizer: it handles `\n` and `\r\n`
  only, leaves a lone `\r`, and does not validate text for a downstream system.
- The native scan is byte-oriented but only matches ASCII `\n` and `\r`, which
  cannot occur inside a multibyte UTF-8 sequence, so multibyte content is
  copied intact.
- No unsafe Rust and no new C allocation ownership rule: results are ordinary
  leaked v0.1 native strings and lists.

## 7. Shared-file edits (integration coordinator only)

Apply these after the T-128 tuple edits, the T-129 trim edits, and the T-132
repeat edits. All counts assume that state: 851 tests before this change.

### 7.1 `TASKS.md`

Append after the T-132 section:

```markdown
### T-133 — Rust-compatible line splitting builtin
- Priority: P2 (standard library: text processing)
- Status: VERIFIED locally on 2026-11-28; commit pending; CI pending
- Description: `split(text, "\n")` preserves a trailing empty field and leaves
  the `\r` in CRLF input, which is the wrong default for line-oriented
  processing. `lines(text)` provides Rust `str::lines` semantics without new
  syntax or modules.
- Acceptance: `lines(Str) -> List[Str]` splits on `\n`, removes one `\r`
  immediately before a `\n`, adds no final empty element after a trailing
  newline, preserves a lone `\r`, and returns `[]` for empty input; arbitrary
  UTF-8 content is preserved; a static non-`Str` argument is `E0301`, wrong
  arity is `E0302`, dynamic non-`Str` values raise `R0005`, and the native
  backend rejects non-`Str`/`Any` arguments with `E0401`. Both engines agree.
- Dependencies: ADR-0028 (amended).
- Implementation: `src/checker.rs` adds `lines` and its one-argument type
  rule; `src/ir.rs` requires `Str` and returns `List[Str]`; `src/interp.rs`
  maps `str::lines`; `src/codegen_c.rs` adds `vantyx_text_lines` with the same
  CRLF and trailing-newline rules and standard list construction; the
  specification, security notes, and ADR-0028 amendment record the semantics.
- Tests: three e2e tests (boundaries, static type, dynamic types), two native
  tests (differential boundaries, `E0401` dynamic rejection), and `lines`
  coverage in the differential fuzz text generator and string program.
- Verification: 2026-11-28 — `cargo fmt --check --all` and
  `cargo clippy --all-targets -- -D warnings` clean; `cargo build` and
  `cargo build --release` succeeded; `cargo test` = 856 passed (460 library
  unit + 15 CLI unit + 56 AI integration + 153 e2e + 172 native, 0 failed);
  `VANTYX_CC=gcc cargo test --test native` = 172 passed; 9 fuzzer self-tests;
  100/100 differential cases on seed 1; all five examples ran; every relative
  link resolves; the focused native lines tests also passed under clang
  AddressSanitizer/UndefinedBehaviorSanitizer with leak detection disabled.
- Scope limits: Only `\n` and `\r\n`; a lone `\r` is preserved, and there is
  no line-ending normalization, streaming API, or output cap. Results are
  bounded by available memory.
```

### 7.2 `PROJECT_STATUS.md`

(a) Line 3 (`Updated: ...`) — after the T-132 clause, insert:

```text
T-133 adds a Rust-compatible `lines(Str) -> List[Str]` builtin in both engines
with CRLF stripping, no trailing empty element, lone-`\r` preservation, and
`E0301`/`E0302`/`R0005`/`E0401` boundaries; the full 856-test gate passed:
460 library unit + 15 CLI unit + 56 AI integration + 153 e2e + 172 native,
GCC native 172, sanitized native 172, 9 fuzzer self-tests, 100/100
differential fuzz on seed 1, all five examples, and the link checker;
```

(b) Builtin inventory, line beginning `- Builtins: ...`: add `lines` after
`split`.

(c) Interpreter text bullet: after the `repeat` sentence, add:

```text
`lines` splits on `\n` or `\r\n`, removes the `\r`, adds no trailing empty
element, preserves a lone `\r`, and returns `[]` for empty input (T-133)
```

(d) Native text bullet: change `literal split, ordered join, two-sided and
one-sided trim, repetition, prefix/suffix tests` to `literal split,
Rust-compatible line splitting, ordered join, two-sided and one-sided trim,
repetition, prefix/suffix tests`.

(e) Native supported-builtin inventory: add `lines` after `split`.

(f) Last verification paragraph beginning `` `cargo build`, `cargo build
--release` ``: prepend the T-133 sentence from (a), and update its counts from
`851` to `856`, e2e `150` to `153`, and native `170` to `172`. Keep the T-128,
T-129, and T-132 clauses and the rest of the historical evidence unchanged.

(g) Test table:

- `cargo test` row: `851` → `856`; e2e `150` → `153`; native `170` → `172`;
  append `T-133 added three e2e and two differential native tests for
  Rust-compatible line splitting`.
- `VANTYX_CC=gcc cargo test --test native` row: `170` → `172`.
- Native ASan/UBSan row: `170` → `172`.

(h) Text interpreter/native comparison row: after `repetition boundaries and
overflow`, insert `line splitting with CRLF and trailing-newline cases`.

### 7.3 `docs/PROJECT_BASELINE.md`

(a) The `| Tests |` row: update the leading counts from
`460 library unit + 15 CLI unit + 56 AI integration + 150 end-to-end + 170
native = **851 passing**` to `460 library unit + 15 CLI unit + 56 AI
integration + 153 end-to-end + 172 native = **856 passing**`, and prepend the
T-133 evidence clause after the date. Apply the T-128, T-129, and T-132 clauses
first if they are not yet present.

(b) The `| Interpreter |` row: change `UTF-8 text splitting, joining,
two-sided and one-sided trimming, repetition, affix tests, and replacement` to
`UTF-8 text splitting (including Rust-compatible lines), joining, two-sided and
one-sided trimming, repetition, affix tests, and replacement`.

(c) Add a short T-133 sentence to the session summary: Rust-compatible line
splitting with CRLF and trailing-newline rules and differential tests.

### 7.4 `AGENTS.md`

(a) Baseline count line: `851 passed (460 library unit + 15 CLI unit + 56 AI
integration + 150 e2e + 170 native)` → `856 passed (460 library unit + 15 CLI
unit + 56 AI integration + 153 e2e + 172 native)`, including the T-128 tuple,
T-129 trim, T-132 repeat, and T-133 lines tests.

(b) Native support paragraph, `text builtins` phrase: state that
Rust-compatible line splitting is supported.

(c) Known gaps text-builtin sentence: note that line splitting handles `\n` and
`\r\n` only, preserves a lone `\r`, and offers no line-ending normalization,
streaming, or output cap.

### 7.5 `README.md` (optional)

The README does not enumerate `lines`; no edit is required. If the standard
library list is expanded later, include `lines` with the other text builtins.
