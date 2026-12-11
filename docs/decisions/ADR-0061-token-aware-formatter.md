# ADR-0061: Token-aware, line-preserving formatter

- Status: Accepted
- Date: 2026-11-28
- Related: T-019, T-128, ADR-0037

## Context

ADR-0037 deferred the formatter because the lexer discards comments. A
formatter that reprints from the AST would lose every comment, and a naive
whitespace rewriter could corrupt string literals, Unicode, or indentation that
carries block structure. Vantyx also has no lossless syntax tree (no comment or
trivia nodes), and adding one would touch the lexer, parser, and AST owned by
the language core.

The language is indentation-sensitive: leading spaces decide `Indent`/`Dedent`.
Any formatter must preserve the block structure the parser accepted, or it
changes program behavior.

## Decision

Add `src/fmt.rs` with a token-aware, line-preserving formatter and expose it as
`vantyx fmt`.

1. Lex and parse the entire source before producing output. A lexer or parser
   error renders the normal diagnostic and returns no formatted text. The
   formatter never panics on malformed input and never writes a partial file.
2. Build a line table from the original source. Assign each non-structural
   token to the line containing its start byte. Keep the original token text
   from its span; the formatter never synthesizes identifiers, literals, or
   operators.
3. Recover comments by scanning each raw line for the first `#` outside a
   string literal. Comments are copied verbatim, including trailing comments.
4. Compute block depth from `Indent`/`Dedent` tokens. Compute continuation
   depth from a bracket stack: all brackets opened on one line form one group,
   so `foo([` adds one level, and a closing line aligns with the line that
   opened its group.
5. Normalize spacing between adjacent tokens with a small classifier for
   operators, unary minus/not, calls, indexing, field access, colons, commas,
   and named arguments. Named arguments keep the documented compact
   `Point(x=1)` spelling; assignments keep `x = 1`.
6. Preserve line breaks. A one-line expression stays on one line and a
   multi-line list, map, call, or parameter list stays multi-line. This avoids
   reflowing strings and comments and makes idempotency straightforward.
7. Normalize a leading BOM (preserved), CRLF to LF, trailing whitespace,
   leading blank lines, and blank runs longer than two lines. Output ends with
   exactly one newline unless the input has no non-blank content.
8. Add `vantyx fmt` with `--check`/`-c`, `--write`/`-w`, standard input, and
   multi-file behavior. `--write` uses a same-directory temporary file and an
   atomic rename on Unix, copies permission bits, and refuses symbolic links.
   On other platforms it writes directly after the same checks.

## Consequences

- Comments, string contents, Unicode, and numeric spellings survive
  formatting. Behavior-preserving round trips are tested by running the
  original and formatted program and comparing output.
- The formatter does not need comment/trivia nodes and does not modify the
  core lexer, parser, AST, or checker.
- Formatting is conservative: it does not wrap long lines, sort imports,
  reorder declarations, resolve modules, or apply lint fixes.
- A line with multiple statements separated by semicolons (if the language
  ever allows them) would keep one line; the formatter does not split lines.
- A `#` inside an interpolated string expression is still inside the outer
  string token, so it is not treated as a comment. The lexer remains the
  authority for token boundaries.
- `--check` exits `1` when any file would change, which lets CI enforce a
  formatted tree without a separate diff tool.
- The formatter is a syntax-level tool. A syntactically valid program that the
  checker rejects is still formatted; formatting never implies type validity.

## Tests

- `src/fmt.rs` unit tests: spacing and indentation, comments/strings/Unicode,
  imports and numeric spelling, structs/enums/patterns/guards, unary operators,
  range patterns, multiline brackets, multiple brackets on one line, flat
  bracket continuation, named arguments versus assignment, CRLF/trailing
  whitespace, BOM, blank runs, idempotency on a complete program, invalid
  syntax, tab indentation, and a compile-and-run round trip.
- `tests/tooling.rs` CLI tests: stdout formatting, stdin with and without `-`,
  `--check`, `--write`, multi-file rules, usage errors, invalid syntax without
  writing, symlink refusal, permission preservation, and formatted output that
  still compiles and runs.
- All five examples pass `vantyx fmt --check`, and formatting each example is
  idempotent and preserves its output.

## Alternatives considered

1. **Print from the AST.** Rejected: comments are discarded by the lexer, and
   the AST does not retain blank lines or source spelling.
2. **Add comment/trivia tokens to the lexer and parser.** Rejected for this
   change: it modifies core-owned files and risks parser and diagnostic
   behavior. A token-aware line formatter delivers the useful result without
   that boundary change.
3. **Pure whitespace rewriting without the lexer.** Rejected: it would treat
   `#` and spaces inside strings as syntax and could corrupt source.
4. **Reflow and wrap lines.** Rejected: it would need string-width and comment
   layout rules, and the conservative policy is easier to prove idempotent.
