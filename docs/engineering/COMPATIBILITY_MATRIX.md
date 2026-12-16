# Vantyx — Compatibility Matrix (2026-12-16)

State observed on this branch (`71e7636` + fork). "Supported" means an
implementation exists and is covered by tests; "Rejected" means the construct
fails with a diagnostic; "Partial" means some cases only.

## 1. Engine compatibility (interpreter ⇄ native)

The interpreter is the semantic oracle; the native GNU C11 backend must match
it, and mismatches are defects. Differential coverage: `tests/native.rs`
(8,848 lines) and `tools/differential_fuzz.py` (12 program shapes).

| Feature area | Interpreter | Native | Evidence |
| --- | --- | --- | --- |
| Scalars, strings, arithmetic, checked ops | Supported | Supported | `tests/native.rs` |
| `List[T]`, `Map[K,V]` (scalar keys) | Supported | Supported (fixed-seed hash index; `remove` compaction) | T-115, SECURITY.md |
| Structs, enums, `match` (nested payloads, or-patterns, ranges, guards) | Supported | Supported | T-070/T-071/T-088 |
| Closures, generics, traits, async/await, FFI | **Absent** | **Absent** | source inventory |
| `Any`, `List[Any]`, `Map[Any,*]`, `Any` enum payloads, `match` on `Any` | Supported (gradual) | **Rejected `E0401`** | ADR boundary |
| Dynamic file/dir/glob/text/path arguments | Supported | **Rejected `E0401`** | T-096/T-097 |
| Unannotated value-returning functions | Supported | **Rejected `E0401`** | IR boundary |
| Statement-position `?` propagation | Supported | Supported | `tests/native.rs` |
| `range(...)` as a value outside `for` | Supported | Supported | T-099 |
| Two-phase `print`; float `min`/`max` tie/NaN | Supported | Supported | T-079/T-080/T-081/T-082/T-083 |
| Native memory reclamation | n/a | **Partial by design** | ADR-0054, T-121, T-197; leaks otherwise |

## 2. Platform compatibility

| Platform | Build | Library tests | Tooling tests | LSP tests | e2e | Native suite |
| --- | --- | --- | --- | --- | --- | --- |
| Linux x86_64 (CI ubuntu-latest) | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ (GCC + clang ASan/UBSan) |
| macOS (CI macos-latest) | ✅ | ✅ | ✅ | ✅ | ❌ not wired | ❌ not wired |
| Windows (CI windows-latest) | ✅ | ✅ | ✅ | ✅ | ❌ not wired | ❌ not wired (no clang on runner; skip logic acceptable but undocumented) |
| Linux aarch64 (this host) | ✅ (observed) | ✅ | ✅ | ✅ | ✅ | ✅ (clang 21.1.8 local) |

Gaps: F-11 (e2e/native not run on macOS/Windows). A documented skip (native
requires a C toolchain) plus adding the e2e suite to the cross-platform matrix
is the smallest correct fix.

## 3. Toolchain and dependency compatibility

| Item | State |
| --- | --- |
| Rust edition / MSRV | 2024 edition; audited `rustc` 1.99.1; no `rust-version` floor declared in `Cargo.toml` (document or set) |
| Third-party crates | **0** — `Cargo.lock` contains only `vantyx 0.1.0`; adding one requires an ADR (rule 3) |
| Native toolchain | GNU C11 emitted; links libc/libm only; invokes system `cc`/`clang`/`gcc` via `VANTYX_CC` with `PATH` resolution (F-10) |
| Python tooling | Python 3 for `tools/*.py` (fuzzers, SBOM, link check); not part of the language runtime |
| Release artifacts | x86_64-unknown-linux-gnu only + SPDX SBOM + SHA256SUMS; unsigned; no macOS/Windows artifacts |

## 4. Version and API compatibility guarantees

- Pre-1.0: no stability guarantee is made or implied; `v0.1.0` tag exists, no
  GitHub releases.
- Config/source compatibility: UTF-8 BOM accepted at file start; `vantyx.toml`
  strict subset rejects unknown sections/keys rather than ignoring them.
- Diagnostic codes are part of the de-facto contract: `E0309`, `E0401`,
  `E0403` (mission branch), `R0005`, `R0012`, `R0013`, `R0015`, `L0001`–`L0004`.
- Interpreter/native equivalence is contractual: any divergence is a bug, not
  a documented difference (except the explicit `E0401` rejection set above).