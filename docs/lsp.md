# Language server (tooling)

`vantyx lsp` starts a dependency-free Language Server Protocol server over
stdin/stdout. It is a single-buffer server: it keeps the text sent by the
editor, compiles that buffer, and returns diagnostics and edits. It does not
read project files, resolve imports, or navigate across modules.

## Protocol

- JSON-RPC 2.0 with `Content-Length` framing.
- Positions use UTF-16 code units, the LSP default.
- Messages are capped at 16 MiB; diagnostics are capped at 100 per update.
- Protocol output goes to stdout. Server failures go to stderr.
- `vantyx lsp --help` prints the command summary.

## Implemented

| Capability | Behavior |
| --- | --- |
| `initialize` / `initialized` | Advertises full-document sync, hover, definition, completion, document symbols, and formatting |
| `textDocument/didOpen` | Stores the buffer and publishes diagnostics |
| `textDocument/didChange` | Replaces the full buffer and republishes diagnostics |
| `textDocument/didClose` | Drops the buffer and clears its diagnostics |
| `textDocument/publishDiagnostics` | Compiler errors/warnings plus `L0001`–`L0008` lint warnings |
| `textDocument/formatting` | One full-document edit from the native formatter, or `null` on invalid syntax |
| `textDocument/documentSymbol` | Functions, structs, enums, imports, and top-level bindings with children |
| `textDocument/completion` | Keywords, builtins, top-level declarations, and identifiers in the buffer |
| `textDocument/hover` | Builtin description, function signature, struct fields, or enum variants |
| `textDocument/definition` | Top-level functions, structs, enums, and bindings |
| `shutdown` / `exit` | Normal lifecycle; exit before shutdown returns status `1` |

`E0510` ("imports are only supported when compiling a file") is suppressed in
editor diagnostics because this server compiles one unsaved buffer and cannot
run the module loader. Use `vantyx check` or `vantyx run` on a project for
cross-file diagnostics.

## Not implemented

- References, rename, semantic tokens, folding ranges, inlay hints
- Incremental text synchronization
- Workspace folders, configuration, or cross-file navigation
- Import resolution, project manifests, or build integration
- Editor extensions or marketplace packaging
- Authentication, sandboxing, or multi-client sessions

The server is a development aid, not a security boundary. It trusts the editor
to send well-formed LSP messages and does not execute Vantyx programs.

## Editor setup

Any LSP client that can launch a stdio server can use `vantyx lsp`. For
example, Neovim's built-in client:

```lua
vim.lsp.start({
  name = "vantyx",
  cmd = { "vantyx", "lsp" },
  root_dir = vim.fn.getcwd(),
})
```

The binary must be on `PATH` or the command must use an absolute path. No
Vantyx-specific extension is required for diagnostics, formatting, completion,
hover, or definition.

## Implementation

- `src/lsp.rs`: framing, JSON-RPC dispatch, document state, position mapping,
  diagnostics, symbols, completion, hover, and definition.
- Reuses `src/ai/json.rs` for strict JSON parsing/serialization, the existing
  lexer/parser/checker, `src/fmt.rs`, and `src/lint.rs`.
- Adds no third-party dependency and no network access.
- Unit tests cover UTF-16 positions, framing, formatting, diagnostics, symbols,
  completion, hover, definition, and lifecycle.
- `tests/lsp.rs` has three tests that start the real binary and exercise
  initialize, didOpen diagnostics, formatting, document symbols, completion,
  hover, definition, didChange, didClose, shutdown, exit, and exit before
  shutdown returning status `1`.

## Verification

```sh
cargo test --lib lsp::
cargo test --test lsp
```

Both pass on 2026-11-29. See [ADR-0063](decisions/ADR-0063-stdio-lsp-foundation.md)
for the scope decision.
