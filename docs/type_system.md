# Type System

Vantyx uses **gradual typing**: static checking where types are known, runtime validation where they are not.

## Types

```
Int, Float, Bool, Str, Unit, Any
List[T], Map[K, V]
(T, U, ...), (T,)
Struct(Name), Enum(Name)
```

`Any` is the top dynamic type. It is not a union; it means "unknown until runtime". Operations on `Any` are compiled to checked dynamic operations.

A tuple type is structural and fixed-arity. `(T,)` is a one-element tuple; the empty type `()` resolves to `Unit`, and a zero-element tuple value does not exist. Tuples are immutable, so they are covariant: `(Int, Str)` is assignable to `(Any, Any)` and to `(Int, Any)`, but not to `(Str, Int)` or to a tuple of a different arity.

## Inference rules (v0.1)

- Literals have their natural types.
- `let x = expr` gets the type of `expr`; an annotation constrains and checks it.
- Arithmetic: `Int op Int → Int` (except `/ → Float`), `Float op Float → Float`; mixing is an error.
- Comparison → `Bool`; logical operators require `Bool`.
- List literals unify element types; failure to unify yields `List[Any]`. An empty literal adopts an expected type from an annotation or from a builtin parameter determined by the other arguments (`join`'s `List[Str]`, the needle/value element type of `contains`/`index_of`/`push`, the value element type of `insert`, the other list's element type for `extend`), and otherwise yields `List[Any]`. An empty map literal adopts the key and value types from the other arguments of `get_or` (`get_or({}, "x", 7)` is `Map[Str, Int]`); otherwise it is `Map[Any, Any]`.
- Map literals unify key and value types independently; failure yields `Map[Any, Any]`.
- Calls use declared parameter types; unannotated parameters are `Any`.
- Unannotated return types are inferred from returns. If returns disagree, the result is `Any` (runtime checked) unless an annotation demands otherwise.
- Struct constructor arguments are checked against field types.
- Variant constructors return their owning enum type; payload arguments are checked positionally against field types. Variant constructor names are globally unique.
- A match on a closed enum is exhaustive or must include `_` (`E0316`). Pattern bindings receive the payload field types. A match on `Any` warns (`W0004`) and is checked at runtime.
- Every alternative of a top-level or-pattern must bind the same names with the same types (`E0317`). The arm receives one binding set, and unguarded alternatives contribute coverage independently.
- Integer range patterns require an `Int` or `Any` scrutinee (`E0301`); an empty range is `E0318`. Ranges are refutable and never contribute exhaustiveness, so `Int` matches still require `_`. See [ADR-0022](decisions/ADR-0022-range-patterns.md).
- Nested payload patterns are checked recursively against their field types. Bindings from every nesting level join the arm scope, and duplicate names are `E0202`. Exhaustiveness uses a pattern matrix over finite constructors: every variant and every nested payload shape must be covered, or a `_` arm must be present. See [ADR-0019](decisions/ADR-0019-nested-patterns.md).
- Match-expression arms must agree on one type; otherwise `E0301`.
- Tuple literals infer one type per position and adopt an expected tuple type element by element. A mismatched arity is `E0301`. Tuple element access `.N` yields the `N`-th element type; an out-of-range or non-numeric field is `E0304`.
- `let`/`var` destructuring requires a tuple initializer of the same arity, or `Any`. Each name receives its element type, and nested tuple patterns destructure recursively. A non-tuple initializer is `E0301`; an `Any` initializer is checked at runtime and raises `R0005` on a shape mismatch.
- A function parameter may use the same tuple pattern. The parameter type is still one positional argument: an annotated tuple type gives each bound name its element type, while an unannotated parameter is `Any` and is shape-checked at runtime. A pattern/type arity mismatch or a non-tuple annotated parameter is `E0301`. Duplicate names across the whole parameter list are `E0202`, and the bound names are immutable. Function calls remain positional; a destructured parameter has no named-argument form.
- Tuple patterns are checked position by position against the matched tuple type. A tuple type has one fixed-arity constructor, so an all-binding/all-wildcard tuple pattern is irrefutable; a tuple pattern containing a literal or range is refutable and must be covered by later arms or `_` (`E0316`). See [ADR-0059](decisions/ADR-0059-tuple-types-and-destructuring.md).
- Indexing: `List[T] → T`, `Str → Str`, `Map[K,V] → V`. Tuples use `.N`, not `[]`.
- Field access requires a struct or tuple type; on `Any` it is dynamic. Enum values have no fields; use `match`.

## Soundness boundary

Static types are trusted. At every boundary where an `Any` value enters a typed position (annotated binding, parameter, return, struct field, or enum payload), the runtime validates the value. Therefore a well-typed program cannot observe a value of the wrong type without a runtime error. Conformance tracks both container identity and the expected type, so a cyclic value cannot satisfy a mismatched recursive type merely by being revisited; a revisit under a different expected type is rejected. Tuple conformance is element-wise and recursive: a `(List[Int], Str)` check validates both the tuple arity and each element, and a successful check tightens nested container contracts.

Lists and maps also carry element, key, and value contracts. A successful validation strengthens an `Any` contract to the validated type, recursively through nested containers, structs, and enum payloads. The contract is permanent: mutations through any alias, including an `Any` or `List[Any]` alias, are checked against it, and `push`, `insert`, `extend`, list index assignment, and map key/value assignment raise `R0005` on a mismatch. `List[Any]` and `Map[Any, Any]` that never crossed a typed boundary remain fully dynamic. Because strengthening is one-way, a write that the dynamic alias's static type permits can be rejected after another alias validated the container; that is a runtime type error, not silent corruption. Slicing (`slice`) returns a new list that inherits the source's element contract; the source is unchanged. See [ADR-0057](decisions/ADR-0057-container-element-contracts.md).

## Mutability

- `let` freezes the binding, not the referenced value.
- `var` allows rebinding.
- Function parameters are immutable bindings. A tuple-pattern parameter binds its names immutably; assigning to any of them is `E0203`.
- Struct fields and collection contents are mutable through any binding; this is documented reference semantics. A typed container's element, key, and value contract still applies to writes through dynamic aliases (ADR-0057).
- Enum values are immutable: variant and payload slots cannot be reassigned. Payload values that are references keep their normal mutability and aliasing.
- Tuple values are immutable: element slots cannot be reassigned (`E0306`; runtime `R0010` through `Any`). Element values that are references keep their normal mutability and aliasing, and `var` only permits rebinding the whole tuple.

## Native subset

The native backend only accepts statically known types it can represent: `Unit`, `Int`, `Float`, `Bool`, `Str`, `List[T]`, `Map[K, V]`, structural tuples, nominal structs, and nominal enums. `Any`, `List[Any]`, `Map[Any, *]`, `Any` enum payloads, `match` on `Any`, and unannotated value-returning functions are rejected with `E0401` rather than dynamically checked. Tuple types, literals, element access, local and top-level `let`/`var` destructuring, parameter destructuring, `for` binding destructuring, tuple patterns, display, equality, and nesting in other types are supported natively (ADR-0059). List/string indexing, map indexing, key iteration, and `match` over closed enums, tuples, and scalar literals or integer ranges with nested payload and tuple patterns, top-level or-patterns, and optional guards are supported for the static subset. Gradual programs that need `Any` must run under the interpreter. See [ADR-0020](decisions/ADR-0020-native-nested-patterns.md) and [ADR-0021](decisions/ADR-0021-native-or-patterns.md).

## Planned

- Flow-sensitive narrowing (`if x != nil`, tagged unions).
- Generics with monomorphization or dictionaries.
- Traits/constraints.
- Effect annotations.
- Ownership/borrow types as an opt-in advanced layer.
- Generic enums. Nested payload patterns (T-048/T-049) and top-level
  or-patterns (T-047/T-050) are supported in the interpreter and native
  backend. Scalar literal patterns for `Int`, `Str`, and `Bool` (T-032) and
  `Bool`-checked guards (T-033) are supported.
