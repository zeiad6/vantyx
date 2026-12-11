# Standard library organization (proposal)

Status: **design proposal, not implemented.** Vantyx v0.1 has builtins but no
standard library files, no namespaces, and no package resolution. This document
records the layout and interface requests needed before a library can ship. It
does not claim that any module below exists.

## Why a modular library

The current builtins are implemented in the checker, interpreter, and native
backend. Adding every future helper there would make the compiler monolithic and
would force every program to pay for code it does not use. A file-based library
keeps the compiler small and lets the module loader enforce resource limits.

The module loader already provides the needed primitives:

- `import "lib/math.vtx"` and `from "lib/math.vtx" import add`
- one parse per file, cycle rejection, path confinement to the entry directory
- limits of 256 modules, depth 64, 1 MiB per file, and 8 MiB total
- flattening into one global scope, with duplicate names reported by the checker

It does **not** provide namespaces, re-exports, selective visibility, or module
initializers. The layout below therefore uses unique top-level names and one
file per concern. Names such as `math_clamp` avoid colliding with builtins and
with user code.

## Proposed layout

```text
std/
  core.vtx          assertions, option-like helpers, common predicates
  math.vtx          clamp, sign, gcd, lcm, pow_int, log helpers
  string.vtx        repeat, pad, lines, words, char predicates
  collections.vtx   first, last, sum, product, index_of, chunks
  iter.vtx          range helpers and fold-style loops over lists
  io.vtx            prompt and line-oriented helpers over existing file I/O
  path.vtx          normalized joins and extension helpers over path builtins
  json.vtx          a small JSON value type and encoder/decoder
  time.vtx          interface request only; no clock builtin exists
  testing.vtx       assert helpers and tiny test registration
```

`net.vtx` and `process.vtx` are deliberately absent. Vantyx has no socket,
subprocess, or environment builtin, and adding one requires a capability and
sandbox design (see `docs/security.md` and ADR-0015). A library must not pretend
those capabilities exist.

## Mapping to existing builtins

The library must wrap, not duplicate, these builtins:

| Area | Existing builtins |
| --- | --- |
| Core | `print`, `len`, `str`, `int`, `float`, `bool`, `type`, `assert` |
| Math | `abs`, `min`, `max`, `sqrt`, `floor`, `ceil` |
| Lists | `range`, `push`, `pop`, `contains`, `remove`, `sorted`, `reverse` |
| Maps | `keys`, `values`, `remove` |
| Text | `split`, `join`, `trim`, `starts_with`, `ends_with`, `replace` |
| Paths | `path_join`, `path_parent`, `path_name`, `path_stem`, `path_extension`, `path_is_absolute` |
| Files | `read_file`, `write_file`, `write_file_atomic`, `append_file`, `file_exists`, `file_size`, `is_file`, `is_dir`, `is_symlink` |
| Directories | `list_dir`, `make_dir`, `make_dir_all`, `remove_file`, `remove_dir`, `remove_dir_all` |
| Transfer | `rename`, `copy_file`, `copy_dir_all`, `glob` |

For example, `collections.vtx` can implement `sum` as a loop over `len` and
indexing, and `string.vtx` can implement `repeat` with `+`. Neither needs a
compiler change.

## Interface requests for the core owner

These are requests, not implemented features. Each needs a specification, an
interpreter implementation, a native implementation or an explicit `E0401`
boundary, and differential tests.

1. **Namespace or import aliasing.** Flat imports make a large library prone to
   name collisions. A minimal `import "std/math.vtx" as math` would let callers
   write `math.clamp`. This changes the parser, checker, and module loader.
2. **Visibility.** Every imported declaration is currently global. A `pub`
   marker or a private-by-default rule would let modules keep helpers internal.
3. **Re-exports.** `std/core.vtx` cannot currently forward declarations from
   another file without importing them into the caller's global scope.
4. **Compile-time constants.** Numeric limits such as `INT_MAX` need either a
   literal constant form or a builtin; computed globals are initialized at run
   time.
5. **A clock and environment interface.** `std/time.vtx` cannot exist without a
   clock. Any such builtin needs a documented error path and native parity.
6. **Optional values.** A standard `Option[T]` would either be a user enum in
   the library or a language type. The library can define `enum Option[T]` only
   if generics land; until then it must use concrete types or `Any`.

## Distribution and resolution

No resolver exists. The safe first step is a repository-local `std/` directory
that programs import by relative path, for example:

```vtx
from "../std/math.vtx" import clamp
```

This keeps the existing path-confinement rule and adds no download, cache, or
lockfile. A future project-aware resolver would need to answer:

- Where is the standard library installed, and how is its version pinned?
- Does resolution happen before or inside the module loader's confinement
  check?
- How are duplicate module names and version skew reported?
- How does `vantyx build` embed or copy library files for a standalone binary?

Those questions belong to the package design in
[`docs/package-security.md`](package-security.md). They must be answered before
any automatic `std` lookup is added, because implicit search paths weaken the
current "imports stay under the entry directory" guarantee.

## Testing requirements for any library module

- The module parses and type-checks under `vantyx check`.
- Every public function has at least one interpreter test and, where the native
  backend supports the constructs, one differential native test.
- Boundary cases are covered: empty lists, empty strings, negative numbers,
  integer overflow behavior, Unicode text, and missing files.
- Native `E0401` boundaries are documented rather than worked around with
  dynamic `Any`.
- The module adds no global name that collides with a builtin.

## Non-goals

- No network, process, or environment module before a capability design.
- No implicit prelude that changes the meaning of existing programs.
- No duplicated builtin with subtly different semantics.
- No claim that a proposed module is implemented until it has tests and a
  status entry.
