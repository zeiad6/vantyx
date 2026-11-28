# ADR-0028 — UTF-8 text builtins

- Status: Accepted
- Date: 2026-11-24
- Supersedes: none
- Related: ADR-0007 (zero dependencies), ADR-0026 (basic file I/O),
  ADR-0027 (directory operations), `docs/language_specification.md`

## Context

Vantyx strings support indexing, iteration, concatenation, `len`, and
`contains`, but there was no way to split text into fields, join fields back
together, trim surrounding whitespace, test prefixes or suffixes, or replace
substrings. Those operations are routine in scripts that process configuration,
logs, generated text, and command output, and forcing them into the Rust host
keeps ordinary text processing out of the language.

The alternatives were:

1. Wait for a module system with a full text library, pattern types, and
   `Result`-based errors. Better long-term organization, but it leaves the
   language unable to perform basic text processing indefinitely.
2. Add regular expressions, Unicode case mapping, normalization, and grapheme
   segmentation immediately. These require large tables or third-party
   dependencies and a much larger semantic contract.
3. Add a small, explicit set of global string builtins with precisely defined
   UTF-8 semantics, following the existing builtin and error model.

## Decision

Add six synchronous builtins:

| Builtin | Signature | Behavior |
| --- | --- | --- |
| `split` | `(Str, Str) -> List[Str]` | Split on a literal separator |
| `join` | `(List[Str], Str) -> Str` | Join parts with a separator |
| `trim` | `(Str) -> Str` | Remove leading and trailing Unicode `White_Space` |
| `starts_with` | `(Str, Str) -> Bool` | Prefix test |
| `ends_with` | `(Str, Str) -> Bool` | Suffix test |
| `replace` | `(Str, Str, Str) -> Str` | Replace every non-overlapping match |

1. **No new syntax or module.** They are statically known builtin names and
   cannot be shadowed, like the file and directory builtins.
2. **`split` is literal and lossless.** A non-empty separator is matched by its
   UTF-8 bytes. Empty fields are preserved, so `split("a,,b", ",")` returns
   `["a", "", "b"]` and `split("", ",")` returns `[""]`. An empty separator
   splits into individual Unicode scalar values, so `split("aéb", "")` returns
   `["a", "é", "b"]` without empty leading or trailing elements.
3. **`join` requires `List[Str]`.** An empty list produces the empty string.
   Other element types are a checker error when statically known and a runtime
   `R0005` type error in the interpreter; the native backend rejects non-`Str`
   element types with `E0401`.
4. **`trim` uses the Unicode `White_Space` property exactly.** The set is
   U+0009–U+000D, U+0020, U+0085, U+00A0, U+1680, U+2000–U+200A, U+2028,
   U+2029, U+202F, U+205F, and U+3000. Characters such as U+200B (zero-width
   space) and U+001C–U+001F are not trimmed. Both engines share the same
   explicit table rather than relying on host-language whitespace definitions.
5. **Prefix and suffix tests are byte-exact.** An empty affix is always true.
   There is no case folding or normalization.
6. **`replace` is left-to-right and non-overlapping.** The replacement text is
   not rescanned. An empty pattern is rejected with the new `R0016` invalid
   builtin argument error rather than silently inserting text at every
   boundary. Replacing with an empty string deletes matches.
7. **Evaluation order is left to right.** Multi-argument builtins are emitted as
   GNU C statement expressions that bind each argument in source order before
   the call, matching the interpreter.
8. **Fatal errors and no sandbox.** Text builtins do not touch the filesystem.
   The only value error is the empty `replace` pattern. Type errors are
   checker diagnostics when static, `R0005` at dynamic interpreter boundaries,
   and `E0401` at the native boundary.
9. **No dependency and no new limit.** The native helpers use only libc string
   and memory functions plus the existing UTF-8 helpers. Results are bounded by
   available memory; `split`, `join`, and `replace` can allocate proportional
   to their input and output sizes. No arbitrary size cap is introduced.

## Consequences

Positive:

- Scripts can parse delimited text, assemble output, trim fields, test affixes,
  and substitute substrings in both engines.
- Empty fields, empty separators, and Unicode whitespace have explicit,
  tested behavior instead of host-dependent defaults.
- The native implementation validates the same UTF-8 strings it already
  guarantees and adds no dependency.

Negative:

- There is no regular-expression engine, case conversion, Unicode
  normalization, grapheme-cluster segmentation, or locale awareness.
- `split("", "")` returns an empty list rather than a list of one empty string;
  this is a deliberate consequence of scalar-value splitting.
- `trim` operates on code points, not grapheme clusters, and does not trim
  zero-width or format characters.
- `replace` cannot express an empty pattern. Callers that want insertion must
  split and join explicitly.
- Large splits or replacements can exhaust memory; there is no streaming text
  API or output-size cap.

## Verification

- `tests/e2e.rs`: round trip covering empty fields, trailing separators,
  Unicode scalar splitting, empty lists, Unicode whitespace, non-whitespace
  format characters, empty affixes, and non-overlapping replacement; static
  type errors; fatal `R0016` for an empty replacement pattern.
- `tests/native.rs`: the same round trip and error under both engines, plus a
  left-to-right argument-evaluation test using side-effecting calls.
- The native text tests pass under `-fsanitize=address,undefined` with leak
  detection disabled for intentional v0.1 leaks.
- Full gate and test counts are recorded in `TASKS.md` and `PROJECT_STATUS.md`.

## Amendment (T-129, 2026-11-28)

Adds two builtins to the same family:

| Builtin | Signature | Behavior |
| --- | --- | --- |
| `trim_start` | `(Str) -> Str` | Remove leading Unicode `White_Space` only |
| `trim_end` | `(Str) -> Str` | Remove trailing Unicode `White_Space` only |

- They remove exactly the same Unicode `White_Space` set as `trim`, from only
  the leading or trailing end. Neither removes zero-width or format
  characters. `trim(text)` produces the same result as
  `trim_end(trim_start(text))`; both new builtins produce text identical to
  the input when there is nothing to remove.
- They are implemented in the checker builtin table, typed IR lowering
  (`Str` required, otherwise `E0401`), the interpreter, and native C helpers
  that share the existing explicit whitespace table. There is no new syntax,
  dependency, error code, or size limit.
- The native helpers avoid allocating when no characters are removed; otherwise
  they allocate one result proportional to the retained text, like `trim`.
- Verification extends the text round trip in `tests/e2e.rs` and
  `tests/native.rs` with leading/trailing Unicode whitespace, mixed ASCII and
  Unicode whitespace, zero-width characters, all-whitespace, and empty strings,
  plus static and dynamic non-`Str` argument diagnostics for both names.

## Amendment (T-132, 2026-11-28)

Adds one builtin to the same family:

| Builtin | Signature | Behavior |
| --- | --- | --- |
| `repeat` | `(Str, Int) -> Str` | Concatenate `count` copies of the text |

- `count <= 0` and an empty text produce `""`. A count of `1` produces text
  identical to the input.
- The result is checked before allocation: when the byte length of the result
  cannot be represented in a native `size_t` or a Rust `usize`, the call raises
  `R0016` with the message `` `repeat` result is too large `` instead of
  overflowing or hitting the generic allocation-overflow diagnostic. Results
  are otherwise bounded by available memory, like `split`, `join`, and
  `replace`.
- The checker requires `Str` and `Int` arguments and reports `E0301` with the
  argument role; wrong arity is `E0302`; a dynamically typed `Any` value of the
  wrong type raises `R0005` at runtime. The native backend requires statically
  known `Str` and `Int` arguments and rejects `Any` with `E0401`.
- Arguments are evaluated once, left to right; the native lowering binds the
  text and count into typed temporaries before calling the helper.
- The native helper returns the input pointer for a count of `1` and a shared
  empty string for a non-positive count or empty input, and otherwise allocates
  one result of `length * count` bytes.
- Verification adds interpreter boundary, overflow, static type/arity, and
  dynamic `Any` tests; native differential boundary and overflow tests; a
  native `E0401` rejection test; and `repeat` coverage in the left-to-right
  argument-evaluation differential test.

## Amendment (T-133, 2026-11-28)

Adds one builtin to the same family:

| Builtin | Signature | Behavior |
| --- | --- | --- |
| `lines` | `(Str) -> List[Str]` | Split text into lines using Rust `str::lines` rules |

- Lines end at `\n` or `\r\n`: one `\r` immediately before a `\n` is removed.
  A lone `\r` is not a terminator and stays in the line.
- A trailing newline does not add a final empty element. An empty input yields
  `[]`; `"\n"` yields `[""]`; `"a\n\n"` yields `["a", ""]`; and `"a\r\nb"`
  yields `["a", "b"]`. `lines(text)` is not the same as `split(text, "\n")`,
  which preserves every empty field.
- The checker requires one `Str` argument and returns `List[Str]`; a static
  non-`Str` argument is `E0301`, wrong arity is `E0302`, a dynamically typed
  `Any` value of the wrong type raises `R0005`, and the native backend rejects
  a non-`Str` or `Any` argument with `E0401`.
- The interpreter uses `str::lines`; the native helper scans with `memchr`,
  strips the optional `\r`, copies each line, and builds a `List[Str]` with the
  standard list runtime. Both engines preserve arbitrary UTF-8 content.
- The result allocates one list plus one copied string per line, proportional
  to the input size. There is no streaming API or output cap; native allocation
  failure terminates with exit 2.
- Verification adds interpreter boundary, static type, and dynamic `Any`
  tests; native differential boundary and `E0401` tests; and `lines` coverage
  in the differential fuzz text generator.

## Amendment (T-134, 2026-11-28)

Adds one builtin to the same family:

| Builtin | Signature | Behavior |
| --- | --- | --- |
| `index_of` | `(Str, Str) -> Int` | Zero-based Unicode scalar index of the first occurrence, or `-1` |

- An empty needle matches at index `0`. A needle longer than the text, or one
  that does not occur, returns `-1`.
- The result is a Unicode scalar index, consistent with `len(Str)` and `s[i]`,
  not a byte offset. The search is byte-exact and performs no normalization.
- The checker requires two `Str` arguments and returns `Int`; static non-`Str`
  arguments are `E0301` with the text/needle role, wrong arity is `E0302`, a
  dynamically typed `Any` value of the wrong type raises `R0005`, and the
  native backend rejects non-`Str` or `Any` arguments with `E0401`.
- The interpreter uses `str::find` and counts the Unicode scalars before the
  byte match. The native helper uses `strstr` and the shared UTF-8 scalar
  length table; a valid UTF-8 needle can only match at a scalar boundary.
- The builtin allocates no result string and adds no error code. Arguments are
  evaluated once, left to right.
- Verification adds interpreter boundary, static type, and dynamic `Any`
  tests; native differential boundary and `E0401` tests; and `index_of`
  coverage in the differential fuzz text generator and string program.

## Amendment (T-142, 2026-11-28)

Adds one builtin to the same family:

| Builtin | Signature | Behavior |
| --- | --- | --- |
| `split_whitespace` | `(Str) -> List[Str]` | Split on runs of Unicode `White_Space` |

- It uses exactly the same explicit Unicode `White_Space` table as `trim`,
  `trim_start`, and `trim_end`: U+0009–U+000D, U+0020, U+0085, U+00A0,
  U+1680, U+2000–U+200A, U+2028, U+2029, U+202F, U+205F, and U+3000.
  Zero-width and format characters such as U+200B stay inside their field.
- Leading, trailing, and repeated whitespace produce no empty fields, so an
  empty or all-whitespace input yields `[]` and `split_whitespace(" a  b ")`
  yields `["a", "b"]`. This differs from `split(text, " ")`, which preserves
  empty fields.
- The checker requires one `Str` argument and returns `List[Str]`; a static
  non-`Str` argument is `E0301`, wrong arity is `E0302`, a dynamically typed
  `Any` value of the wrong type raises `R0005`, and the native backend rejects
  `Any` or non-`Str` arguments with `E0401`.
- The interpreter uses `str::split_whitespace`. The native helper scans with
  the shared UTF-8 decoder and whitespace table and allocates one string per
  field, proportional to the input size; it adds no error code or size limit.
- Verification adds interpreter boundary, static type, and dynamic `Any`
  tests; native differential boundary, evaluation-order, and `E0401` tests;
  and `split_whitespace` coverage in the differential fuzz string program.

## Amendment (T-148, 2026-11-28)

Adds Unicode scalar conversion to the same family:

| Builtin | Signature | Behavior |
| --- | --- | --- |
| `ord` | `(Str) -> Int` | Numeric value of a one-scalar string |
| `chr` | `(Int) -> Str` | One-scalar string for a non-NUL Unicode scalar value |

- `ord` requires exactly one Unicode scalar value. Empty text and text with two
  or more scalar values raise `R0016` with the scalar count. It counts scalar
  values, not bytes or grapheme clusters.
- `chr` accepts `1..=0x10FFFF` excluding the surrogate range
  `0xD800..=0xDFFF`. NUL, negative values, surrogates, and values above
  `0x10FFFF` raise `R0016`. NUL is rejected because native strings are
  NUL-terminated and the language has no embedded-NUL representation.
- `chr(ord(text)) == text` and `ord(chr(code)) == code` for every accepted
  value. There is no `char` type; a one-scalar value is still a `Str`.
- The checker types the two calls as `Str -> Int` and `Int -> Str`; a static
  type mismatch is `E0301`, wrong arity is `E0302`, and a dynamic `Any` value
  of the wrong type raises `R0005`. The native backend rejects `Any` or
  non-`Str`/non-`Int` arguments with `E0401`.
- The interpreter uses Rust `char` guarantees for both directions. Native
  helpers count decoded scalar values and encode through the shared UTF-8
  encoder; `ord` allocates nothing and `chr` allocates one string.
- Verification adds interpreter round-trip, domain-error, static-type, and
  dynamic-`Any` tests; native differential round-trip and domain-error tests;
  an `Any`/`E0401` boundary test; and `ord`/`chr` coverage in the differential
  fuzz string program.
