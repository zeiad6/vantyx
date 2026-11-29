# ADR-0065 — Conservative lexical references and rename in the LSP

- Status: Accepted
- Date: 2026-11-29
- Owners: Agent 03 (tooling)
- Related: ADR-0063 (stdio language server), ADR-0037 (lints), ADR-0061
  (formatter)

## Context

The single-buffer language server (ADR-0063) provided diagnostics, formatting,
symbols, completion, hover, and definition, but no references or rename. A
naive implementation would search for the identifier text and replace every
occurrence. That is unsafe: Vantyx allows nested bindings, and a local variable
or parameter can shadow a top-level function, struct, enum, or variant. A
text-only rename would silently change the wrong binding.

The checker already resolves scopes internally, but it does not expose a stable
binding map that tooling can reuse. Exposing that map would couple the editor
server to checker internals and would need a larger core-facing API change.

## Decision

1. **Resolve bindings lexically in the tooling layer.** `src/lsp_resolve.rs`
   walks the parsed AST with a scope stack and records every binding and every
   identifier occurrence. It covers functions, structs, enums, enum variants,
   parameters, `let`/`var` bindings, `for` loop variables, and pattern
   bindings.
2. **Leave uncertain names unresolved.** Builtins, imported declarations,
   struct fields, named argument labels, and unknown names are recorded without
   a binding. References and rename return `null` rather than guessing.
3. **Separate type and value resolution.** Type annotations resolve only
   against top-level `struct` and `enum` declarations, so a parameter named
   `Point` cannot capture the `Point` in `p: Point`. Pattern variant names
   resolve against enum variants even when a local value shares the name.
4. **Rename is deliberately conservative.** A new name must be a valid ASCII
   Vantyx identifier, must not be a keyword, a builtin function, or a reserved
   type name (`Int`, `Float`, `Bool`, `Str`, `Unit`, `Any`, `List`, `Map`), and
   must not be used by any other binding anywhere in the file. The last rule refuses some safe
   renames in disjoint scopes; that is preferable to a wrong edit. The server
   never renames across files.
5. **Implement `textDocument/references`, `textDocument/prepareRename`, and
   `textDocument/rename`.** References honor `includeDeclaration`. Rename
   returns one `WorkspaceEdit` with edits sorted by source position. The
   capability advertises `prepareProvider`.

## Consequences

- Editors get useful references and rename without a dependency, a checker API
  change, or a new protocol boundary.
- Shadowed bindings are preserved: renaming an outer local updates only its
  declaration and uses, not an inner binding with the same spelling.
- Rename can refuse a name that would be legal in a disjoint scope. Users can
  pick a different name; correctness is not traded for permissiveness.
- Cross-file rename, semantic tokens, incremental sync, workspace folders, and
  module-aware references remain unsupported.
- The resolver is a tooling approximation, not the semantic oracle. If it
  disagrees with the checker on invalid code, the checker still decides whether
  the program compiles.
- No third-party dependency and no network access are added.

## Alternatives considered

- **Text-only search and replace.** Rejected: it corrupts shadowed bindings and
  can rename fields or strings that happen to match.
- **Expose checker scopes through a new public API.** Deferred: it would add a
  core-facing interface and stability commitment for a feature that the AST
  walk can support conservatively today.
- **Rename only top-level declarations.** Rejected as unnecessarily narrow;
  parameters, locals, loop variables, and pattern bindings are common rename
  targets and the resolver already tracks their scopes.
- **Refuse every rename when any name repeats.** Rejected: the resolver can
  distinguish shadowed bindings, so references and renames work for the common
  case while still refusing new-name collisions.

## Verification

- `cargo test --lib lsp` — 35 passed (25 server and 10 resolver) on 2026-11-29.
- `cargo test --test lsp` — 4 passed, including references and rename over the
  real stdio server with a shadowed local.
- `cargo clippy --all-targets -- -D warnings` and `cargo fmt --check --all`
  pass on 2026-11-29.
- Resolver tests cover functions, parameters, locals, shadowing, `for` and
  `match` bindings, struct annotations and constructors, enum variants in
  patterns and calls, declaration exclusion, cursor lookup, and identifier
  validation.
