# ADR-0059: Structural tuple types, destructuring, and tuple patterns

- Status: Accepted; interpreter and native backend Stage 1 through Stage 5
  implemented. Native supports tuple types, literals, field access, local and
  top-level `let`/`var` destructuring, parameter destructuring, `for` binding
  destructuring, tuple patterns, display, equality, and nesting.
- Date: 2026-11-28
- Related: ADR-0003 (gradual typing), ADR-0019 (nested patterns), ADR-0037
  (lints), ADR-0057 (container element contracts)

## Context

Vantyx had no way to return several values from one function without declaring a
single-use struct, and no way to bind them in one step:

```vantyx
struct Pair:
    first: Int
    second: Str

fn split(n: Int) -> Pair:
    return Pair(first: n, second: "x")
```

Structs remain the right tool for named, mutable, reusable records. They are
poor at local plumbing: every ad-hoc result needs a declaration, a constructor
call, and field access. Pattern matching over such results requires a nominal
variant even when the shape is fixed.

Tuples were the first missing item in the core language roadmap and were absent
from the lexer through the backend (`grep -r Tuple src/` matched nothing). The
interpreter is the semantic oracle, and the native backend has an explicit
`E0401` boundary, so the feature can land interpreter-first without weakening
the no-silent-miscompile rule.

## Decision

Add fixed-arity structural tuples to the interpreter.

### Types

`Type::Tuple(Vec<Type>)` is a structural, positional type. `(Int, Str)` and
`(Int, Str)` are the same type regardless of where they are written. Tuples are
immutable, so assignability is covariant: `(Int, Str)` is assignable to
`(Any, Any)` and `(Int, Any)`, but not to `(Str, Int)` or to a different arity.
`Any` flows in both directions and is validated at runtime, as for every other
type.

`(T,)` is a one-element tuple. The empty type `()` resolves to `Unit`, and no
zero-element tuple value exists. This keeps the existing `Unit` semantics for
`fn main():` and builtins without introducing a second empty type.

### Syntax

- Literals: `(a, b)`, `(a,)`. A parenthesized expression without a comma stays
  grouping: `(a)` is `a`. A bare `()` in expression position is `E0101` with a
  help message pointing at `Unit`.
- Types: `(Int, Str)`, `(Int,)`, nested `(Int, (Bool, Str))`. Trailing commas
  are accepted.
- Element access: `pair.0`, `pair.1`, and chained `nested.1.0`. The index is a
  non-negative integer literal. To make chained access lex without spaces, the
  lexer treats digits immediately after `.` as an integer token; ordinary float
  literals such as `1.5` are unchanged.
- `let`/`var` destructuring: `let (a, (b, c)) = init`, `var (x, _) = init`,
  at local or file scope. The pattern grammar is a separate `LetPattern` so
  existing `let name = ...` checking, linting, and REPL completion paths stay
  intact.
- `for` binding destructuring: `for (key, value) in pairs:` and nested forms
  use the same `LetPattern` grammar in place of the single loop variable.
  A plain name keeps the existing form and behavior.
- Match patterns: `(pattern, ...)` may nest literals, ranges, variants, tuple
  patterns, bindings, and `_`. A one-element tuple pattern needs the trailing
  comma.

### Semantics

- Tuple values are immutable. `pair.0 = x` is `E0306` with a help message to
  build a new tuple or use a struct. Through an `Any` alias the same assignment
  is `R0010` at runtime. `var pair = ...` permits rebinding the whole tuple
  only.
- An out-of-range static index is `E0304` with the valid range in the help. On
  `Any`, a non-tuple, out-of-range, or non-numeric access is `R0003`.
- Display uses parentheses, quotes nested strings, and keeps the trailing comma
  for one-element tuples: `(1, "one")`, `(1,)`. `type(tuple)` is `"Tuple"`.
  Equality is structural and never equates a tuple with a list or another kind.
- Conformance is element-wise and recursive, and a successful `Any -> T`
  validation tightens nested container contracts exactly as it does for lists,
  maps, structs, and enum payloads (ADR-0057).
- `let` destructuring checks the initializer statically. A non-tuple initializer
  is `E0301`; an arity mismatch is `E0301`; duplicate names in the pattern are
  `E0202`. With an `Any` initializer the shape is checked at runtime and a
  mismatch is `R0005` before any name is bound. Element bindings take their
  static element types when the initializer type is known, and `Any` otherwise.
- Tuple patterns are checked position by position. A tuple type has exactly one
  constructor of fixed arity, so a pattern whose positions are all bindings,
  wildcards, or irrefutable nested patterns covers the whole tuple. A literal,
  range, or refutable variant makes the pattern refutable; an uncovered tuple
  match is `E0316`, using the same pattern matrix as enums.

### Lints and tooling

Destructured `let`/`var` names are declared like ordinary bindings, so `L0001`
(unused binding) and `L0002` (`var` never reassigned) apply. `for` binding
names are not reported, matching the existing loop-variable policy. Tuple
expressions and patterns are traversed for the existing lints. REPL completion
collects destructured names.

### Native backend

Stage 1 (T-143) implements tuple types, literals, field access, local
`let`/`var` destructuring, display, structural equality, `type`, and nesting in
structs, enums, lists, and maps. Each tuple type is a heap-allocated C struct
with positional fields named from its descriptor index; construction evaluates
elements left to right, and tuple values are intentionally leaked like other
native aggregates. Tuples use a distinct `VANTYX_T_TUPLE` descriptor kind so
equality is elementwise even for the same pointer: a tuple containing NaN is not
equal to itself, matching the interpreter. Tuple display does not track tuple
identity, matching the interpreter's display cycle rule.

Stage 2 (T-144) lowers tuple patterns in `match` as `IrPattern::Tuple`, with
positional field tests and binding paths that mix enum payload steps and tuple
indexes. Literal, nested, range, enum, guard, and top-level or-pattern
combinations match the interpreter. An irrefutable tuple pattern with a guard
declares its bindings inside the guard condition, so the guard can read them
without changing arm scope.

Stage 3 (T-145) lowers top-level destructuring by registering every bound name
as a global in pattern order, evaluating the initializer once into a local
temporary in the top-level entry, and emitting ordered `GlobalInit` statements
from the temporary's fields. A `Unit` binding is still `E0401` like any other
`Unit` global, while a `Unit` wildcard position is allowed because it binds
nothing. This preserves declaration order and `R0009` for reads of globals that
are not initialized yet. Local destructuring lowers to one temporary plus
per-element reads, so evaluation order and wildcard behavior match the
interpreter. The native differential suite exercises construction, field
access, local and top-level destructuring, tuple patterns, guards, display,
equality, runtime errors, evaluation order, and nesting; the rejection tests
cover the remaining boundaries.

Stage 4 (T-146) adds tuple patterns to `for` bindings in both engines. The
checker resolves the iterable element type and checks the pattern against it;
the interpreter collects the pattern bindings for each iterated value and
reports a non-tuple or wrong-arity element as `R0005`. The native backend keeps
the existing `ForRange`/`ForList`/`ForStr`/`ForMap` statements and lowers a
non-name pattern to a hidden loop temporary followed by the existing local
destructuring statements at the start of the body. A plain name takes the
original single-variable path, so existing native output is unchanged. Loop
bindings remain immutable, and `for _ in ...` binds nothing.

Stage 5 (T-147) accepts the same `LetPattern` grammar in function parameters.
A parameter is still one positional argument of its annotated type; the
pattern only changes the names bound inside the callee. The checker walks every
pattern name for builtin-shadow and duplicate checks, then declares each name
with its element type. An annotated non-tuple parameter or an arity mismatch is
`E0301`; an unannotated parameter has type `Any` and is shape-checked at
runtime with `R0005` before any name is bound. Bound names are immutable and
are reported individually by `L0004` when unread. Function calls remain
positional, so a destructured parameter has no named-argument form. The
interpreter validates the argument once and reuses `collect_let_bindings`. The
native backend keeps the single C parameter under a hidden local name and
prepends the existing ordered field reads at function entry; a plain-name
parameter keeps its original C name, so the ABI and existing output are
unchanged. `main` still takes no parameters.

## Alternatives considered

1. **Nominal record syntax without declarations**, e.g. `{a: 1, b: 2}`. This
   collides with map literals and needs field-name resolution, ordering, and
   duplicate rules. Structural tuples are smaller and compose with patterns.
2. **Tuple mutation.** Rejected: mutable positional fields make aliasing and
   covariance unsound without invariance, and structs already cover mutation.
3. **Variadic or rest patterns.** Rejected for v0.1: fixed arity keeps
   exhaustiveness and runtime shape checks decidable and simple.
4. **Zero-element tuple distinct from `Unit`.** Rejected: it would duplicate
   `Unit` in returns and builtins without a demonstrated use.
5. **Implementing the native backend in the same change.** Rejected as a
   bounded-task violation. The C representation needs a struct layout, copy and
   display helpers, and differential tests; the `E0401` boundary is honest in
   the meantime.
6. **Reusing `StmtKind::Let` with an optional pattern field.** Rejected because
   it would touch every existing `Let` match arm and risk silent behavior
   changes in unrelated paths.

## Consequences

- Programs can return and destructure small heterogeneous groups without
  declarations, and match on their shape with the existing pattern machinery.
- Tuples are a new type in the checker, IR boundary, value model, display,
  equality, conformance, and lint traversal. Every exhaustive match over `Type`
  must handle `Tuple`; the compiler enforces this, which is why the change is
  larger than the syntax suggests.
- Tuple programs now build natively for the Stage 1 through Stage 5 subsets,
  including tuple patterns, top-level destructuring, parameter destructuring,
  and `for` binding destructuring. A named `Unit` file-scope binding remains a
  visible `E0401` boundary shared with ordinary globals, documented in the
  specification and covered by tests rather than silently compiled.
- The lexer change (digits after `.` lex as an integer) is observable only in
  expressions that previously failed to lex or parsed as floats. `1.5` and
  `1.0` still lex as floats because the dot is followed by a digit at the start
  of a numeric literal; the new rule applies to a dot that follows a completed
  expression.
- No reclamation change: interpreter tuple values use `Value::Tuple`, and native
  tuple values are heap-allocated aggregates that are intentionally leaked like
  other native aggregates. A destructured parameter reuses the argument's
  existing tuple value and only reads its fields; no new allocation, copy, or
  ownership transfer is introduced. No new reclamation path is introduced.

## Reversibility

Medium. The AST, type, and value variants can be removed together; the parser
and checker paths are additive. Keeping the syntax while changing representation
(for example, a native struct layout) does not change user programs.

## Reconsideration criteria

Revisit if tuple mutation, named tuple fields, or tuple reclamation becomes a
common request; if native `Unit` global bindings become representable; or if
generics make variadic tuples tractable. Any further native implementation must
keep the interpreter as the oracle and extend the differential behavior tests.
