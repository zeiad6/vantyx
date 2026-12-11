# Static lints

`vantyx lint <file.vtx>` compiles a program with the same lexer, parser, and
checker as `vantyx check`, then runs non-fatal lint passes over the checked
AST. It never executes the program.

```sh
vantyx lint examples/hello.vtx
vantyx lint - < program.vtx
```

Lint findings are warnings. They do not change compilation, interpretation, or
native output. `vantyx lint` exits `0` when compilation succeeds even if it
reports findings, `1` when compilation fails, and `64` for invalid usage. Use
`vantyx check` when only compiler diagnostics matter.

## Rules

### `L0001` — unused binding

A local or top-level `let`/`var` binding is declared but never read.

```vtx
fn main():
    let unused = 1      # L0001
    print("ok")
```

The initializer is evaluated before the new binding enters scope, so
`let value = value + 1` reads an outer `value`; the inner binding is still
reported if nothing else reads it. A plain assignment (`value = 1`) is a write,
not a read. A compound assignment (`value += 1`) reads and writes.

Bindings whose names start with `_` are treated as intentionally unused.
An unused function parameter is reported as `L0004`, an unused loop variable as
`L0007`, and an unused `match` payload binding as `L0008`, so a dead local and
a dead interface binding are distinguishable.

### `L0002` — `var` never reassigned

A `var` binding is read but never written after its declaration. `let` would
express the same program.

```vtx
fn main():
    var label = "ready" # L0002
    print(label)
```

A binding that is never read is reported as `L0001` instead. Writes from any
nested block count, including compound assignments.

### `L0003` — unreachable statement

A statement follows a path that cannot reach it: a direct `return`, `break`, or
`continue`; an `if` with an `else` where every branch terminates; or a `match`
statement whose every arm body terminates.

```vtx
fn f(n: Int) -> Int:
    if n > 0:
        return 1
    else:
        return 2
    print("dead")       # L0003
```

Only the first unreachable statement in a block is reported, and dead code is
not linted further. An `if` without an `else` never proves termination, and a
single branch that falls through is enough to keep the following statement
reachable. A `match` is considered terminating only when every arm body
terminates; a failed guard either reaches a later terminating arm or raises the
runtime no-match error, so the following statement still cannot fall through.
`while` and `for` loops are not analyzed, and neither are calls to functions
that never return.

### `L0004` — unused parameter

A function parameter is never read. The parameter still participates in name
resolution and keeps its position in the signature.

```vtx
fn constant(value: Int) -> Int: # L0004
    return 1
```

A tuple-pattern parameter is reported per bound name, so an unused element can
be replaced by `_` without changing the call site:

```vtx
fn first((value, _ignored): (Int, Int)) -> Int: # no warning for `_ignored`
    return value

fn second((value, other): (Int, Int)) -> Int: # L0004 on `other`
    return value
```

A parameter named with a leading underscore (`_value`) is treated as
intentionally unused. Reading the parameter anywhere in the function, including
a guard, a nested block, or a match arm block, suppresses the warning. Because
parameters are immutable, `L0002` never applies to them.

### `L0005` — unused entry-file function

A function declared in the entry file is never called and is not named `main`.

```vtx
fn unused_helper() -> Int: # L0005
    return 1

fn main():
    print("ok")
```

Only entry-file functions are reported. An imported module may call a function
declared in another module, and the flattened program does not preserve which
module owns a call, so module declarations are not reported. `main` is the
entry point and is never reported. A function called from any function,
including itself or an imported function, counts as used. There are no
first-class functions yet, so a function cannot be used except by calling it.

### `L0006` — constant `if`/`while` condition

An `if` or `elif` condition is the boolean literal `true` or `false`, or a
`while` condition is the literal `false`.

```vtx
fn main():
    if true:            # L0006
        print("always")
    while false:        # L0006
        print("never")
```

The condition must be a direct boolean literal. A constant expression such as
`1 == 1` is not evaluated, and a variable that happens to be constant is not
tracked. `while true` is not reported because an intentional infinite loop with
a `break` is a common valid pattern. An `if false` branch may still be useful
for temporarily disabling code; the warning is informational and does not
change compilation.

### `L0007` — unused loop variable

A `for` loop variable is never read in the loop body.

```vtx
fn main():
    for item in [1, 2, 3]: # L0007
        print("tick")
```

Replace the name with `_` when only iteration count matters. A leading
underscore suppresses the warning. A variable shadowed inside the body does not
count as a read of the outer loop variable unless the shadowing initializer
reads it first.

### `L0008` — unused match binding

A name bound by a `match` pattern is never read in the arm's guard or body.

```vtx
enum Box:
    Value(n: Int)
    Empty

fn describe(box: Box):
    match box:
        Value(n):       # L0008
            print("number")
        Empty:
            print("empty")
```

Replace the binding with `_` when the payload is not needed. A read in a guard
counts. Or-pattern alternatives that bind the same name share one binding, so a
read after the pattern suppresses the warning for all alternatives. Nested
payload bindings are covered.

## Scope and limits

- The pass is conservative: when reachability or a read is ambiguous, it stays
  silent rather than guessing.
- Imported modules are part of the checked program, so their declarations are
  linted and findings render against the imported file.
- There are no suppression attributes, configuration files, severity levels,
  machine-readable output, or automatic fixes yet.
- `L0003` performs only local, conservative reachability analysis. It does not
  analyze `while`/`for` conditions, interprocedural behavior, or whether a
  called function returns; an all-terminating `if`/`match` is recognized, but a
  loop that never exits is not.
- `L0004` is purely lexical: any read suppresses it, including passing the
  parameter to another call. There is no interface or trait system yet, so no
  conformance reason to keep an unread name is recognized.
- `L0005` does not prove reachability: a function called only from an
  unreachable block still counts as used, and a function called only through a
  dynamic path cannot exist yet because there are no function values. It also
  does not report unused imports or duplicate declarations; the checker already
  rejects genuine duplicates.
- `L0006` does not fold constant expressions, follow constant bindings, or
  analyze `and`/`or` operands. It never warns on `while true`.
- `L0007` and `L0008` do not detect a binding that is read only in dead code;
  `L0003` may report the dead statement, but the read still suppresses the
  unused warning.
- There are no suppression attributes, configuration files, severity levels,
  machine-readable output, or automatic fixes yet. Every finding is a warning.

The formatter is available as `vantyx fmt`; see [formatting.md](formatting.md).

See [ADR-0037](decisions/ADR-0037-static-lints.md) and
[ADR-0061](decisions/ADR-0061-token-aware-formatter.md).
