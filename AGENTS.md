# Vantyx — repository rules for autonomous agents

Vantyx is a gradual-typing language implemented in Rust with a tree-walking
interpreter, a native GNU C11 backend, and a dependency-free AI host toolkit.
Repository codename: RustZ.

## Non-negotiable rules

1. **The interpreter is the semantic oracle.** Native behavior must match it.
   Prove changes with differential tests in `tests/native.rs` (exit code and
   stdout).
2. **Never silently miscompile.** Unsupported native constructs must be
   rejected with `E0401` and a concrete help message.
3. **Zero third-party Rust dependencies.** Adding one requires an ADR. The
   native backend links only libc/libm and invokes the system C compiler. The
   AI host uses `std` plus an explicit HTTP/subprocess boundary (ADR-0015).
4. **Update status in the same change.** Any task that changes behavior must
   update `TASKS.md` and `PROJECT_STATUS.md`, and the language specification or
   ADR if semantics changed. `VERIFIED` requires an observed command and date.
5. **Do not claim performance without measurements.** Record methodology and
   raw results under `benchmarks/results/`.
6. **Preserve working systems.** Inspect first, make the smallest effective
   change, run the full suite, and do not delete user work.
7. **No destructive Git operations.** Do not force push, rewrite history, or
   commit unless explicitly authorized.
8. **Document limits honestly.** Most native allocations are intentionally leaked
   in v0.1, except nested display temporaries (ADR-0054) and top-level `print`
   renderings for statically owned types (T-121); there is no general
   reclamation, cycle collector, or sandbox. ADR-0056 stages native reclamation;
   Stage 1 is implemented by T-122 (ownership facts, no codegen change) and Stage 2 is partially implemented by T-121; no escape-analysis/arena/refcount/GC stage is implemented.

## Verification commands

Run before reporting completion:

```sh
cargo build
cargo build --release
cargo clippy --all-targets -- -D warnings
cargo test
python3 tools/test_differential_fuzz.py
python3 tools/differential_fuzz.py --iterations 100 --seed 1
for f in examples/*.vtx; do ./target/debug/vantyx run "$f"; done
```

Native tests require `clang` (or `VANTYX_CC`) and skip when unavailable;
the differential fuzzer skips the same way.
Optional, when the change touches parsing, diagnostics, or performance:

```sh
python3 tools/fuzz_smoke.py --binary target/debug/vantyx
python3 benchmarks/run.py --reps 5
```

Native generated programs can be checked under AddressSanitizer and
UndefinedBehaviorSanitizer with the wrapper used by CI (leak detection is
disabled because v0.1 leaks native allocations intentionally):

```sh
ASAN_OPTIONS=detect_leaks=0:abort_on_error=1 \
UBSAN_OPTIONS=halt_on_error=1:print_stacktrace=1 \
VANTYX_CC="$PWD/tools/clang-sanitize.sh" cargo test --test native
```

## Architecture map

| Path | Responsibility |
| --- | --- |
| `src/lexer.rs` | Indentation-aware lexer; spans; non-panicking recovery |
| `src/parser.rs` | Recursive-descent/Pratt parser; import syntax; depth guards |
| `src/module.rs` | File-based module loader, path confinement, cycles, declaration flattening |
| `src/checker.rs` | Scopes, gradual typing, enums, exhaustiveness, reachability-aware return checking |
| `src/interp.rs` | Reference tree-walking runtime |
| `src/lint.rs` | Read-only static lints over the checked AST (`L0001`–`L0008`, ADR-0037) |
| `src/fmt.rs` | Token-aware, line-preserving formatter (ADR-0061) |
| `src/project.rs` | Strict local project manifest and scaffolding (ADR-0062) |
| `src/test_runner.rs` | File-based test discovery, process-isolated execution, and safe `target/` cleaning (ADR-0064) |
| `src/lsp.rs` | Dependency-free stdio language server (ADR-0063) |
| `src/lsp_resolve.rs` | Conservative lexical binding resolution for LSP references and rename (ADR-0065) |
| `src/copy_tree.rs` | Recursive directory copy, source containment, entry/depth caps (ADR-0034) |
| `src/glob.rs` | Lexical glob parser, matcher, and bounded walk (ADR-0033) |
| `src/ir.rs` | Typed, backend-neutral IR; `E0401` boundary |
| `src/codegen_c.rs` | GNU C11 backend and runtime helpers |
| `src/repl.rs` | Zero-dependency REPL editor, history, and completion (ADR-0013) |
| `src/ai/` | Dependency-free AI host: JSON, providers, schema, extraction, tools, agents, BM25/vector retrieval, RAG ingestion/search/evaluation, HTTP |
| `src/ai_cli.rs` | `vantyx ai` commands |
| `src/types.rs` | Semantic types and type-expression resolution |
| `src/value.rs` | Interpreter values, display, equality |
| `tests/e2e.rs` | Language-level end-to-end tests |
| `tests/native.rs` | Differential interpreter vs native tests |
| `tests/ai.rs` | Offline AI CLI and loopback HTTP integration tests |

## Current verified baseline (2026-11-29)

- Public repository: https://github.com/zeiad6/vantyx (MIT; renamed from
  `zeiad6/auren`; CI run 45365926013 green on `e3d8bdd` with 457 tests; a clean
  clone of the rewritten history passed 457 tests; CI run 45488725812 passed
  on `4982ab3` with 581 tests after run 45488152955 failed only a nonportable
  hard-link test that `4982ab3` fixed; the status documentation commit
  `0491c63` also passed run 45489360135; run 45493833079 passed on `a4fe86b`
  with 584 tests, run 45496041422 passed on `5e1092f` with 613 tests, and run
  45499019615 passed on `53a8b82` with the expanded fuzzer, and run
  45503321172 passed on `66b4efc` with T-075, run 45504177763 passed on
  `de0bac7` with the rustfmt gate, run 45507195701 passed on `1aba7ba`
  with T-077, and run 45920832199 passed on `33c966e` with T-078–T-100 and the
  skill validator, run 45923211883 passed on `c54c61c` with T-101, run
  45923860569 passed on `5d5655b`, T-102 label-stratified splits are pushed
  in `a331f2d` with the 718-test gate and CI run 45925745650 green, T-103
  deterministic scalar-list sorting is pushed in `46b7d54` with the 723-test
  gate and CI run 45928466694 green, T-104 call-site depth-limit
  diagnostics are pushed in `4269010` with the 723-test gate and CI run
  45933776137 green; the status sync `8805381` passed run 45934076343, and
  `61cb9be` passed run 45934367601; T-105 empty-list `join` inference is
  pushed in `779783c` with the 724-test gate and CI run 45936065460 green;
  the status sync `a9a6d1a` passed run 45936329476; T-106 empty-list
  `contains`/`push` inference is committed in `9e42a95` with the 726-test
  gate (CI pending); T-107 native `print` output-failure parity is committed
  in `9bb2353` with the 728-test gate (CI pending); T-108 native
  standard-descriptor sanitization is committed in `2104c55` with the 729-test
  gate (CI pending); T-109 module-graph file-cap boundary is committed in
  `bffe38f` with the 731-test gate (CI pending); T-110 CI sanitizer and fuzz
  smoke coverage is committed in `02cdf10` with the 731-test gate (CI
  pending); T-111 single-buffer native string construction is committed in
  `45c438b` with the 733-test gate (CI pending); T-112 single-buffer native
  collection and nominal display is committed in `8911235` with the
  734-test gate (CI pending); T-113 display-focused differential fuzz is
  committed in `d8a476d` with the 734-test gate (CI pending); T-114 nested
  native display-temporary reclamation is committed in `3617fe3` with the
  736-test gate (CI pending); T-115 map key removal is committed in `b6f3f11`
  with the 743-test gate (CI pending); T-116 atomic whole-file replacement adds
  `write_file_atomic` with the 754-test gate; commit `3e22628`; CI pending;
  T-117 list reversal adds `reverse` with the 759-test gate; commit `4108974`;
  CI pending; T-118 extends `L0003` to all-terminating `if`/`match` with the
  768-test gate; T-119 adds a bounded sanitized differential-fuzz step to CI;
  T-120 accepts ADR-0056, a staged native memory reclamation design with no
  runtime change; T-118/T-119/T-120 are committed in `d6d7b77`; T-121 reclaims
  top-level `print` renderings for statically owned types with the 770-test
  gate and a focused median peak-RSS reduction of 19,268 KiB → 8,296 KiB;
  commit `75fcc34`, status sync `69d5f00`; T-122 adds conservative ownership
  facts over typed IR with the 776-test gate; commit `6e58b37`; T-123 adds
  permanent runtime element, key, and value contracts that prevent
  wrong-typed writes through dynamic aliases, with the 783-test gate; T-124
  makes `build -o` refuse to overwrite the entry or a loaded module, with the
  784-test gate; T-125 accepts a leading UTF-8 BOM in entries, modules, and
  stdin; T-126 keys cycle conformance by expected type so a self-referential
  container cannot satisfy a mismatched recursive type; T-127 makes the test
  suites hermetic by keeping workspaces and child compiler temporaries under
  Cargo's target temp root, verified with an unwritable process temp directory;
  T-123–T-127 are committed in `f1dbe36`; CI pending. The
  2026-11-24 history correction replaced the placeholder contributor identity
  and moved the `v0.1.0` tag. The `vantyx-tooling-agent` branch adds T-128–T-140
  (formatter, lint rules `L0005`–`L0008`, REPL continuation, local projects,
  build-output guard, security audit, CI matrix, tooling benchmark, cross-agent
  integration review, single-buffer LSP, file-based test runner, and safe
  project cleaning, plus lexically resolved LSP references and conservative
  rename) with 1020 tests locally; those commits are not on `main` until the
  branch is merged.
- `cargo test`: 1020 passed (596 library unit + 18 CLI unit + 63 AI integration +
  145 e2e + 4 LSP integration + 166 native + 28 tooling); the full native suite
  also passes with `VANTYX_CC=gcc`.
  The e2e and native test helpers use Cargo's `CARGO_TARGET_TMPDIR` (override
  with `VANTYX_TEST_TMPDIR`) and set `TMPDIR`/`TMP`/`TEMP` on spawned `vantyx`
  commands, so a cleanup of the process temp directory cannot break the suite.
- Interpreter lists and maps enforce permanent element, key, and value
  contracts (T-123, ADR-0057): a successful `Any -> T` validation strengthens
  `Any` contracts recursively through nested containers, structs, and enum
  payloads, and `push`, list index assignment, and map key/value assignment
  raise `R0005` before mutation when a value does not conform. Fully dynamic
  `List[Any]`/`Map[Any, Any]` stay mutable; the native backend rejects those
  dynamic containers with `E0401`, so no native code changed.
- Clippy clean; `cargo fmt --check --all` clean; debug and release builds succeed.
- CI runs the native differential suite with generated programs compiled under
  AddressSanitizer and UndefinedBehaviorSanitizer via `tools/clang-sanitize.sh`
  (leak detection disabled because v0.1 native allocations are intentionally
  leaked), runs the bounded fuzz smoke (T-110), and runs a bounded 20-iteration
  sanitized differential fuzz on seed 1 (T-119).
- All five examples build and run natively with identical output.
- Native condition and short-circuit lowering match the interpreter:
  statement-expression conditions are parenthesized and `and`/`or` skip the
  right operand when the left decides the result (T-070/T-071, ADR-0036).
  `tools/differential_fuzz.py` found both defects and is part of the gate
  (T-072). It now generates twelve program shapes (scalars/control flow,
  collections, pattern matching, nested aliasing, typed functions, strings,
  numerics, result-enum `?` propagation, runtime-error agreement, loop-heavy
  control flow with `break`/`continue`, match statements, map iteration, early
  returns, and guard side effects added by T-077, global initialization order,
  and recursive/cyclic display with structural map keys added by T-113);
  180/180 cases agreed on each of seeds 1, 500, and 1000 with the original
  nine shapes, the tenth shape matched 20/20 generated programs on seeds 1–20,
  the full ten-shape run agreed 200/200 on seeds 1, 2, 3, 500, and 1000, and
  the twelve-shape run agreed 100/100 on seeds 1, 2, 3, and 500 after T-113.
  `--shrink` performs bounded line-oriented minimization, and
  `tools/test_differential_fuzz.py` covers the comparison and shrink logic
  with nine tests. The numeric and runtime-error
  shapes include accepted and rejected numeric-string conversions after T-078.
  Native `print` now evaluates every argument into a temporary before rendering
  and writing, and float `min`/`max` use one explicit tie/NaN rule in both
  engines (T-079, ADR-0039). Native `type` now evaluates its argument before
  yielding the type name, so calls, output, mutation, and runtime errors inside
  the argument match the interpreter (T-080); the fuzzer covers both the
  side-effecting success path and a failing argument. Native string `contains`
  binds both operands in source order so GCC and clang agree (T-081), and
  `Unit` equality and `Unit` interpolation still evaluate their expressions
  (T-082/T-083); the fuzzer covers all three. CI runs the self-tests,
  80 iterations on seed 1, the bounded fuzz smoke, and the native suite under
  AddressSanitizer and UndefinedBehaviorSanitizer (T-110).
- Tooling: `vantyx fmt` formats deterministically and idempotently, validates
  syntax first, preserves comments/strings/Unicode/imports, and supports
  `--check`/`--write`; `vantyx lint` reports `L0001` unused binding, `L0002`
  `var` never reassigned, `L0003` unreachable statement after direct
  terminators and all-terminating `if`/`match`, `L0004` unused parameter,
  `L0005` unused entry-file function, `L0006` constant condition, `L0007`
  unused loop variable, and `L0008` unused match binding, with compile errors
  still exiting `1` and lint-only findings exiting `0` (T-073, T-085, T-118,
  T-129, ADR-0037). `vantyx init`/`new` scaffold a strict local
  `vantyx.toml` project and `run`/`check`/`lint`/`build` accept a project
  directory (T-131, ADR-0062). `vantyx lsp` provides single-buffer diagnostics,
  formatting, document symbols, completion, hover, and definition over stdio
  (T-137, ADR-0063). The REPL continues unmatched brackets and block headers
  automatically (T-130). The checker no longer reports a false
  `E0309` for dead code after a reachable `return` (T-074, ADR-0037).
- Native support: scalars, strings, `List[T]`, `Map[K,V]` with a scalar-key
  hash index and `remove(map, key)` with insertion-order-preserving
  compaction and a key-snapshot `for k in map` (T-115), structs, enums, `match` with nested payload patterns, top-level
  or-patterns, integer range patterns and guards, calls and short-circuit
  expressions in `if`/`elif`/`while` conditions, statement-position result-enum
  `?` propagation, `range(...)` as a `List[Int]` value outside `for` loops
  (T-099), strict numeric-string conversion matching the interpreter
  (T-078), deterministic two-phase `print` evaluation and float `min`/`max`
  tie/NaN semantics (T-079, ADR-0039), argument evaluation in `type` (T-080),
  source-order evaluation of named constructor arguments (T-088), lexical
  function frames where a callee resolves names in its own frame and
  the top-level bindings, never caller locals (T-087, ADR-0040), matching
  first-line runtime diagnostics for float-to-int conversion, missing map keys,
  `range` limits, and file/directory failures, including Rust's `(os error N)`
  filesystem suffix and the shared glob parser wording (T-096, T-097),
  call-site `R0012` depth-limit locations that match the interpreter across
  modules (T-104), per-line `print` flushing with `R0013` output-failure parity
  and SIGPIPE ignored (T-107), startup replacement of closed standard
  descriptors 0–2 with `/dev/null` so closed-stdout behavior and descriptor
  numbering match Rust (T-108, ADR-0051), imported
  modules, basic
  UTF-8 file I/O with atomic whole-file replacement through a same-directory
  temporary file and rename (T-116), file metadata probes, single-level directory operations,
  recursive directory creation and symlink-safe removal, lexical glob
  expansion, rename and byte-preserving file copy, recursive directory copy,
  UTF-8 text builtins, lexical path builtins whose trailing-dot stem and
  extension behavior matches the interpreter (T-086), deterministic
  scalar-list sorting over a stable merge sort for `Int`/`Float`/`Str`/`Bool`
  (T-103, ADR-0050), `reverse(list)` returning a new shallow-copied list for
  any supported element type (T-117), checked arithmetic,
  bounds checks, structural equality.
- Native rejects: `Any`, `List[Any]`, `Map[Any,*]`, `Any` enum payloads,
  `match` on `Any`, dynamically typed file/atomic-write/directory/glob/recursive-copy/
  rename/copy/metadata/text/path arguments, tuple/float patterns, unannotated
  value-returning functions. Same-file `copy_file` targets are refused with
  `R0015` in both engines before the target is opened, including symlink and
  hard-link aliases (T-089).
- AI host support: offline mock/echo chat, OpenAI-compatible chat and model
  listing, streamed text chat with SSE and incremental HTTP/curl transport,
  strict JSON and JSON Schema subset, validated structured extraction with
  bounded repair, token estimates, budgets, embedding provider interface with
  batch limits, deterministic lexical hash embeddings and a bounded FIFO cache,
  OpenAI-compatible `/v1/embeddings`, in-memory vector index, BM25, local RAG
  ingestion/chunking/citations, lexical/semantic/hybrid retrieval, retrieval
  evaluation, typed tools with capabilities, bounded agents, redacted metrics,
  offline GGUF v2/v3 and Safetensors inspection with tensor-range validation,
  Safetensors shard-index aggregation with index/header cross-checks and
  per-shard SHA-256 provenance (T-091, ADR-0042), bounded JSONL dataset
  validation with sorted field/type summaries and a streamed SHA-256 (T-092,
  ADR-0043), optional dataset validation against the supported JSON Schema
  subset with numbered violations (T-094, ADR-0044), deterministic train/
  held-out splits with seeded content-hash assignment, validation gates,
  overwrite refusal, and output digests (T-098, ADR-0046), exact byte-based
  duplicate-record removal with validation gates, overwrite refusal, a
  1,000,000-record digest cap, and input/output provenance (T-100, ADR-0047),
  deterministic seeded shuffling that orders records by a domain-separated
  SHA-256 of the seed and record bytes under 64 MiB/1,000,000-record in-memory
  caps, with validation gates, overwrite refusal, and input/output provenance
  (T-101, ADR-0048), label-stratified splits that group by a top-level scalar
  label and assign exact per-label counts under 64 MiB/1,000,000-record/
  1,000-label/1,024-byte caps with a deterministic non-empty fallback (T-102,
  ADR-0049), and `vantyx ai`. A live cloud OpenAI-compatible run on 2026-11-24 covered
  model discovery, chat, streaming, validated extraction, 768-dimension
  embeddings, semantic RAG/search, and retrieval evaluation; the 401/429/
  timeout paths are covered by a loopback harness. A later retry was rejected
  with HTTP 400 `User location is not supported`, and a re-verification at
  20:59Z using `MY_API_KEY` passed all 21 live checks after one transient 503,
  so cloud access can change and is not guaranteed. Evidence:
  `docs/ai/LIVE_VERIFICATION.md`.
- Known gaps: no general native reclamation (ADR-0056 stages ownership analysis
  and arenas; Stage 2 is partially implemented by T-121 for top-level `print`
  renderings of statically owned types; Stage 1 is implemented by T-122 for
  conservative ownership facts with no codegen change; no escape-analysis,
  arena, refcount, or GC stage is implemented, and ADR-0054 frees nested
  display temporaries), O(n) structural-key native maps, a fixed hash
  seed for scalar keys, and O(n) scalar-key map-removal index rebuilds, no
  generics/closures/async/FFI, no package manager; the LSP is single-buffer
  with lexical references and conservative rename but no semantic tokens,
  incremental sync, workspace folders, or cross-file navigation,
  the linter has eight conservative rules with no suppression or fixes,
  the formatter does not wrap or reorder, and local projects have no
  dependencies or lockfile,
  basic whole-file I/O with atomic whole-file replacement (T-116),
  single-level and recursive directory operations, lexical glob expansion,
  rename/copy, recursive directory copy, metadata probes, text builtins,
  deterministic scalar-list sorting (scalar element types only; no comparator,
  key, descending flag, in-place variant, deduplication, or structural
  ordering), and a shallow-copy `reverse` (no in-place variant, iterator, or
  reclamation of the new list), and
  lexical POSIX-style path helpers only (no escaping/braces/case folding in
  globs and no metadata objects or preservation, recursive move, streaming,
  atomic copies or streaming atomic writes, error conversion or expression-position `?`, or sandbox; glob materializes sorted
  results under candidate/depth/component caps; recursive removal refuses
  final `.`/`..` and the filesystem root but still has no confirmation,
  rollback, trash, depth limit, or entry-count limit and intermediate links
  can still traverse;
  `copy_dir_all` requires a new target, rejects inner links and special files,
  leaves partial targets, avoids metadata preservation by design, and caps
  trees at 100,000 entries and depth 128), text builtins
  without regex/case/normalization/grapheme APIs, block-shaped
  `match`
  cannot appear inside parentheses, native or-pattern conditions re-test
  alternatives when initializing bindings,
  REPL history recall is single-line and completion is
  top-level-only, no live local-model evidence (the cloud OpenAI-compatible
  path was verified and re-verified on 2026-11-24, but access is not
  guaranteed), no
  streaming tool calls or interactive cancellation, no constrained
  decoding/model manager/keyring, no PDF/HTML/Office ingestion, or grounded
  generation, dataset inspection is JSONL-only and does not tokenize or
  implement full JSON Schema; label-stratified splits use one top-level scalar
  field, one label per record, and in-memory grouping under 64 MiB/1,000,000
  records/1,000 labels (no weights, token-aware balancing, or external-memory
  grouping); deduplication is exact-byte only (no
  JSON canonicalization or near-duplicate detection), splits are deterministic
  but not shuffled, and shuffling holds the dataset in memory under 64 MiB and
  1,000,000 records (no external-memory sort), no language-level AI
  syntax, no tensors or GPU support.
- Attribution: the developer is **Zeidex** (`zeiad6`,
  https://zeidexlink.zeidexsoft.com/zeidex). The 2026-11-24 history correction
  replaced the historical placeholder identity `Auren Contributors` with
  `Zeidex <48607619+zeiad6@users.noreply.github.com>` for every reachable
  commit and moved the `v0.1.0` tag; `.mailmap` remains for old hashes. Do not
  credit any other contributor without verified work.

## Definition of done

A task is done only when it has a specification, a real implementation, tests
that exercise it, a clean build and clippy run, updated documentation, and an
accurate status entry. A feature that only compiles or only has docs is not
done.

## Subagents

Specialized agents live in `.opencode/agents/`. Reusable workflows live in
`.opencode/skills/` and are listed in `docs/AGENT_SKILLS.md`; the harness
advertises them by ID. Use `spec-sync-auditor` after large changes to detect
documentation drift; use `qa-verifier` for independent verification; use
`compiler-architect` for read-only design review. The interpreter remains the
oracle regardless of which agent writes code.
