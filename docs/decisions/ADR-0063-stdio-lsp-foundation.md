# ADR-0063 — Single-buffer stdio language server

- Status: Accepted
- Date: 2026-11-29
- Owners: Agent 03 (tooling)
- Related: ADR-0013 (REPL), ADR-0015 (AI host boundary), ADR-0037 (lints),
  ADR-0061 (formatter)

## Context

Vantyx had no editor integration. The tooling audit found that a full LSP
implementation built on a third-party framework would violate the zero
third-party Rust dependency policy without an ADR, while an empty scaffold
would be worse than no server because it would advertise capabilities that do
not work. The existing lexer, parser, checker, formatter, linter, and strict
JSON implementation already provide the pieces needed for a useful first
server.

## Decision

Implement `vantyx lsp` as a dependency-free, single-buffer JSON-RPC server over
stdio with:

- full-document synchronization;
- compiler and lint diagnostics;
- formatter-backed full-document formatting;
- document symbols for top-level declarations;
- completion for keywords, builtins, declarations, and buffer identifiers;
- hover for builtins and top-level declarations;
- go-to-definition for top-level declarations;
- normal `initialize`/`shutdown`/`exit` lifecycle.

The server reuses `src/ai/json.rs`, `src/lexer.rs`, `src/parser.rs`,
`src/checker.rs`, `src/fmt.rs`, and `src/lint.rs`. It adds no network access,
no file loading, and no third-party crate. It suppresses `E0510` because a
single unsaved buffer cannot use the module loader.

## Consequences

- Editors get working diagnostics, formatting, symbols, completion, hover, and
  definition without an extension or dependency.
- Positions are UTF-16, matching the LSP default.
- Imported modules, semantic tokens, incremental sync, workspace folders, and
  cross-file navigation remain unsupported and are documented as limits.
  References and rename were added later by ADR-0065.
- The server is not a sandbox and trusts the editor's protocol messages. It
  does not execute Vantyx programs.
- Future work can add incremental sync, references, rename, semantic tokens,
  and module-aware diagnostics without changing the command or protocol
  boundary.

## Alternatives considered

- **Third-party LSP framework:** rejected under the dependency policy; the
  project would need an ADR, supply-chain review, and a larger binary.
- **AST reprinting server:** rejected because the formatter is token-aware and
  line-preserving, and reprinting would risk comments and strings.
- **Empty capability scaffold:** rejected because it would mislead editors and
  users; the server either implements a capability or omits it.
- **Project-aware server first:** deferred because module loading, workspace
  configuration, and cache invalidation need a separate design; single-buffer
  support is useful immediately and has a clear boundary.

## Verification

`cargo test --lib lsp::` (16 tests) and `cargo test --test lsp` (3 end-to-end
tests) pass on 2026-11-29. The full suite is recorded in `TASKS.md` T-137.
