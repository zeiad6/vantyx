#!/usr/bin/env python3
"""Deterministic differential fuzzer for the Vantyx interpreter and native backend.

The interpreter is the semantic oracle. This tool generates well-typed
programs from fixed grammars, runs each one through `vantyx run` and
`vantyx build`, and compares the exit code and stdout. A mismatch is a
failure; the program is printed and can be saved for a regression test.

The thirteen program shapes cover scalar expressions and control flow,
collections/structs/enums, guarded/range/or-pattern matching, nested
collections with aliasing, typed functions with early returns and recursion,
string escapes/interpolation/UTF-8 builtins and Unicode scalar conversion, numeric formatting and
conversions, result-enum `?` propagation, runtime-error agreement, loop-heavy
control flow with `break`/`continue`, match statements, map iteration, and
guard side effects, global initialization order, recursive/cyclic display
with structural map keys, and tuple construction, destructuring, parameter
patterns, display, equality, and nesting in structs, enums, lists, and maps.
Every generated program is designed to run to completion or fail at the same
point in both engines; a program that only prints its prefix before a runtime
error has little differential value.

The generator is deterministic for a given seed, so CI failures are
reproducible:

    python3 tools/differential_fuzz.py --iterations 100 --seed 1

The optional `--shrink` flag minimizes a failing program with a bounded,
line-oriented delta debugger. It preserves the failure's exit-code signature
but cannot split a line, so its result is not guaranteed to be a global
minimum. `--shrink-budget` caps the number of extra comparisons.

Native checks are skipped when no C compiler is available (set VANTYX_CC to
override the default `clang`). This tool uses only the Python standard library.
"""

from __future__ import annotations

import argparse
import os
import random
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import NamedTuple

INT_LITERALS = ["0", "1", "2", "3", "7", "-1", "-7", "42", "1000"]
FLOAT_LITERALS = ["0.0", "1.0", "-1.0", "1.5", "0.1", "1e300", "5e-324", "3.14159"]
STR_LITERALS = ['"a"', '"hello"', '"héllo"', '""', '"x y z"', '"é👋"']


def int_expr(rng: random.Random, depth: int) -> str:
    if depth <= 0:
        return rng.choice(INT_LITERALS + ["x", "y"])
    op = rng.choice(["+", "-", "*", "//", "%", "**", "+", "-", "*"])
    if op in ("//", "%"):
        return f"({int_expr(rng, depth - 1)} {op} {rng.choice(['1', '2', '3', '7', '-3'])})"
    if op == "**":
        base = rng.choice(["0", "1", "2", "3", "7", "-1", "-2", "42"])
        return f"({base} ** {rng.choice(['0', '1', '2', '3'])})"
    return f"({int_expr(rng, depth - 1)} {op} {int_expr(rng, depth - 1)})"


def float_expr(rng: random.Random, depth: int) -> str:
    if depth <= 0:
        return rng.choice(FLOAT_LITERALS + ["f", "g"])
    kind = rng.randrange(5)
    if kind == 0:
        return f"({float_expr(rng, depth - 1)} {rng.choice(['+', '-', '*'])} {float_expr(rng, depth - 1)})"
    if kind == 1:
        return f"({float_expr(rng, depth - 1)} / {rng.choice(['1.0', '2.0', '-3.0', '0.5'])})"
    if kind == 2:
        return f"float({int_expr(rng, depth - 1)})"
    if kind == 3:
        if rng.random() < 0.5:
            return f"sqrt({rng.choice(['4.0', '2.25', '0.0'])})"
        return (
            f"float({rng.choice(['floor', 'ceil'])}"
            f"({rng.choice(['4.0', '2.25', '0.0'])}))"
        )
    return f"({float_expr(rng, depth - 1)} * {float_expr(rng, depth - 1)})"


def bool_expr(rng: random.Random, depth: int) -> str:
    if depth <= 0:
        return rng.choice(["true", "false", "b"])
    kind = rng.randrange(4)
    if kind == 0:
        return f"({int_expr(rng, depth - 1)} {rng.choice(['<', '<=', '>', '>=', '==', '!='])} {int_expr(rng, depth - 1)})"
    if kind == 1:
        return f"({bool_expr(rng, depth - 1)} {rng.choice(['and', 'or'])} {bool_expr(rng, depth - 1)})"
    if kind == 2:
        return f"(not {bool_expr(rng, depth - 1)})"
    return f"({float_expr(rng, depth - 1)} {rng.choice(['<', '<=', '>', '>=', '==', '!='])} {float_expr(rng, depth - 1)})"


def str_expr(rng: random.Random, depth: int) -> str:
    if depth <= 0:
        return rng.choice(STR_LITERALS + ["s", "t"])
    kind = rng.randrange(9)
    if kind == 0:
        return f"({str_expr(rng, depth - 1)} + {str_expr(rng, depth - 1)})"
    if kind == 1:
        return f"str({int_expr(rng, depth - 1)})"
    if kind == 2:
        return f"str({float_expr(rng, depth - 1)})"
    if kind == 3:
        return (
            f"replace({str_expr(rng, depth - 1)}, "
            f"{rng.choice(['\"a\"', '\"l\"', '\"é\"'])}, "
            f"{rng.choice(['\"X\"', '\"\"', '\"-\"'])})"
        )
    if kind == 4:
        return f"trim({str_expr(rng, depth - 1)})"
    if kind == 5:
        return (
            f"repeat({str_expr(rng, depth - 1)}, "
            f"{rng.choice(['0', '1', '2', '3'])})"
        )
    if kind == 6:
        return f"join(lines({str_expr(rng, depth - 1)}), \"-\")"
    if kind == 7:
        return (
            f"str(index_of({str_expr(rng, depth - 1)}, "
            f"{rng.choice(['\"l\"', '\"\"', '\"zz\"'])}))"
        )
    return (
        f"join(split({str_expr(rng, depth - 1)}, "
        f"{rng.choice(['\" \"', '\"l\"', '\"\"', '\"é\"'])}), \"-\")"
    )


EXPR_GENERATORS = {
    "Int": int_expr,
    "Float": float_expr,
    "Bool": bool_expr,
    "Str": str_expr,
}


def gen_expr(rng: random.Random, ty: str, depth: int) -> str:
    return EXPR_GENERATORS[ty](rng, depth)


def expression_program(rng: random.Random) -> str:
    lines = [
        "fn helper(n: Int) -> Int:",
        "    if n <= 1:",
        "        return 1",
        "    return n * helper(n - 1)",
        "",
        "fn main():",
        "    let x: Int = 3",
        "    let y: Int = -2",
        "    let f: Float = 1.5",
        "    let g: Float = -0.5",
        "    let b: Bool = true",
        '    let s: Str = "hello"',
        '    let t: Str = "a b"',
    ]
    for statement_index in range(rng.randint(3, 8)):
        kind = rng.randrange(7)
        loop_var = f"i{statement_index}"
        if kind == 0:
            lines.append(
                f"    print({gen_expr(rng, rng.choice(list(EXPR_GENERATORS)), rng.randint(1, 3))})"
            )
        elif kind == 1:
            lines.append(f"    print(helper({rng.choice(['0', '1', '3', '5'])}))")
        elif kind == 2:
            lines.append(f"    var {loop_var} = 0")
            lines.append(f"    while {loop_var} < {rng.randint(0, 4)}:")
            lines.append(f"        {loop_var} += 1")
            lines.append(f"        print({loop_var})")
        elif kind == 3:
            lines.append(f"    for {loop_var} in range({rng.randint(0, 4)}):")
            body = (
                gen_expr(rng, "Int", rng.randint(0, 2))
                .replace("x", loop_var)
                .replace("y", loop_var)
            )
            lines.append(f"        print({body})")
        elif kind == 4:
            lines.append(f"    if {bool_expr(rng, 2)}:")
            lines.append(f"        print({gen_expr(rng, 'Int', 2)})")
            lines.append("    else:")
            lines.append(f"        print({gen_expr(rng, 'Str', 2)})")
        elif kind == 5:
            lines.append(f"    print(len({str_expr(rng, 2)}))")
        else:
            op = rng.choice(["<", "<=", ">", ">=", "==", "!="])
            lines.append(f"    print({int_expr(rng, 2)} {op} {int_expr(rng, 2)})")
    return "\n".join(lines) + "\n"


def collection_program(rng: random.Random) -> str:
    """Lists, maps, strings, structs, enums, and match in one program."""
    n = rng.randint(2, 5)
    values = [str(rng.randint(-5, 9)) for _ in range(n)]
    words = rng.sample(["a", "b", "héllo", "é👋", "x y"], k=min(3, 5))
    slice_start = rng.randint(0, n)
    slice_end = rng.randint(slice_start, n)
    match_arm = rng.choice(
        [
            '        0: "zero"',
            '        1..=3: "small"',
            '        2 | 3: "pair"',
        ]
    )
    return f"""struct Point:
    x: Int
    y: Int

enum Item:
    Num(value: Int)
    Text(text: Str)
    Empty

fn classify(n: Int) -> Str:
    return match n:
{match_arm}
        _: "other"

fn bump(p: Point) -> Point:
    p.x += 1
    return p

fn note(label: Str, value: Int) -> Int:
    print(label)
    return value

fn main():
    let xs: List[Int] = [{", ".join(values)}]
    push(xs, {rng.randint(-5, 9)})
    print(xs)
    print(reverse(xs))
    print(enumerate(xs))
    for (index, value) in enumerate(xs):
        print(index, value)
    print(len(xs))
    print(xs[len(xs) - 1])
    print(contains(xs, {values[0]}))
    print(pop(xs))
    print(xs)
    insert(xs, {rng.randint(0, n)}, {rng.randint(-5, 9)})
    print(xs)
    print(remove_at(xs, {rng.randint(0, n)}))
    print(xs)
    print(slice(xs, {slice_start}, {slice_end}))
    let extra: List[Int] = [{rng.randint(-5, 9)}, {rng.randint(-5, 9)}]
    extend(xs, extra)
    print(xs)
    extend(xs, xs)
    print(xs)
    print(index_of(xs, {values[-1]}))
    print(index_of(xs, 99))
    swap(xs, 0, len(xs) - 1)
    print(xs)
    swap(xs, 1, len(xs) - 2)
    print(xs)
    let unsorted: List[Int] = [{", ".join(str(rng.randint(-5, 9)) for _ in range(n))}]
    sort(unsorted)
    print(unsorted)
    let words: List[Str] = [{", ".join('"' + w + '"' for w in words)}]
    print(join(words, "-"))
    print(reverse(words))
    print(split("a,b,c", ","))
    print(split_whitespace("  alpha\\tbeta\\n gamma  "))
    print(replace("banana", "na", "X"))
    print(trim("  padded  "))
    print(starts_with("héllo", "hé"))
    print(ends_with("héllo", "lo"))
    let text: Str = "{words[0]}"
    print(text[0])
    print(len(text))
    print(slice(text, 0, len(text)))
    print(slice(text, 1, len(text)))
    let m: Map[Str, Int] = {{"b": 2, "a": 1}}
    m["c"] = {rng.randint(0, 9)}
    m["a"] = 9
    print(m)
    print(keys(m))
    print(values(m))
    print(contains(m, "b"))
    print(get_or(m, "b", -1))
    print(get_or(m, "missing", -1))
    print(len(m))
    let p = Point({rng.randint(0, 9)}, {rng.randint(0, 9)})
    let q = bump(p)
    print(p)
    print(q)
    print(p == q)
    let named = Point(y=note("y", {rng.randint(0, 9)}), x=note("x", {rng.randint(0, 9)}))
    print(named)
    let named_again = Point(x=note("x2", {rng.randint(0, 9)}), y=note("y2", {rng.randint(0, 9)}))
    print(named_again)
    let items: List[Item] = [Num({rng.randint(0, 5)}), Text("x"), Empty()]
    print(reverse(items))
    for item in items:
        print(item)
    print(classify({rng.randint(-1, 5)}))
    print(classify({rng.randint(-1, 5)}))

main()
"""


def match_program(rng: random.Random) -> str:
    low = rng.randint(-5, 2)
    high = low + 3 + rng.randint(0, 3)
    return f"""enum Shape:
    Circle(radius: Int)
    Rect(width: Int, height: Int)
    Empty

var checks: Int = 0

fn seen() -> Bool:
    checks += 1
    return true

fn area(shape: Shape) -> Int:
    return match shape:
        Circle(r) if r > {rng.randint(0, 5)}: r * r
        Circle(r): r
        Rect(w, h) if w == h: w * h
        Rect(w, h): w + h
        Empty: 0

fn label(n: Int) -> Str:
    return match n:
        {low}: "low"
        {low + 1} | {low + 2}: "near"
        {low + 3}..={high}: "range"
        _ if seen(): "guarded"
        _: "other"

fn main():
    print(area(Circle({rng.randint(0, 9)})))
    print(area(Rect({rng.randint(0, 9)}, {rng.randint(0, 9)})))
    print(area(Empty()))
    print(label({low}))
    print(label({low + 1}))
    print(label({low + 4}))
    print(label({high + 10}))
    print(checks)
    let flag = false and seen()
    print(flag)
    print(checks)

main()
"""


SAFE_INTS = ["-9", "-7", "-3", "-1", "0", "1", "2", "3", "5", "7", "9", "11", "42"]
SAFE_WORDS = ['"a"', '"hello"', '"héllo"', '"é👋"', '"x y"', '""', '"banana"']


def nested_program(rng: random.Random) -> str:
    """Nested lists, maps, structs, and enums with aliasing and mutation."""
    first = [rng.randint(-9, 9) for _ in range(rng.randint(0, 4))]
    second = [rng.randint(-9, 9) for _ in range(rng.randint(0, 4))]
    key_low = rng.randint(-5, 2)
    key_high = key_low + rng.randint(1, 4)
    text_key = rng.choice(['"alpha"', '"beta"', '"é"'])
    map_value = rng.randint(-9, 9)
    box_values = [rng.randint(-9, 9) for _ in range(rng.randint(1, 4))]
    index = rng.randrange(len(box_values))
    return f"""struct Box:
    items: List[Int]
    label: Str

enum Tree:
    Leaf(value: Int)
    Branch(items: List[Int], tag: Str)

fn total(b: Box) -> Int:
    var sum = 0
    for item in b.items:
        sum += item
    return sum

fn grow(b: Box, amount: Int):
    push(b.items, amount)

fn size(t: Tree) -> Int:
    return match t:
        Leaf(value): value
        Branch(items, tag): len(items) + len(tag)

fn main():
    let rows: List[List[Int]] = [[{", ".join(map(str, first))}], [{", ".join(map(str, second))}], []]
    push(rows[2], {rng.randint(-9, 9)})
    rows[0][0] = {rng.randint(-9, 9)}
    print(rows)
    print(len(rows))
    print(len(rows[0]))
    print(rows[2][0])
    let m: Map[Str, List[Int]] = {{"a": [1], "b": []}}
    push(m["b"], {rng.randint(-9, 9)})
    m["c"] = rows[2]
    print(m)
    print(keys(m))
    print(len(m["b"]))
    let by_int: Map[Int, Str] = {{{key_low}: "low", {key_high}: "high"}}
    by_int[{key_low}] = "LOW"
    by_int[{key_high + 1}] = "new"
    print(by_int)
    print(keys(by_int))
    let boxes: List[Box] = [Box([{", ".join(map(str, box_values))}], {text_key})]
    grow(boxes[0], {rng.randint(-9, 9)})
    boxes[0].items[{index}] += 1
    print(boxes)
    print(total(boxes[0]))
    print(boxes[0].items[{index}])
    let copy = boxes[0]
    copy.label = "copied"
    print(boxes[0].label)
    print(copy.label)
    let trees: List[Tree] = [Leaf({map_value}), Branch([{", ".join(map(str, box_values))}], {text_key})]
    for tree in trees:
        print(tree)
        print(size(tree))
    print(rows == rows)
    print(boxes[0] == boxes[0])
    print(rows[0] == rows[0])
    let deep: List[Map[Str, Int]] = [{{"k": {map_value}}}, {{}}]
    deep[1]["n"] = {rng.randint(-9, 9)}
    print(deep)
    print(len(deep))

main()
"""


def display_program(rng: random.Random) -> str:
    """Recursive, cyclic, and structural-key display in both engines."""
    root_label = rng.choice(STR_LITERALS)
    child_label = rng.choice(STR_LITERALS)
    leaf_label = rng.choice(STR_LITERALS)
    depth = rng.randint(0, 60)
    radius = rng.choice(["0.0", "1.5", "-2.25"])
    first_tags = [rng.randint(-9, 9) for _ in range(rng.randint(0, 3))]
    second_tags = [rng.randint(-9, 9) for _ in range(rng.randint(0, 3))]
    key_id = rng.randint(-9, 9)
    other_id = key_id + rng.randint(1, 5)
    value_a = rng.randint(-9, 9)
    value_b = rng.randint(-9, 9)
    value_c = rng.randint(-9, 9)
    value_d = rng.randint(-9, 9)
    list_a = [1] + [rng.randint(-9, 9) for _ in range(rng.randint(0, 3))]
    list_b = [2] + [rng.randint(-9, 9) for _ in range(rng.randint(0, 3))]
    row_a = [rng.randint(-9, 9) for _ in range(rng.randint(0, 3))]
    row_b = [rng.randint(-9, 9) for _ in range(rng.randint(0, 3))]
    map_value = rng.randint(-9, 9)
    quoted = rng.sample(STR_LITERALS, rng.randint(2, 4))
    return f"""struct Node:
    label: Str
    children: List[Node]

struct Key:
    id: Int
    tags: List[Int]

enum Chain:
    End
    Link(next: Chain)

enum Shape:
    Circle(radius: Float)
    Empty

fn build(n: Int) -> Chain:
    if n == 0:
        return End()
    return Link(build(n - 1))

fn main():
    let root = Node(label={root_label}, children=[])
    let child = Node(label={child_label}, children=[])
    let leaf = Node(label={leaf_label}, children=[])
    push(root.children, child)
    push(child.children, leaf)
    push(leaf.children, root)
    print(root)
    print(len(str(root)))
    let self_node = Node(label="self", children=[])
    push(self_node.children, self_node)
    print(self_node)
    let chain = build({depth})
    print(chain)
    print(len(str(chain)))
    let by_key: Map[Key, Int] = {{Key({key_id}, [{", ".join(map(str, first_tags))}]): {value_a}, Key({other_id}, [{", ".join(map(str, second_tags))}]): {value_b}}}
    print(by_key)
    let by_list: Map[List[Int], Str] = {{[{", ".join(map(str, list_a))}]: "a", [{", ".join(map(str, list_b))}]: "b"}}
    print(by_list)
    let by_shape: Map[Shape, Int] = {{Circle({radius}): {value_c}, Empty(): {value_d}}}
    print(by_shape)
    let rows: List[List[Int]] = [[{", ".join(map(str, row_a))}], [{", ".join(map(str, row_b))}], []]
    print(rows)
    let maps: List[Map[Str, Int]] = [{{"a": {map_value}}}, {{}}]
    print(maps)
    let quoted: List[Str] = [{", ".join(quoted)}]
    print(quoted)
    print([root, leaf])
"""


def functions_program(rng: random.Random) -> str:
    """Typed parameters, early returns, recursion, and calls in conditions."""
    a = rng.choice(["0", "1", "3", "5", "8", "11", "14"])
    b = rng.choice(["1", "2", "3", "5", "7", "9"])
    n = rng.randint(0, 12)
    lo = rng.randint(-5, 2)
    hi = lo + rng.randint(0, 6)
    value = rng.randint(-9, 9)
    return f"""var shared_total = 10
var shared_other = 20

fn read_shared() -> Int:
    return shared_total

fn bump_shared() -> Int:
    shared_total = shared_total + 1
    return shared_total

fn bump_other() -> Int:
    shared_other = shared_other + 1
    return shared_other

fn gcd(a: Int, b: Int) -> Int:
    var x = a
    var y = b
    while y != 0:
        let next = x % y
        x = y
        y = next
    return abs(x)

fn fib(n: Int) -> Int:
    if n <= 1:
        return n
    return fib(n - 1) + fib(n - 2)

fn clamp(n: Int, low: Int, high: Int) -> Int:
    if n < low:
        return low
    elif n > high:
        return high
    return n

fn classify(n: Int) -> Str:
    if n < 0:
        return "negative"
    elif n == 0:
        return "zero"
    elif n < 10:
        return "small"
    else:
        return "large"

fn is_even(n: Int) -> Bool:
    return n % 2 == 0

fn pick(flag: Bool, left: Int, right: Int) -> Int:
    if flag:
        return left
    return right

fn sum_squares(n: Int) -> Int:
    var total = 0
    var i = 1
    while i <= n:
        total += i * i
        i += 1
    return total

fn count_down(n: Int) -> Int:
    var steps = 0
    for i in range(n + 1):
        if i == 2:
            continue
        steps += 1
    return steps

fn note(tag: Str) -> Unit:
    print(tag)

fn note_interp() -> Unit:
    print("unit-interp")

fn main():
    print(gcd({a}, {b}))
    print(fib({n}))
    print(clamp({value}, {lo}, {hi}))
    print(classify({value}))
    print(classify({rng.randint(-9, 20)}))
    print(is_even({rng.randint(-9, 9)}))
    print(pick({rng.choice(["true", "false"])}, {value}, {value + rng.randint(-3, 3)}))
    print(sum_squares({rng.randint(0, 9)}))
    print(count_down({rng.randint(0, 6)}))
    print(clamp(fib(6), 2, 7))
    print(gcd(fib(7), clamp({value}, 1, 9)))
    let k = {rng.randint(-5, 12)}
    if is_even(k) and k > 2:
        print("even-large")
    elif is_even(k) or k < 0:
        print("even-or-negative")
    else:
        print("odd-positive")
    let m = {rng.randint(-5, 12)}
    if not is_even(m) and m > 0:
        print("odd-positive")
    else:
        print("other")
    print(sum_squares(fib(5)))
    let seen = [1]
    print(type(push(seen, 2)), seen)
    let unit: Unit = note("unit-decl")
    print(unit)
    print(unit == note("unit-eq"))
    print(unit != note("unit-neq"))
    print(note("unit-left") == note("unit-right"))
    print("a{{note_interp()}}b")
    var shared_total = 100
    let shared_other = "caller-immutable"
    print(read_shared())
    print(bump_shared())
    print(shared_total)
    print(bump_other())
    print(shared_other)

main()
"""


def string_program(rng: random.Random) -> str:
    """Escapes, interpolation, indexing, and UTF-8 text builtins."""
    word = rng.choice(SAFE_WORDS)
    other = rng.choice(SAFE_WORDS)
    separator = rng.choice(['" "', '","', '"l"', '""', '"é"'])
    joiner = rng.choice(['"-"', '""', '" | "'])
    old = rng.choice(['"a"', '"l"', '"é"', '"na"'])
    new = rng.choice(['"X"', '""', '"-"', '"é"'])
    prefix = rng.choice(['"h"', '"é"', '""', '"a"'])
    suffix = rng.choice(['"o"', '"👋"', '""', '"a"'])
    index_word = rng.choice(['"hello"', '"héllo"', '"é👋"', '"banana"'])
    index = rng.randrange(len(index_word.strip('"')))
    number = rng.randint(-9, 99)
    return f"""fn describe(text: Str, count: Int) -> Str:
    return "text={{text}} count={{count}}"

fn main():
    let word: Str = {word}
    let other: Str = {other}
    let number: Int = {number}
    print("value={{word}} len={{len(word)}}")
    print("brace={{{{literal}}}}")
    print("tab\\there")
    print("line\\nbreak")
    print("quote=\\" slash=\\\\")
    print(word + other)
    print(replace({word}, {old}, {new}))
    print(trim("  padded  "))
    print(repeat({word}, 3))
    print(repeat({word}, 0))
    print(lines({word}))
    print(lines("a\\nb\\r\\nc"))
    print(join(lines("a\\nb\\r\\nc"), "|"))
    print(index_of("banana", "na"))
    print(index_of("héllo", "llo"))
    print(index_of("abc", ""))
    print(split({word}, {separator}))
    print(join(split({word}, {separator}), {joiner}))
    print(starts_with({word}, {prefix}))
    print(ends_with({word}, {suffix}))
    print({index_word}[{index}])
    print(len({index_word}))
    print(ord("A"))
    print(ord({index_word}[{index}]))
    print(chr(65 + {index}))
    print(chr(ord({index_word}[{index}])))
    print(describe({word}, {number}))
    print("nested={{describe(word, number)}}")
    print({word} == {other})
    print({word} != {other})
    print({word} < {other})
    print({word} > {other})
    print("literal {{{{braces}}}} and {number}")
    print(join([{word}, {other}], {joiner}))
    print(split("a,b,,c", ","))
    print(replace("banana", "na", "X"))

main()
"""


def numeric_program(rng: random.Random) -> str:
    """Checked integer arithmetic, float formatting, and conversions."""
    values = [rng.choice(SAFE_INTS) for _ in range(6)]
    divisor = rng.choice(["1", "2", "3", "7", "-2", "-3", "-7"])
    base = rng.choice(["-3", "-2", "0", "1", "2", "3", "5"])
    exponent = rng.choice(["0", "1", "2", "3", "4"])
    float_literals = ["0.0", "1.0", "-1.0", "1.5", "0.1", "1e300", "5e-324", "3.14159", "2.5"]
    float_a = rng.choice(float_literals)
    float_b = rng.choice(float_literals)
    nonneg = rng.choice(["0.0", "2.25", "4.0", "9.0", "1e300"])
    bounded = rng.choice(["0.0", "2.25", "4.0", "-3.5", "3.14159", "-0.5"])
    integral = rng.choice(["0.0", "1.0", "-1.0", "7.0", "-7.0", "42.0"])
    int_text = rng.choice(['" 12 "', '"+7"', '"-0"', '"007"', '"\u00a012\u00a0"'])
    float_text = rng.choice(
        [
            '"1."',
            '".5"',
            '"1.e3"',
            '".5e2"',
            '"1e-3"',
            '"\u20031.5\u2003"',
            '"inf"',
            '"-Infinity"',
            '"NaN"',
        ]
    )
    lines = [
        "fn square(n: Int) -> Int:",
        "    return n * n",
        "",
        "fn main():",
    ]
    for value in values:
        kind = rng.randrange(10)
        if kind == 0:
            lines.append(f"    print(({value} + {rng.choice(SAFE_INTS)}) * {rng.choice(SAFE_INTS)})")
        elif kind == 1:
            lines.append(f"    print({value} // {divisor})")
        elif kind == 2:
            lines.append(f"    print({value} % {divisor})")
        elif kind == 3:
            lines.append(f"    print({base} ** {exponent})")
        elif kind == 4:
            lines.append(f"    print(min({value}, {rng.choice(SAFE_INTS)}))")
        elif kind == 5:
            lines.append(f"    print(max({value}, {rng.choice(SAFE_INTS)}))")
        elif kind == 6:
            lines.append(f"    print(abs({value}))")
        elif kind == 7:
            lines.append(f"    print(square({value}))")
        elif kind == 8:
            lines.append(f"    print(float({value}) / {rng.choice(['1.0', '2.0', '-3.0', '0.5'])})")
        else:
            lines.append(f"    print({value} {rng.choice(['<', '<=', '>', '>=', '==', '!='])} {rng.choice(SAFE_INTS)})")
    lines.extend(
        [
            f"    print({float_a})",
            f"    print({float_a} + {float_b})",
            f"    print({float_a} * {float_b})",
            f"    print({float_a} {rng.choice(['<', '<=', '>', '>=', '==', '!='])} {float_b})",
            f"    print(sqrt({nonneg}))",
            f"    print(floor({bounded}))",
            f"    print(ceil({bounded}))",
            f"    print(int({integral}))",
            f"    print(float({rng.choice(SAFE_INTS)}))",
            f"    print(int({int_text}))",
            f"    print(float({float_text}))",
            f"    print(1.0 / 3.0)",
            f"    print(0.1 + 0.2)",
            "    print(min(-0.0, 0.0), max(-0.0, 0.0), min(0.0, -0.0), max(0.0, -0.0))",
            f"    print(min({float_a}, {float_b}), max({float_a}, {float_b}))",
            '    let nan = float("NaN")',
            "    print(min(nan, 1.0), max(nan, 1.0), min(1.0, nan), max(1.0, nan))",
        ]
    )
    return "\n".join(lines) + "\n\nmain()\n"


def control_program(rng: random.Random) -> str:
    """Loops, break/continue, early returns, match statements, and guards."""
    n = rng.randint(3, 7)
    values = [str(rng.randint(-5, 9)) for _ in range(n)]
    target = rng.choice(values + ["99"])
    while_limit = rng.randint(2, 6)
    guard_limit = rng.randint(1, 4)
    negative = rng.choice(["-3", "-2", "-1"])
    left = rng.randint(-5, 9)
    right = rng.randint(-5, 9)
    delta = rng.randint(-3, 5)
    return f"""struct Pair:
    left: Int
    right: Int

enum Signal:
    Stop(code: Int)
    Go(step: Int)
    Idle

fn classify(n: Int) -> Str:
    if n < 0:
        return "negative"
    elif n == 0:
        return "zero"
    elif n < 3:
        return "small"
    else:
        return "large"

fn find(xs: List[Int], target: Int) -> Int:
    var index = 0
    for x in xs:
        if x == target:
            return index
        index += 1
    return -1

fn apply(signal: Signal, value: Int) -> Int:
    return match signal:
        Stop(code): value - code
        Go(step): value + step
        Idle: value

fn under(limit: Int, counter: List[Int]) -> Bool:
    counter[0] += 1
    return counter[0] < limit

fn guard(counter: List[Int]) -> Bool:
    counter[0] += 1
    return counter[0] % 2 == 1

fn scan(xs: List[Int]) -> Int:
    for x in xs:
        match x:
            0:
                return 0
            _:
                if x > 5:
                    return x
    return -1

fn first_negative(xs: List[Int]) -> Int:
    var index = 0
    while index < len(xs):
        if xs[index] < 0:
            return index
        index += 1
    return -1

fn main():
    let xs: List[Int] = [{", ".join(values)}]
    print(find(xs, {target}))
    print(find(xs, 99))
    print(scan(xs))
    print(first_negative(xs))
    print(classify(-3))
    print(classify(0))
    print(classify(2))
    print(classify(9))
    print(apply(Stop(2), 10))
    print(apply(Go(3), 10))
    print(apply(Idle(), 10))
    var i = 0
    var total = 0
    while i < {while_limit} and total < 40:
        i += 1
        if i % 2 == 0:
            continue
        total += i
        if total > 20:
            break
    print(i)
    print(total)
    if len(xs) > 0:
        let total = 100
        print(total)
    print(total)
    var counter = [0]
    while under({guard_limit + 2}, counter):
        total += counter[0]
    print(total)
    print(counter[0])
    var seen = 0
    for x in xs:
        if x < 0:
            continue
        if x > 5:
            break
        seen += x
    print(seen)
    var pairs = 0
    for a in range(0, 3):
        for b in range(0, 3):
            if b == a:
                continue
            if b > 1:
                break
            pairs += 1
    print(pairs)
    for k in range(5, 0, {negative}):
        print(k)
    var matched = 0
    for s in [0, 1, 2, 3]:
        match s:
            0:
                continue
            1:
                matched += 1
            2:
                break
            _:
                matched += 10
    print(matched)
    let m: Map[Str, Int] = {{"a": 1, "b": 2, "c": 3}}
    var keysum = 0
    var removed = 0
    for k in m:
        keysum += m[k]
        if remove(m, k):
            removed += 1
    print(keysum)
    print(removed)
    print(m)
    let pair = Pair({left}, {right})
    pair.left += {delta}
    pair.right *= 2
    print(pair)
    let guard_counter = [0]
    match 2:
        1 | 2 if guard(guard_counter):
            print("guarded")
        _:
            print("fallback")
    print(guard_counter[0])
    print("done")

main()
"""


def result_program(rng: random.Random) -> str:
    """Result-enum propagation: `?` unwraps or returns the same value."""
    threshold = rng.choice(["0", "1", "2", "3", "5"])
    scale = rng.choice(["1", "2", "3", "7"])
    error_base = rng.choice(["100", "200", "500", "-10"])
    values = [rng.choice(SAFE_INTS) for _ in range(6)]
    items = ", ".join(values)
    return f"""enum Outcome:
    Ok(value: Int)
    Err(code: Int)

fn parse(n: Int) -> Outcome:
    if n < {threshold}:
        return Err({error_base} + n)
    return Ok(n * {scale})

fn compute(n: Int) -> Outcome:
    let value = parse(n)?
    return Ok(value + 1)

fn accumulate() -> Outcome:
    var total = 0
    for n in [{items}]:
        let value = parse(n)?
        total += value
    return Ok(total)

fn assign(n: Int) -> Outcome:
    var value = 0
    value = parse(n)?
    return Ok(value)

fn discard(n: Int) -> Outcome:
    parse(n)?
    return Ok(-1)

fn main():
    print(compute({values[0]}))
    print(compute({values[1]}))
    print(accumulate())
    print(assign({values[2]}))
    print(discard({values[3]}))
    print(compute({values[4]}))
    print(compute({values[5]}))
"""


def error_program(rng: random.Random) -> str:
    """Runtime-error agreement: both engines must fail at the same point."""
    cases = [
        "    print(xs[9])",
        '    print("ab"[5])',
        "    print(xs[-1])",
        '    print(m["missing"])',
        '    print("partial", sqrt(-1.0))',
        "    print(1 // 0)",
        "    print(1 % 0)",
        "    print(9223372036854775807 + 1)",
        "    print(-(-9223372036854775807 - 1))",
        "    print(int(1.5))",
        "    print(sqrt(-1.0))",
        '    print(float("0x1p3"))',
        '    print(float("nan(1)"))',
        '    print(float("1e"))',
        '    print(int("12x"))',
        '    print(int("1_0"))',
        '    print(int("9223372036854775808"))',
        "    let empty: List[Int] = []\n    print(pop(empty))",
        "    swap(xs, 9, 0)",
        "    swap(xs, 0, -1)",
        "    assert(false)",
        "    print(type(assert(false)))",
        "    print(bool(bool_side_int()))",
        "    print(early_global_write())",
    ]
    return f"""fn bool_side_int() -> Int:
    print("bool-side")
    return 1

fn early_global_write() -> Int:
    print("early-global")
    late_global = 1
    return 0

fn main():
    print("start")
    let xs: List[Int] = [1, 2, 3]
    let m: Map[Str, Int] = {{"a": 1}}
    print(len(xs))
    print(m["a"])
{cases[rng.randrange(len(cases))]}

main()
var late_global = 7
"""


def global_program(rng: random.Random) -> str:
    """Global declaration order: writes before and after the declaration."""
    value = rng.randint(-9, 9)
    delta = rng.randint(1, 5)
    if rng.random() < 0.5:
        # The function runs before the global's declaration statement, so the
        # interpreter evaluates the effectful right side and then raises R0009.
        return f"""fn note(value: Int) -> Int:
    print("note", value)
    return value + {delta}

fn write_early() -> Int:
    print("write-early")
    late = note({value})
    return 0

print(write_early())
var late = {value}
print(late)
"""
    # The declaration runs first, so the same write succeeds.
    return f"""fn note(value: Int) -> Int:
    print("note", value)
    return value + {delta}

fn write_late() -> Int:
    print("write-late")
    late = note({value})
    return late

var late = {value}
print(write_late())
print(late)
"""


def tuple_program(rng: random.Random) -> str:
    """Tuple construction, field access, destructuring, display, and equality."""
    a = rng.randint(-9, 9)
    b = rng.randint(-9, 9)
    text = rng.choice(["alpha", "beta", "gamma"])
    flag = rng.choice(["true", "false"])
    index = rng.randrange(2)
    steps = rng.randint(0, 5)
    return f"""struct PairBox:
    pair: (Int, Str)
    items: List[(Int, Int)]

enum Wrapped:
    One(value: (Int, Str))
    None

fn make_pair(value: Int) -> (Int, Str):
    print("make", value)
    return (value, "{text}")

fn sum_pair((left, right): (Int, Int)) -> Int:
    return left + right

fn describe_param((value, (text, flag)): (Int, (Str, Bool))) -> Str:
    if flag:
        return text
    return str(value)

fn ignore_param(_: Int, (_, value): (Int, Str)) -> Str:
    return value

fn recurse_param((n, acc): (Int, Int)) -> Int:
    if n <= 0:
        return acc
    return recurse_param((n - 1, acc + n))

let (global_a, global_b) = ({a}, "{text}")
var (global_c, _) = ({b}, 0)

fn main():
    let pair = ({a}, "{text}")
    print(pair)
    print(pair.0)
    print(pair.1)
    let (first, second) = pair
    print(first)
    print(second)
    let nested = ({b}, (pair.1, {flag}))
    print(nested)
    let (n, (s, f)) = nested
    print(n)
    print(s)
    print(f)
    print(make_pair({a + b}))
    print(make_pair({a - b}).1)
    print(sum_pair(({a}, {b})))
    print(describe_param(({a}, ("{text}", {flag}))))
    print(ignore_param(0, ({a}, "{text}")))
    print(recurse_param(({steps}, 0)))
    var loop_total = 0
    for (left, right) in [(1, 2), ({a}, {b})]:
        loop_total = loop_total + left + right
        print("loop", left, right)
    print("loop-total", loop_total)
    for (value, (loop_text, loop_flag)) in [({a}, ("{text}", {flag}))]:
        print("loop-nested", value, loop_text, loop_flag)
    for (_, value) in [(0, {b}), (1, {a})]:
        print("loop-wild", value)
    for _ in range(2):
        print("loop-range")
    let xs: List[(Int, Str)] = [(1, "one"), ({a}, "{text}")]
    print(xs)
    print(xs[{index}])
    print(contains(xs, ({a}, "{text}")))
    print(index_of(xs, ({a}, "{text}")))
    let table: Map[(Int, Str), Int] = {{({a}, "{text}"): {b}}}
    print(table)
    print(table[({a}, "{text}")])
    for (key, label) in table:
        print("loop-key", key, label)
    let box = PairBox(pair, [(1, 2), ({a}, {b})])
    print(box)
    print(box.pair.1)
    print(box == PairBox(pair, [(1, 2), ({a}, {b})]))
    let wrapped = One(({b}, "{text}"))
    print(wrapped)
    print(wrapped == One(({b}, "{text}")))
    print("value={{pair}} nested={{nested}}")
    print(pair == ({a}, "{text}"))
    print(pair != ({a + 1}, "{text}"))
    let single = ({a},)
    print(single)
    print(single == ({a},))
    global_c = global_c + 1
    print(global_a, global_b, global_c)
    match (pair.0, pair.1):
        (1, text):
            print("pattern one", text)
        (n, text) if n < 0:
            print("pattern negative", text)
        (n, _):
            print("pattern other", n)
    match (nested.0, (nested.1.0, nested.1.1)):
        (value, (text, flag)):
            print("pattern nested", value, text, flag)
    match (pair.0, pair.1):
        (1, text) | (2, text):
            print("pattern or", text)
        _:
            print("pattern or other")
    let chosen = match (pair.0, pair.1):
        (0, text): text
        (n, _): "non-zero"
    print(chosen)

main()
"""


GENERATORS = [
    expression_program,
    collection_program,
    match_program,
    nested_program,
    display_program,
    functions_program,
    string_program,
    numeric_program,
    result_program,
    error_program,
    control_program,
    global_program,
    tuple_program,
]


def compiler_available(compiler: str) -> bool:
    try:
        return subprocess.run(
            [compiler, "--version"], capture_output=True, timeout=30
        ).returncode == 0
    except (OSError, subprocess.SubprocessError):
        return False


class CaseResult(NamedTuple):
    """Observed outcome of one interpreter/native comparison."""

    interp_code: int
    interp_out: str
    build_code: int
    build_err: str
    native_code: int | None
    native_out: str
    native_err: str

    def failed(self) -> bool:
        if self.build_code != 0:
            # Both engines rejecting the program is agreement, not a defect.
            return not (self.interp_code == 1 and self.build_code == 1)
        return (self.interp_code, self.interp_out) != (self.native_code, self.native_out)

    def signature(self) -> tuple[int, int, int | None]:
        """Failure category used to keep a shrink step on the same defect."""
        return (self.interp_code, self.build_code, self.native_code)


def run(command: list[str], cwd: Path, timeout: int) -> tuple[int, str, str]:
    try:
        completed = subprocess.run(
            command, cwd=cwd, capture_output=True, text=True, timeout=timeout
        )
    except subprocess.TimeoutExpired as error:
        stdout = error.stdout or ""
        stderr = error.stderr or ""
        if isinstance(stdout, bytes):
            stdout = stdout.decode("utf-8", "replace")
        if isinstance(stderr, bytes):
            stderr = stderr.decode("utf-8", "replace")
        return 124, stdout, f"timeout after {timeout}s\n{stderr}"
    return completed.returncode, completed.stdout, completed.stderr


def execute_case(binary: Path, source: str, timeout: int) -> CaseResult:
    with tempfile.TemporaryDirectory(prefix="vantyx-diff-") as temp:
        directory = Path(temp)
        path = directory / "main.vtx"
        path.write_text(source)
        executable = directory / "program"
        interp_code, interp_out, _ = run(
            [str(binary), "run", str(path)], Path.cwd(), timeout
        )
        build_code, _, build_err = run(
            [str(binary), "build", str(path), "-o", str(executable)],
            Path.cwd(),
            timeout,
        )
        if build_code != 0:
            return CaseResult(
                interp_code, interp_out, build_code, build_err, None, "", ""
            )
        native_code, native_out, native_err = run(
            [str(executable)], Path.cwd(), timeout
        )
        return CaseResult(
            interp_code,
            interp_out,
            build_code,
            build_err,
            native_code,
            native_out,
            native_err,
        )


def describe(result: CaseResult) -> str:
    if result.build_code != 0:
        return (
            f"native build failed ({result.build_code}) while the interpreter "
            f"exited {result.interp_code}\n{result.build_err[:800]}"
        )
    return (
        f"interpreter=({result.interp_code}, {result.interp_out!r})\n"
        f"native=({result.native_code}, {result.native_out!r})\n"
        f"native stderr: {result.native_err[:400]}"
    )


def shrink_source(
    binary: Path,
    source: str,
    signature: tuple[int, int, int | None],
    timeout: int,
    budget: int,
) -> tuple[str, int]:
    """Greedily remove lines while preserving the failure category.

    This is a bounded, line-oriented delta debugger. It cannot split a line,
    so some generated programs shrink less than a syntax-aware minimizer could.
    Every candidate must still be a failure with the same exit-code signature;
    compile-error candidates are skipped.
    """
    lines = source.splitlines(keepends=True)
    attempts = 0
    chunk = max(1, len(lines) // 2)
    while attempts < budget and len(lines) > 1:
        removed = False
        start = 0
        while start < len(lines) and attempts < budget:
            candidate_lines = lines[:start] + lines[start + chunk :]
            if candidate_lines:
                attempts += 1
                result = execute_case(binary, "".join(candidate_lines), timeout)
                if result.failed() and result.signature() == signature:
                    lines = candidate_lines
                    chunk = max(1, len(lines) // 2)
                    removed = True
                    break
            start += chunk
        if not removed:
            if chunk == 1:
                break
            chunk = max(1, chunk // 2)
    return "".join(lines), attempts


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", default="target/debug/vantyx")
    parser.add_argument("--iterations", type=int, default=100)
    parser.add_argument("--seed", type=int, default=1)
    parser.add_argument("--timeout", type=int, default=120)
    parser.add_argument(
        "--compiler",
        default=os.environ.get("VANTYX_CC", "clang"),
        help="C compiler used for native builds (default: clang or VANTYX_CC)",
    )
    parser.add_argument(
        "--save-failures",
        default="",
        help="directory to write failing programs into",
    )
    parser.add_argument(
        "--shrink",
        action="store_true",
        help="minimize each failing program with a bounded line delta debugger",
    )
    parser.add_argument(
        "--shrink-budget",
        type=int,
        default=150,
        help="maximum interpreter/native comparisons spent shrinking one failure",
    )
    args = parser.parse_args()

    binary = Path(args.binary)
    if not binary.exists():
        print(f"error: binary not found: {binary}", file=sys.stderr)
        return 2
    if not compiler_available(args.compiler):
        print(
            f"skipping differential fuzz: no C compiler available ({args.compiler})",
            file=sys.stderr,
        )
        return 0

    failures = 0
    rejected = 0
    for index in range(args.iterations):
        rng = random.Random(args.seed + index)
        generator = GENERATORS[index % len(GENERATORS)]
        source = generator(rng)
        result = execute_case(binary, source, args.timeout)
        if not result.failed():
            if result.interp_code == 1 and result.build_code == 1:
                rejected += 1
            continue
        failures += 1
        print(f"FAIL seed={args.seed + index} generator={generator.__name__}")
        print(describe(result))
        print("--- program ---")
        print(source)
        print("--- end ---")
        if args.save_failures:
            target = Path(args.save_failures)
            target.mkdir(parents=True, exist_ok=True)
            stem = f"failure-seed-{args.seed + index}"
            (target / f"{stem}.vtx").write_text(source)
        if args.shrink:
            minimized, attempts = shrink_source(
                binary,
                source,
                result.signature(),
                args.timeout,
                args.shrink_budget,
            )
            print(
                f"--- minimized after {attempts} comparisons "
                f"({len(source.splitlines())} -> {len(minimized.splitlines())} lines) ---"
            )
            print(minimized)
            print("--- end minimized ---")
            if args.save_failures:
                (target / f"{stem}.min.vtx").write_text(minimized)
        if failures >= 5:
            break

    passed = args.iterations - failures - rejected
    print(
        f"{passed}/{args.iterations} differential cases agree "
        f"({rejected} rejected by both engines)"
    )
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
