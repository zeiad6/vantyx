# Integration proposal: Unicode scalar conversion builtins (`ord` and `chr`)

Date: 2026-11-28
Owner: Agent 01 (core language, compiler, and runtime)
Task: T-148
Status: implemented and verified in core-owned files. Protected status files are
untouched and need the edits in §7.

## 1. What changed

Vantyx could index a string by Unicode scalar and split it into scalar strings,
but it had no way to convert between a scalar value and its numeric code point.
T-148 adds two text builtins in both engines:

```vantyx
print(ord("A"))        # 65
print(ord("é"))        # 233
print(ord("😀"))       # 128512
print(chr(65))         # A
print(chr(233))        # é
print(chr(128512))     # 😀
print(chr(ord("é")))   # é
```

`ord` and `chr` are inverses for every valid Unicode scalar value. They operate
on scalar values, not grapheme clusters: a combining sequence contains more
than one scalar and is rejected by `ord` as multi-scalar text.

## 2. Supported semantics

- `ord(text: Str) -> Int` requires exactly one Unicode scalar value. Empty text
  and text with two or more scalar values raise `R0016` with the count:
  `` `ord` requires exactly one Unicode scalar value, found N ``.
- `chr(code: Int) -> Str` accepts a non-NUL Unicode scalar value in
  `1..=0x10FFFF`, excluding the surrogate range `0xD800..=0xDFFF`. NUL,
  negative values, surrogates, and values above `0x10FFFF` raise `R0016` with
  the code: `` `chr` requires a non-NUL Unicode scalar value, found N ``.
  NUL is rejected because native strings are NUL-terminated and the language
  has no embedded-NUL representation.
- The checker types `ord` as `Str -> Int` and `chr` as `Int -> Str`. A
  statically known non-`Str`/non-`Int` argument is `E0301`; a wrong arity is
  `E0302`.
- `Any` arguments are accepted by the checker and checked at runtime with
  `R0005`, like other builtins. The native backend rejects any program that
  reaches an `Any` value with `E0401`, so dynamic calls remain
  interpreter-only.
- Arguments are evaluated exactly once, left to right, before the domain check.
  A side-effecting argument therefore runs before an `R0016` failure, matching
  every other builtin.
- `chr` returns a newly allocated string; `ord` allocates nothing.
- Neither builtin normalizes text, folds case, or segments graphemes.

## 3. Remaining boundaries

- Unicode case conversion, normalization, locale handling, and
  grapheme-cluster APIs are still not implemented.
- There is no `char` type: a one-scalar value is still a `Str`.
- `chr(0)` is rejected in both engines. Native strings are NUL-terminated and
  there is no embedded-NUL representation; a NUL cannot enter a string through
  a literal or `read_file`, which rejects NUL bytes.
- Native `ord`/`chr` with dynamically typed (`Any`) arguments remain rejected
  with `E0401`.

## 4. Implementation

| File | Change |
| --- | --- |
| `src/checker.rs` | Adds both names to `BUILTINS` and types them as `Str -> Int` and `Int -> Str`, with `E0301`/`E0302` diagnostics. |
| `src/interp.rs` | Counts Rust `char` values for `ord`, rejects empty/multi-scalar text with `R0016`, and converts `chr` through `u32::try_from` plus `char::from_u32`. |
| `src/ir.rs` | Verifies the static argument type and rejects non-`Str`/non-`Int` lowered arguments with `E0401`. |
| `src/codegen_c.rs` | Lowers both calls to C helpers and adds `vantyx_text_ord` / `vantyx_text_chr`, which reuse the existing UTF-8 decoder and encoder. |
| `tests/e2e.rs` | Four tests: round-trip across 1–4-byte scalars with evaluation order, `R0016` domain errors, static type/arity errors, and dynamic `R0005` checks. |
| `tests/native.rs` | Three tests: differential round-trip, differential domain errors with matching first error lines, and the `Any`/`E0401` boundary. |
| `tools/differential_fuzz.py` | The string shape now prints `ord`/`chr` round-trips for a generated scalar. |
| `docs/language_specification.md` | Documents both builtins, their errors, and native scalar conversion. |
| `docs/compiler_architecture.md` | Notes scalar conversion in the native guarantee list. |

### Runtime helpers

`vantyx_text_ord` counts decoded scalar values with the existing
`vantyx_utf8_char_len` and decodes with `vantyx_utf8_decode`, so the count in
the error message is a scalar count rather than a byte count.
`vantyx_text_chr` validates the range before calling `vantyx_utf8_encode` into
a five-byte buffer and copies the result with `vantyx_strdup`. Both report
through the existing `vantyx_rt_error` path, which flushes stdout and exits `2`.

## 5. Verification

Executed on 2026-11-28 in `/tmp/opencode/vantyx-core-trim` on
`vantyx-core-agent` with `CARGO_INCREMENTAL=0`:

| Command | Result |
| --- | --- |
| `cargo build` | clean |
| `cargo build --release` | clean |
| `cargo fmt --check --all` | clean |
| `cargo clippy --all-targets -- -D warnings` | clean |
| `cargo test --test e2e text_ord_chr` | 4 passed |
| `cargo test --test native text_ord_chr` | 2 passed |
| `cargo test --test native any_ord_chr` | 1 passed |
| `cargo test` | 955 passed (461 library unit + 15 CLI unit + 56 AI integration + 194 e2e + 229 native) |
| `VANTYX_CC=gcc cargo test --test native` | 229 passed |
| Sanitized native suite (`ASAN_OPTIONS=detect_leaks=0:abort_on_error=1`, `UBSAN_OPTIONS=halt_on_error=1`, `VANTYX_CC=tools/clang-sanitize.sh`) | 229 passed |
| All five `examples/*.vtx` interpreter vs native | byte-identical output |
| `python3 tools/test_differential_fuzz.py` | 9 tests passed |
| `python3 tools/differential_fuzz.py --iterations 100 --seed 1` | 100/100 agree |
| `python3 tools/fuzz_smoke.py --binary target/debug/vantyx` | OK |
| `python3 tools/check_links.py` | 136 links in 232 Markdown files resolve |

Manual probes additionally confirmed 1-, 2-, 3-, and 4-byte scalars, the
`chr(ord(x))` round-trip, empty and multi-scalar `ord` failures, NUL, negative,
surrogate, and out-of-range `chr` failures with identical interpreter/native
diagnostics, and side-effecting argument order.

## 6. Security and memory

- `ord` performs a bounded scan of an already-valid UTF-8 string and allocates
  nothing.
- `chr` writes at most four bytes into a fixed five-byte stack buffer and then
  allocates one string through the existing allocator. The NUL and range checks
  happen before encoding, so `vantyx_utf8_encode` never receives an invalid
  scalar and a NUL cannot enter a native string through this builtin.
- Error messages use fixed 160-byte buffers and bounded conversions
  (`%zu`, `%lld`), so no user-controlled length reaches the format string.
- Native strings remain intentionally leaked in v0.1; T-148 adds no
  reclamation path and claims none.
- No new libc surface, file I/O, process invocation, or unsafe Rust was added.
- The interpreter uses Rust's `char` guarantees, so surrogate code points
  cannot exist as values; `chr(0)` is rejected explicitly so both engines agree
  even though the interpreter could otherwise represent an embedded NUL.

## 7. Shared-file proposals (not applied)

The protected status files still end at the pre-T-128 baseline. The integration
coordinator should add, after applying the T-128 through T-147 proposals:

- `TASKS.md`: a T-148 entry, "Unicode scalar conversion builtins (`ord` and
  `chr`)", with acceptance criteria for 1–4-byte scalars, round-trips, empty and
  multi-scalar `ord` errors, negative/surrogate/out-of-range `chr` errors,
  static typing, dynamic `R0005`, evaluation order, native parity, and the
  `Any`/`E0401` boundary; evidence is §5 and the commit hash after publication.
- `PROJECT_STATUS.md`: update the verified baseline from 948 to 955 tests
  (461 library unit + 15 CLI unit + 56 AI integration + 194 e2e + 229 native),
  add `ord`/`chr` to the text builtin summary, and keep case conversion,
  normalization, locale handling, and grapheme-cluster APIs in the gaps list.
- `AGENTS.md`: update the baseline test counts and the native support/rejection
  bullets the same way.
- `ROADMAP.md` / `TASK_QUEUE.md`: record scalar conversion as complete under the
  standard-library item; leave case conversion, normalization, graphemes, and
  `Result`-based errors as remaining text work.

## 8. Platform and performance

- The change uses the existing C11 backend and libc-only runtime. It adds no
  platform-specific API and was built and tested on Linux only, so Windows and
  macOS verification is not claimed.
- No performance claim is made. `ord` is a single linear scan over a one-scalar
  string in the accepted case; `chr` allocates one string. No benchmark was run
  because this is a feature-coverage change, not an optimization.

## 9. Remaining work

- Case conversion, normalization, locale handling, grapheme clusters, and a
  distinct `char` type are not implemented.
- Dynamic `Any` arguments remain interpreter-only.
- The standard library still has no recoverable `Result`-based text errors.
