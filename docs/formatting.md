# Formatting

`vantyx fmt` is a dependency-free, token-aware formatter for Vantyx source
files. It normalizes indentation and spacing without reflowing lines or
rewriting token text, so comments, string literals, Unicode, and numeric
spellings are preserved byte for byte.

```sh
vantyx fmt examples/hello.vtx             # print one formatted file
vantyx fmt - < examples/hello.vtx         # read standard input
vantyx fmt --write src/main.vtx lib.vtx   # rewrite files in place
vantyx fmt --check src/main.vtx           # exit 1 if anything would change
```

`--check` and `--write` may be combined with several files. Formatting several
files to standard output without one of those flags is a usage error (`64`),
because the output would be ambiguous. `--write` cannot rewrite standard input.

## Guarantees

- **Syntax first.** The formatter lexes and parses the entire input. A syntax
  error prints the normal compiler diagnostic and produces no formatted output.
  The source file is not touched.
- **Deterministic and idempotent.** The same input always produces the same
  output, and formatting formatted output is a no-op. Both properties are
  tested over complete programs and every example.
- **Comments and strings are preserved.** Comment text, including trailing
  comments, is copied from the original line. String contents are never
  rewritten. A `#` inside a string is not treated as a comment.
- **Unicode is preserved.** Identifiers, string contents, and comments are
  copied as UTF-8; a leading BOM is kept.
- **No semantic reflow.** Line breaks are preserved. A one-line expression
  stays on one line, and a multi-line list, map, or call stays multi-line.
  Indentation inside brackets is recomputed from the bracket stack, so flat or
  over-indented continuation lines are repaired without joining them.
- **Block structure comes from the lexer.** `Indent`/`Dedent` tokens determine
  block depth, so nested functions, `if`/`elif`/`else`, loops, `match` arms,
  structs, and enums are indented consistently with four spaces per level.
- **Named arguments stay compact.** `Point(x=1, y=2)` keeps the spelling used
  throughout the language documentation, while assignments format as
  `x = 1`.

## What it changes

- Indentation becomes four spaces per block level.
- Lines inside brackets are aligned one level past the line that opened the
  bracket group. Multiple brackets opened on one line add one level, not one
  per delimiter.
- Runs of more than two blank lines collapse to two; leading blank lines are
  removed; the output ends with one newline.
- Trailing whitespace is removed, CRLF becomes LF, and spacing around
  operators, commas, colons, and call parentheses is normalized.
- A comment on its own line keeps its text and receives the indentation of the
  surrounding block.
- A trailing comment is separated from code by two spaces.

## What it does not do

- It does not wrap long lines, sort imports, reorder declarations, rename
  anything, or apply lint fixes.
- It does not format a syntactically valid program that the type checker would
  reject differently from a valid one; formatting is a syntax-level operation.
- It does not resolve modules. Formatting an entry file does not format its
  imports; pass each file explicitly.
- It does not preserve unusual spacing inside a line beyond token boundaries.
  String contents, comments, and token spellings are the only exact-preserved
  regions.
- It does not support configuration files or alternate styles yet.

## Implementation

`src/fmt.rs` builds a line table from the original source and assigns lexer
tokens to lines. It renders each line from the tokens' source spans, computes
block depth from `Indent`/`Dedent`, and recomputes continuation depth from a
bracket stack. Because the lexer discards comments, comments are recovered by
scanning each raw line for the first `#` outside a string literal. This keeps
the formatter independent of parser AST details while still being token-aware.

`--write` uses a same-directory temporary file and an atomic rename on Unix,
copies the original permission bits, and refuses symbolic links. On other
platforms it writes the file directly after the same checks.

## Exit codes

| Code | Meaning |
| --- | --- |
| `0` | Formatted, written, or already formatted |
| `1` | Syntax error, I/O error, or `--check` found a difference |
| `64` | Invalid usage |

See [ADR-0061](decisions/ADR-0061-token-aware-formatter.md).
