# ADR-0009: Native collection representation

- Status: Accepted
- Date: 2026-11-21
- Task: T-024
- Supersedes: none

## Context

The interpreter gives `List` reference semantics: `let b = a` aliases the same
list, `push(b, x)` is visible through `a`, and elements may be nested lists or
structs. The native backend lowers checked Vantyx to self-contained GNU C11 and
must preserve those semantics for the statically typed subset. It has no
installed runtime library, links only libc/libm, and intentionally leaks
allocations for short-lived CLI programs.

The IR already had to answer one question before code generation: how is a
`List[T]` laid out, displayed, compared, grown, and bounds-checked when `T` can
be `Unit`, `Int`, `Float`, `Bool`, `Str`, a struct, or another list?

## Options considered

### 1. Tagged `VantyxValue` element union

Every element is a `{ kind, union }` value, closely matching the interpreter's
dynamic `Value`.

- Advantages: one representation for every element type; `List[Any]` would be
  straightforward later; display and equality switch on the runtime tag.
- Disadvantages: 16+ bytes per scalar element, runtime tags on every access,
  and the native backend would quietly become dynamically typed. It does not
  match the project rule that native code is a statically typed subset.

### 2. Typed contiguous storage plus a type descriptor (chosen)

`VantyxList` stores `void* items`, `len`, `cap`, `elem_size`, and a pointer to a
static `VantyxTypeDesc`. Elements are stored by value (`int64_t`, `double`,
`bool`, `vantyx_str`, `VantyxList*`, `Vantyx_s_*`). The descriptor describes the
element kind and, for structs, generated display/equality functions.

- Advantages: unboxed scalar storage, one small runtime header per list,
  compile-time typed accessors, nested lists and lists of structs fall out of
  the same representation, and no third-party runtime dependency.
- Disadvantages: `List[Any]` is not representable (it is rejected with
  `E0401`), and display/equality need generated descriptors.

### 3. One generated C list type and helper set per element type

Generate `VantyxList_Int`, `VantyxList_Point`, and so on.

- Advantages: fully typed C with no descriptors.
- Disadvantages: code duplication, awkward identity when the same logical
  list type crosses function boundaries, and recursive types require
  forward-declaration machinery per instantiation.

### 4. Link a C++ `std::vector` runtime

- Advantages: mature growth and algorithms.
- Disadvantages: introduces a C++ ABI/runtime, complicates the "C11 + libc"
  guarantee, and still needs Vantyx-specific display/equality.

## Decision

Use option 2.

- `VantyxList` is a stable heap header. Growth reallocates only `items`, so
  aliases remain valid because they point at the header, not the buffer.
- List literals allocate a header and push elements left-to-right.
- Reads and writes go through `vantyx_list_slot`, which reports negative and
  out-of-bounds indices as `R0003` with the same messages as the interpreter.
- `push` grows capacity from 4 and doubles, with overflow checks. `pop`
  reports `R0003` on an empty list.
- `len` returns the header length; `contains` and display use the element
  descriptor, so lists of structs compare and print structurally.
- `for x in list` evaluates the list once, snapshots its length, reads elements
  live, and stops if the list shrinks. This matches the interpreter.
- `type(list)` reports `List`, matching the interpreter.
- All list storage is allocated with `malloc`/`realloc` and intentionally never
  freed, consistent with native strings and structs in v0.1.

Descriptors are emitted inner-first for every list and struct type reachable
from the IR. Primitive descriptors are emitted once. Struct descriptors carry
generated display and structural-equality functions. Display detects list and
struct cycles and prints `[...]` / `TypeName(...)`; equality is depth-limited.

## Consequences

- The native subset now covers `List[T]` for every statically known `T`,
  including nested lists, lists of structs, list fields, parameters, returns,
  globals, and aliases.
- `Map` and `List[Any]` remain rejected with `E0401`; `Map` support will
  need a separate representation decision. String indexing and iteration are
  independent of this list representation (T-025). *(Map support was added in
  ADR-0010.)*
- Native programs still leak all allocations and have no native call-depth
  guard. These remain documented limitations, not safety claims. *(A call-depth
  guard was added later; leaks remain.)*
- Cyclic structures display correctly, but structural equality of two distinct
  cycles is depth-limited rather than coinductive. *(Superseded: equality is
  now coinductive.)*
- Because Vantyx has no user-visible interior pointers, `realloc` cannot leave a
  dangling element reference in source programs.

## Reversibility

High. The IR expresses list operations as `IrExprKind::List`, `Index`,
`IrPlace::Index`, `ForList`, and builtins; the C layout is an implementation
detail behind those nodes. A later tagged representation for `List[Any]`, or a
reference-counted/arena representation, can be introduced without changing the
surface language.

## Reconsideration criteria

Revisit this decision when any of the following becomes a goal:

1. `List[Any]` or heterogeneous collections are required.
2. Native memory reclamation (reference counting, arenas, or ownership) is
   introduced.
3. Benchmarks show list access or growth is a bottleneck.
4. `Map` or tensor types need a shared runtime value representation.
5. Native concurrency requires allocator or descriptor thread-safety rules.

## Update (2026-11-22)

- `Map[K, V]` support was subsequently added under ADR-0010; it reuses the
  descriptor mechanism described here with separate key/value descriptors.
- Native structural equality is now cycle-safe (coinductive visited-pair
  tracking), so the "depth-limited" equality note above is historical.
- A native call-depth guard (`R0012`, limit 256) now exists.
- `List[Any]` remains rejected with `E0401`.

## Update (T-135, 2026-11-28)

Adds positional list mutation without changing the representation:

- `insert(list, index, value)` inserts before `index`; `index == len` appends.
  The native helper calls `vantyx_list_reserve`, shifts the tail with
  `memmove`, and copies the caller-local value, so a reallocation cannot
  invalidate the inserted value.
- `remove_at(list, index)` copies the element to the caller's output slot
  before compacting the tail with `memmove`.
- Both check `0 <= index <= len` (insert) or `0 <= index < len` (remove_at)
  and report `R0003` with the same "index N is out of bounds for a list of
  length M" wording as indexing. A direct empty list literal passed to
  `insert` takes its element type from the value, as `push` does.
- The interpreter checks the list's element contract before inserting, so a
  wrong-typed value through an `Any` alias raises `R0005`; `remove_at` cannot
  add a wrong-typed element. Native `List[Any]` remains rejected with `E0401`.
- Both operations preserve aliasing and element order, do not shrink capacity,
  and leak removed elements like every other v0.1 native value.

## Update (T-136, 2026-11-28)

Adds half-open `slice` for lists and strings:

- `vantyx_list_slice` validates `0 <= start <= end <= len` before allocating,
  creates a list with the source's element size and descriptor, reserves
  exactly `end - start` slots, and `memcpy`s the range. The result is a new
  list; the source is unchanged and elements are shallow-copied.
- `vantyx_text_slice` counts Unicode scalar values, maps both scalar bounds to
  byte offsets, and allocates a new NUL-terminated string. `end == len` maps to
  the terminator, so an empty range yields `""` without reading past the
  string and multi-byte characters are never split.
- Both raise `R0003` with "slice range A..B is out of bounds for a list/string
  of length N" before allocating. `slice([], 0, 0)` keeps `List[Any]` and is
  rejected with `E0401`, like other untyped empty-list uses.
- The interpreter returns a new list that keeps the source's element contract;
  native lists carry the same descriptor. `slice` cannot introduce or observe a
  wrong-typed element, so it needs no runtime contract check.

## Update (T-137, 2026-11-28)

Adds bulk append:

- `extend(list, values)` appends every element of `values` in order. The native
  helper captures `source->len` before growth, checks `count > INT64_MAX -
  list->len`, reserves through the checked path, and `memcpy`s the snapshotted
  range. When both arguments are the same list, the reserve may reallocate the
  shared buffer; the destination offset is computed afterwards and the ranges
  are adjacent, so the copy is non-overlapping.
- The interpreter snapshots the source values, validates each against the
  destination's element contract, and only then appends, so a contract failure
  leaves the destination unchanged.
- `extend([], values)` adopts the element type of `values`, and
  `extend(list, [])` lets the empty literal adopt the destination element type.
  A bare `extend([], [])` stays `List[Any]` and is rejected with `E0401`.
- Both engines require the same static element type. Native `Any` targets and
  sources are rejected with `E0401`; the interpreter dispatches dynamically and
  raises `R0005` for a non-list argument or a wrong-typed element.

## Update (T-138, 2026-11-28)

Extends `index_of` to lists:

- `index_of(list, value)` returns the first structurally equal element index or
  `-1`, using the same descriptor equality helper as `contains(list, value)`.
  It is a read-only O(n) scan with no allocation.
- Native lowering requires a statically typed list and an element assignable to
  its element type; `List[Any]` and `Any` arguments are rejected with `E0401`.
- The interpreter dispatches on the runtime value: a `Str` target keeps the
  scalar-index string behavior, a `List` target scans structurally, and any
  other target raises `R0005` naming `index_of`.
- A direct empty list literal takes its element type from the value, matching
  `contains`; `index_of([], 1)` builds natively as `List[Int]`.

## Update (T-139, 2026-11-28)

Adds in-place list swapping:

- `swap(list, first, second)` checks both indexes in argument order against
  `0 <= index < len(list)` and raises `R0003` with the offending index and the
  list length. Equal indexes are a no-op.
- Native lowering requires a statically typed list and two `Int` indexes;
  `Any` and `List[Any]` arguments are rejected with `E0401`.
- The native helper exchanges the two elements byte by byte, so it works for
  any element size and allocates no temporary buffer.
- The interpreter borrows the list mutably only after both indexes are
  validated and uses `Vec::swap`, so a failed call leaves the list unchanged.
- Swapping moves already validated elements within one list and does not
  change the element contract or its strength.
