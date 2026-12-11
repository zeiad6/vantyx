//! Differential tests: the interpreter and the native C backend must agree.
//!
//! These tests require a C compiler (`clang` by default, override with
//! `VANTYX_CC`). If no compiler is available they skip rather than fail.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct Engines {
    interpreter: Output,
    build: Output,
    native: Option<Output>,
    executable: PathBuf,
}

fn compiler_available() -> bool {
    let compiler = std::env::var("VANTYX_CC").unwrap_or_else(|_| "clang".to_string());
    Command::new(compiler)
        .arg("--version")
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

/// Private root for test workspaces and child-process temporary files.
///
/// Cargo provides `CARGO_TARGET_TMPDIR` for integration tests. Keeping both
/// workspaces and `TMPDIR`/`TMP`/`TEMP` there means an external cleanup of the
/// process temp directory cannot remove files while clang is linking.
fn test_root() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let base = std::env::var_os("VANTYX_TEST_TMPDIR")
            .map(PathBuf::from)
            .or_else(|| option_env!("CARGO_TARGET_TMPDIR").map(PathBuf::from))
            .unwrap_or_else(std::env::temp_dir);
        let root = base.join(format!("vantyx-tests-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("create test temp root");
        root
    })
}

/// A `vantyx` command whose compiler children keep temporary files inside the
/// suite-private root instead of the process temp directory.
fn vantyx_command() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_vantyx"));
    command
        .env("TMPDIR", test_root())
        .env("TMP", test_root())
        .env("TEMP", test_root());
    command
}

fn workspace(name: &str, source: &str) -> PathBuf {
    let directory = test_root().join(format!(
        "native-{}-{}",
        COUNTER.fetch_add(1, Ordering::Relaxed),
        name
    ));
    fs::create_dir_all(&directory).expect("create temp dir");
    fs::write(directory.join("main.vtx"), source).expect("write source");
    directory
}

fn has_atomic_temp(directory: &Path) -> bool {
    fs::read_dir(directory)
        .expect("read directory")
        .any(|entry| {
            entry
                .expect("directory entry")
                .file_name()
                .to_string_lossy()
                .starts_with(".vantyx-tmp-")
        })
}

fn run_engines(name: &str, source: &str) -> Option<Engines> {
    let directory = workspace(name, source);
    run_engines_in(directory, name)
}

fn run_engines_in(directory: PathBuf, name: &str) -> Option<Engines> {
    run_engines_in_mode(directory, name, false)
}

fn run_engines_with_cwd(name: &str, source: &str) -> Option<Engines> {
    let directory = workspace(name, source);
    run_engines_in_mode(directory, name, true)
}

fn run_engines_in_mode(directory: PathBuf, name: &str, run_in_directory: bool) -> Option<Engines> {
    if !compiler_available() {
        eprintln!("skipping native test `{name}`: no C compiler available");
        return None;
    }
    let source_path = directory.join("main.vtx");
    let executable = directory.join("program");

    let mut interpreter_command = vantyx_command();
    interpreter_command.arg("run").arg(&source_path);
    if run_in_directory {
        interpreter_command.current_dir(&directory);
    }
    let interpreter = interpreter_command.output().expect("run interpreter");

    let build = vantyx_command()
        .arg("build")
        .arg(&source_path)
        .arg("-o")
        .arg(&executable)
        .output()
        .expect("run native build");

    let native = if build.status.success() {
        let mut native_command = Command::new(&executable);
        if run_in_directory {
            native_command.current_dir(&directory);
        }
        Some(native_command.output().expect("run native executable"))
    } else {
        None
    };

    Some(Engines {
        interpreter,
        build,
        native,
        executable,
    })
}

fn assert_same(name: &str, source: &str) {
    let Some(engines) = run_engines(name, source) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "native build failed for `{name}`:\n{}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines
        .native
        .expect("native output after successful build");
    assert_eq!(
        engines.interpreter.status.code(),
        native.status.code(),
        "exit code differs for `{name}`\ninterpreter stderr:\n{}\nnative stderr:\n{}",
        String::from_utf8_lossy(&engines.interpreter.stderr),
        String::from_utf8_lossy(&native.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        String::from_utf8_lossy(&native.stdout),
        "stdout differs for `{name}`"
    );
    let _ = engines.executable;
}

#[test]
fn hello_world_matches() {
    assert_same("hello", "fn main():\n    print(\"Hello, native!\")\n");
}

#[test]
fn arithmetic_matches() {
    assert_same(
        "arithmetic",
        "fn main():\n\
         \x20   print(2 + 3 * 4)\n\
         \x20   print((2 + 3) * 4)\n\
         \x20   print(7 / 2)\n\
         \x20   print(7 // 2)\n\
         \x20   print(-7 // 2)\n\
         \x20   print(7 % 3)\n\
         \x20   print(2 ** 10)\n\
         \x20   print(1.5 + 2.25)\n\
         \x20   print(10.0 / 4.0)\n\
         \x20   print(10.0 % 4.0)\n\
         \x20   print(2.0 ** 3.0)\n\
         \x20   print(-(5))\n\
         \x20   print(not false)\n",
    );
}

#[test]
fn recursion_matches() {
    assert_same(
        "factorial",
        "fn fact(n: Int) -> Int:\n\
         \x20   if n <= 1:\n\
         \x20       return 1\n\
         \x20   return n * fact(n - 1)\n\n\
         fn main():\n\
         \x20   for n in range(11):\n\
         \x20       print(\"{n}! = {fact(n)}\")\n",
    );
}

#[test]
fn control_flow_matches() {
    assert_same(
        "control",
        "fn classify(n: Int) -> Str:\n\
         \x20   if n < 0:\n\
         \x20       return \"negative\"\n\
         \x20   elif n == 0:\n\
         \x20       return \"zero\"\n\
         \x20   else:\n\
         \x20       return \"positive\"\n\n\
         fn main():\n\
         \x20   for n in range(-2, 3):\n\
         \x20       print(classify(n))\n\
         \x20   var i = 0\n\
         \x20   while i < 10:\n\
         \x20       i = i + 1\n\
         \x20       if i % 2 == 0:\n\
         \x20           continue\n\
         \x20       if i > 7:\n\
         \x20           break\n\
         \x20       print(i)\n",
    );
}

#[test]
fn structs_and_nested_display_match() {
    assert_same(
        "structs",
        "struct Point:\n\
         \x20   x: Int\n\
         \x20   y: Int\n\n\
         struct Segment:\n\
         \x20   start: Point\n\
         \x20   end: Point\n\
         \x20   label: Str\n\n\
         fn length_squared(p: Point) -> Int:\n\
         \x20   return p.x * p.x + p.y * p.y\n\n\
         fn main():\n\
         \x20   let a = Point(x=3, y=4)\n\
         \x20   let b = Point(0, 0)\n\
         \x20   b.x = 6\n\
         \x20   b.y = 8\n\
         \x20   let s = Segment(start=a, end=b, label=\"diag\")\n\
         \x20   print(a)\n\
         \x20   print(s)\n\
         \x20   print(\"sum = {a.x + b.y}\")\n\
         \x20   print(length_squared(a))\n\
         \x20   s.start.x = 10\n\
         \x20   print(a)\n",
    );
}

#[test]
fn globals_and_mutation_match() {
    assert_same(
        "globals",
        "var total = 0\n\n\
         fn add(n: Int) -> Unit:\n\
         \x20   total = total + n\n\n\
         fn main():\n\
         \x20   add(3)\n\
         \x20   add(4)\n\
         \x20   print(total)\n\
         \x20   total = total * 2\n\
         \x20   print(total)\n\n\
         main()\n",
    );
}

#[test]
fn bool_and_unit_nested_display_match() {
    // Bool and Unit renderings are static strings at top level. Inside
    // collections, struct fields, and enum payloads they must be heap-owned
    // temporaries so the display builder can free them after copying.
    assert_same(
        "bool-unit-display",
        r#"enum Flag:
    On
    Off
    Both(a: Bool, b: Bool)

struct Pair:
    left: Bool
    right: Bool

fn nothing() -> Unit:
    return

fn main():
    let pair = Pair(left=true, right=false)
    print(pair)
    let flags: List[Flag] = [On(), Off(), Both(true, false)]
    print(flags)
    let units: List[Unit] = [nothing(), nothing()]
    print(units)
    let bools: Map[Bool, Bool] = {true: false, false: true}
    print(bools)
    let nested: List[List[Bool]] = [[true, false], []]
    print(nested)
    let nested_units: Map[Bool, List[Unit]] = {true: units, false: []}
    print(nested_units)
    let structural: Map[Pair, List[Bool]] = {pair: [true]}
    print(structural)
"#,
    );
}

#[test]
fn nested_display_temporaries_are_freed_in_generated_c() {
    // The differential test above proves behavior; this one pins the ownership
    // shape in the emitted C so a future edit cannot silently drop the frees.
    let source = r#"enum Flag:
    On
    Off

struct Pair:
    left: Bool
    right: Bool

fn nothing() -> Unit:
    return

fn main():
    let pair = Pair(left=true, right=false)
    print(pair)
    let flags: List[Flag] = [On(), Off()]
    print(flags)
    let units: List[Unit] = [nothing()]
    print(units)
    let bools: Map[Bool, Bool] = {true: false}
    print(bools)
"#;
    let compiled = vantyx::compile(source);
    assert!(
        !compiled.has_errors(),
        "codegen fixture failed to compile:\n{}",
        compiled.render("main.vtx", source)
    );
    let program = compiled.program.expect("parsed program");
    let model = compiled.model.expect("checked model");
    let ir = vantyx::ir::build(&program, &model).expect("IR build");
    let c = vantyx::codegen_c::emit(&ir, "main.vtx", source);

    assert!(c.contains("static vantyx_str vantyx_str_from_bool_owned(bool value)"));
    assert!(c.contains("static vantyx_str vantyx_str_from_unit_owned(void)"));
    assert!(c.contains("static void vantyx_display_free(vantyx_str value)"));
    assert!(
        c.contains("vantyx_str rendered = vantyx_value_display(item, list->elem_desc, depth + 1);")
    );
    assert!(c.contains("vantyx_display_free(rendered);"));
    assert!(c.contains("vantyx_display_free(rendered_key);"));
    assert!(c.contains("vantyx_display_free(rendered_value);"));
    assert!(
        c.contains("vantyx_display_free(vantyx_field_"),
        "struct/enum display fields must free their rendered temporaries"
    );
    assert!(c.contains("case VANTYX_T_BOOL: return vantyx_str_from_bool_owned("));
    assert!(c.contains("case VANTYX_T_UNIT: return vantyx_str_from_unit_owned();"));
}

#[test]
fn print_owned_display_temporaries_match() {
    // Freeing a statically owned print rendering must not change bytes,
    // evaluation order, or exit behavior for any supported argument type.
    assert_same(
        "print-owned-display",
        r#"enum Shape:
    Circle(radius: Int)
    Empty

struct Point:
    x: Int
    y: Int

fn nothing() -> Unit:
    return

fn main():
    print(1, 2.5, [1, 2, 3])
    print({"a": 1, "b": 2})
    print(Point(x=1, y=2))
    print(Circle(3), Empty())
    print("text", true, nothing())
    let items = [10, 20]
    print(items, items)
    print(0.0, -0.0, 1.0 / 3.0)
"#,
    );
}

#[test]
fn print_reclaims_owned_display_temporaries_in_generated_c() {
    // Pin the ownership split: Int/Float/List/Map/Struct/Enum renderings are
    // fresh heap strings and must be freed after writing, while Str borrows
    // the argument, Bool/Unit return static literals, and freeing those would
    // be undefined behavior.
    let source = r#"enum Shape:
    Circle(radius: Int)
    Empty

struct Point:
    x: Int
    y: Int

fn nothing() -> Unit:
    return

fn main():
    print(1)
    print(1.5)
    print([1, 2])
    print({"a": 1})
    print(Point(x=1, y=2))
    print(Circle(3))
    print("text")
    print(true)
    print(nothing())
"#;
    let compiled = vantyx::compile(source);
    assert!(
        !compiled.has_errors(),
        "codegen fixture failed to compile:\n{}",
        compiled.render("main.vtx", source)
    );
    let program = compiled.program.expect("parsed program");
    let model = compiled.model.expect("checked model");
    let ir = vantyx::ir::build(&program, &model).expect("IR build");
    let c = vantyx::codegen_c::emit(&ir, "main.vtx", source);

    assert!(c.contains("static void vantyx_print_owned(vantyx_str text)"));
    assert!(c.contains("vantyx_print_owned(vantyx_str_from_int("));
    assert!(c.contains("vantyx_print_owned(vantyx_str_from_float("));
    assert!(c.contains("vantyx_print_owned(vantyx_list_to_str("));
    assert!(c.contains("vantyx_print_owned(vantyx_map_to_str("));
    assert!(c.contains("vantyx_print_owned(vantyx_display_Point("));
    assert!(c.contains("vantyx_print_owned(vantyx_display_Shape("));
    assert!(
        !c.contains("vantyx_print_owned(vantyx_str_from_bool("),
        "Bool renderings are static literals and must not be freed"
    );
    assert!(
        !c.contains("vantyx_print_owned(vantyx_str_from_unit("),
        "Unit renderings are static literals and must not be freed"
    );
    let text_calls = c.matches("vantyx_print_text(vantyx_print_arg_").count();
    assert_eq!(
        text_calls, 1,
        "only the Str argument should keep the borrowed printer"
    );
}

#[test]
fn recursive_copy_stream_buffer_is_heap_allocated() {
    // GCC inlines the stream helper into the recursive directory walker. A
    // 64 KiB stack buffer there produced 65,824-byte frames and a SIGSEGV at
    // the 128-level copy-depth cap under GCC -O2, so the buffer must stay on
    // the heap regardless of inlining decisions.
    let source = "fn main():\n    copy_file(\"from\", \"to\")\n";
    let compiled = vantyx::compile(source);
    assert!(
        !compiled.has_errors(),
        "codegen fixture failed to compile:\n{}",
        compiled.render("main.vtx", source)
    );
    let program = compiled.program.expect("parsed program");
    let model = compiled.model.expect("checked model");
    let ir = vantyx::ir::build(&program, &model).expect("IR build");
    let c = vantyx::codegen_c::emit(&ir, "main.vtx", source);

    assert!(
        c.contains("char* buffer = (char*)vantyx_alloc(65536);"),
        "the copy buffer must be heap-allocated"
    );
    assert!(
        !c.contains("char buffer[65536];"),
        "a 64 KiB stack buffer can be inlined into the recursive copy walker"
    );
}

#[test]
fn print_reclaims_provably_fresh_strings_in_generated_c() {
    // `Str` print arguments are normally borrowed, but concatenations,
    // interpolation, conversions, and allocating builtins produce a fresh
    // heap string. Free exactly those; a literal, binding, string index, or
    // a builtin that may return its input must keep the borrowed printer.
    let source = r#"fn main():
    let s = "x"
    print("a" + s)
    print(s)
    print(str(1))
    print(str("borrowed"))
    print(str(true))
    print(trim("  " + s))
    print(trim(s))
    print(trim("x"))
    print(chr(65))
    print(slice("abc", 1, 2))
    print(replace("abc", "b", "X"))
    print(join(["a", "b"], "-"))
    print(repeat("ab", 1))
    print(path_join("a", "b"))
    print("abc"[0])
    print(split_whitespace("a b")[0])
"#;
    let compiled = vantyx::compile(source);
    assert!(
        !compiled.has_errors(),
        "codegen fixture failed to compile:\n{}",
        compiled.render("main.vtx", source)
    );
    let program = compiled.program.expect("parsed program");
    let model = compiled.model.expect("checked model");
    let ir = vantyx::ir::build(&program, &model).expect("IR build");
    let c = vantyx::codegen_c::emit(&ir, "main.vtx", source);

    let owned = c.matches("vantyx_print_owned(vantyx_print_arg_").count();
    let borrowed = c.matches("vantyx_print_text(vantyx_print_arg_").count();
    assert_eq!(owned, 8, "unexpected fresh-string reclamation sites");
    assert_eq!(borrowed, 8, "unexpected borrowed-string print sites");
}

#[test]
fn print_reclaims_fresh_string_temporaries_match() {
    // Exercise the reclamation path repeatedly and cover every borrowed
    // shape that would make an unconditional free a use-after-free.
    assert_same(
        "print-fresh-strings",
        r#"fn main():
    let s = "x"
    for i in range(0, 1000):
        print("a" + s + str(i))
    print(s)
    print(str("borrowed"))
    print(str(true))
    print(trim("  " + s))
    print(trim(s))
    print(trim("x"))
    print(chr(65))
    print(slice("abc", 1, 2))
    print(replace("abc", "b", "X"))
    print(join(["a", "b"], "-"))
    print(repeat("ab", 1))
    print(path_join("a", "b"))
    print("abc"[0])
    print(split_whitespace("a b")[0])
"#,
    );
}

#[test]
fn print_reclaims_fresh_collection_arguments_in_generated_c() {
    // A direct fresh list or map print argument is a temporary that no other
    // argument can reach. Its own storage is freed after writing, while
    // bindings and calls stay owned by the program. `keys` and `values`
    // return always-fresh lists and are reclaimed too.
    let source = r#"fn main():
    print([1, 2, 3])
    print({"a": 1})
    let xs = [4]
    print(xs)
    let m = {"b": 2}
    print(m)
    print(keys(m))
    print(values(m))
"#;
    let compiled = vantyx::compile(source);
    assert!(
        !compiled.has_errors(),
        "codegen fixture failed to compile:\n{}",
        compiled.render("main.vtx", source)
    );
    let program = compiled.program.expect("parsed program");
    let model = compiled.model.expect("checked model");
    let ir = vantyx::ir::build(&program, &model).expect("IR build");
    let c = vantyx::codegen_c::emit(&ir, "main.vtx", source);

    // Three calls: the list literal, `keys(m)`, and `values(m)`. The binding
    // `xs` is borrowed and must not be destroyed.
    assert_eq!(
        c.matches("vantyx_list_destroy(vantyx_print_arg_").count(),
        3
    );
    // One call for the fresh map literal. The binding `m` is borrowed.
    assert_eq!(c.matches("vantyx_map_destroy(vantyx_print_arg_").count(), 1);
}

#[test]
fn print_reclaims_fresh_collection_arguments_match() {
    assert_same(
        "print-fresh-collections",
        r#"fn main():
    for i in range(0, 1000):
        print([i, i + 1])
    print({"a": 1, "b": 2})
    let m = {"c": 3}
    print(keys(m))
    print(values(m))
    print([[1, 2], [3]])
    print({"k": [1, 2]})
    print({[1]: 2})
    let xs = [4, 5]
    print(xs)
    print(split("x,y", ","))
    print([1, 2][0])
"#,
    );
}

#[test]
fn interpolation_reclaims_display_temporaries_in_generated_c() {
    // Every aggregate display allocates a string that must be freed after it
    // is appended. A direct fresh list/map/tuple/struct/enum source is also a
    // temporary and is destroyed shallowly, while bindings stay owned by the
    // program. A fresh string part is freed after its bytes are copied.
    let source = r#"struct P:
    x: Int

enum E:
    A(x: Int)
    End

fn main():
    let xs = [1, 2]
    let m = {"a": 1}
    let p = P(x=3)
    let s = "text"
    print("list {[1, 2]} end")
    print("borrowed {xs} {m} {p} {s} end")
    print("struct {P(x=1)} end")
    print("enum {A(1)} and {End()} end")
    print("tuple {(1, 2)} end")
    print("fresh str {str(1)} end")
    print(str({"k": 1}))
    print(str([3, 4]))
    print(str(p))
    print("{[5, 6]}")
"#;
    let compiled = vantyx::compile(source);
    assert!(
        !compiled.has_errors(),
        "codegen fixture failed to compile:\n{}",
        compiled.render("main.vtx", source)
    );
    let program = compiled.program.expect("parsed program");
    let model = compiled.model.expect("checked model");
    let ir = vantyx::ir::build(&program, &model).expect("IR build");
    let c = vantyx::codegen_c::emit(&ir, "main.vtx", source);

    // Eight rendered aggregate parts: one fresh list literal, the borrowed
    // xs/m/p values, a fresh struct, both enum variants, and a tuple.
    assert_eq!(
        c.matches("vantyx_display_free(vantyx_interp_render_")
            .count(),
        8
    );
    // Three fresh list sources: the interpolation literal, `str([3, 4])`,
    // and the single-part interpolation. One fresh map source: `str(map)`.
    assert_eq!(
        c.matches("vantyx_list_destroy(vantyx_display_source_")
            .count(),
        3
    );
    assert_eq!(
        c.matches("vantyx_map_destroy(vantyx_display_source_")
            .count(),
        1
    );
    // Four fresh tuple/struct/enum sources: struct, A, End, and tuple.
    assert_eq!(c.matches("free((void*)vantyx_display_source_").count(), 4);
    // `str(1)` is the only fresh string part.
    assert_eq!(c.matches("free((void*)vantyx_interp_str_").count(), 1);

    // Bindings are not display sources and must never be destroyed.
    assert!(!c.contains("vantyx_list_destroy(vantyx_l_xs"));
    assert!(!c.contains("vantyx_map_destroy(vantyx_l_m"));
    assert!(!c.contains("free((void*)vantyx_l_p"));
    assert!(!c.contains("free((void*)vantyx_l_s"));
}

#[test]
fn interpolation_reclaims_display_temporaries_match() {
    // Repeated fresh displays exercise the reclamation path; the final
    // borrowed prints prove that escaped bindings and nested payloads remain
    // valid after shallow source destroys.
    assert_same(
        "interpolation-display-reclamation",
        r#"struct P:
    x: Int
    y: List[Int]

enum E:
    A(x: Int)
    End

fn main():
    let xs = [1, 2]
    let m = {"a": 1, "b": 2}
    let p = P(x=1, y=[2])
    let s = "text"
    for i in range(0, 1000):
        print("fresh {[i, i + 1]} struct {P(x=i, y=[i])} tuple {(i, i + 1)}")
        print("enum {A(i)} {End()} str {str(i)} concat {s + str(i)}")
        print("single {[i, i + 1]}")
    print("borrowed {xs} {m} {p} {s}")
    print("nested {[[1], [2]]} {[1]}")
    print("builtin {sorted([3, 1, 2])} {keys(m)} {values(m)}")
    print(str([1, 2]))
    print(str({"a": 1}))
    print(str(P(x=2, y=[3])))
    print(str((4, 5)))
    print("{[6, 7]}")
    print("trim {trim(s)} end")
    let raw = "  y  "
    print("trim borrowed {trim(raw)} end")
"#,
    );
}

#[test]
fn print_and_type_reclaim_fresh_aggregate_arguments_in_generated_c() {
    // A direct fresh tuple/struct/variant `print` argument is a temporary
    // that no other argument can reach. `type` discards its value entirely,
    // so every provably fresh argument can be released after evaluation.
    // Bindings stay owned by the program.
    let source = r#"struct P:
    x: Int

enum E:
    A(x: Int)
    End

fn main():
    let p = P(x=1)
    let t = (1, 2)
    let e = A(3)
    print(P(x=4))
    print((5, 6))
    print(A(7))
    print(End())
    print(p, t, e)
    print(type(P(x=8)))
    print(type((9, 10)))
    print(type(A(11)))
    print(type([12]))
    print(type({"k": 13}))
    print(type(str(14)))
    print(type(p))
"#;
    let compiled = vantyx::compile(source);
    assert!(
        !compiled.has_errors(),
        "codegen fixture failed to compile:\n{}",
        compiled.render("main.vtx", source)
    );
    let program = compiled.program.expect("parsed program");
    let model = compiled.model.expect("checked model");
    let ir = vantyx::ir::build(&program, &model).expect("IR build");
    let c = vantyx::codegen_c::emit(&ir, "main.vtx", source);

    // Four fresh print aggregates: P, tuple, A, and End.
    assert_eq!(
        c.matches("free((void*)vantyx_print_arg_").count(),
        4,
        "each fresh tuple/struct/variant print argument must be freed"
    );
    // Four fresh `type` values: P, tuple, A, and str(14).
    assert_eq!(
        c.matches("free((void*)vantyx_type_arg_").count(),
        4,
        "fresh aggregate and string `type` arguments must be freed"
    );
    // A fresh list and map `type` argument use the shallow destroy helpers.
    assert_eq!(c.matches("vantyx_list_destroy(vantyx_type_arg_").count(), 1);
    assert_eq!(c.matches("vantyx_map_destroy(vantyx_type_arg_").count(), 1);

    // Bindings and their display renderings are never destroyed here.
    assert!(!c.contains("free((void*)vantyx_l_p"));
    assert!(!c.contains("free((void*)vantyx_l_t"));
    assert!(!c.contains("free((void*)vantyx_l_e"));
    assert!(!c.contains("vantyx_list_destroy(vantyx_l_"));
    assert!(!c.contains("vantyx_map_destroy(vantyx_l_"));
}

#[test]
fn print_and_type_reclaim_fresh_aggregates_match() {
    // Repeated fresh aggregate prints and `type` calls exercise both
    // reclamation paths; the final borrowed prints prove that escaped
    // bindings and nested list payloads remain valid after shallow destroys.
    assert_same(
        "print-type-aggregate-reclamation",
        r#"struct P:
    x: Int
    y: List[Int]

enum E:
    A(x: Int)
    End

fn main():
    let p = P(x=1, y=[2])
    let t = (3, 4)
    let e = A(5)
    let xs = [6, 7]
    let m = {"k": 8}
    for i in range(0, 1000):
        print(P(x=i, y=[i]))
        print((i, i + 1))
        print(A(i))
        print(End())
        print(type(P(x=i, y=[i])))
        print(type((i, i + 1)))
        print(type(A(i)))
        print(type([i, i + 1]))
        print(type({"k": i}))
        print(type(str(i)))
    print(p, t, e, xs, m)
    print(type(p), type(t), type(e), type(xs), type(m))
"#,
    );
}

#[test]
fn read_only_builtins_reclaim_fresh_arguments_in_generated_c() {
    // Every builtin below only reads its arguments: `len`, `contains`,
    // `index_of`, affix tests, `sorted`, `reverse`, `enumerate`, `slice`,
    // `keys`/`values`, `join`, `split*`, `lines`, `replace`, `ord`,
    // `int`/`float` (Str), map `remove`/`get_or` (key only), and the lexical
    // `path_*` helpers. A provably fresh literal/interpolation/conversion
    // argument is a temporary after the call and must be destroyed shallowly.
    // Bindings stay owned by the program. `trim*` and `repeat` are excluded
    // because their results may alias their inputs, and mutating builtins are
    // excluded because they retain or return their arguments.
    let source = r#"struct P:
    x: Int

fn main():
    let xs = [3, 1, 2]
    let m = {"a": 1, "b": 2}
    let s = "seed"
    let parts = ["a", "b"]

    let a1 = len([1, 2, 3])
    let a2 = len(m)
    let a3 = len({"k": 1})
    let a4 = len("{1}")
    let a5 = len(xs)
    let a6 = len(s)
    let a7 = len(str(s))
    let a8 = len(str(true))
    let a9 = len(trim(s))
    let a10 = len(repeat("ab", 3))
    let a11 = len(repeat("ab", 1))
    let a12 = len(trim("x" + s))

    let b1 = contains([1, 2, 3], 2)
    let b2 = contains(m, "a")
    let b3 = contains({"a": 1}, "a" + s)
    let b4 = contains("a" + s, "b" + s)
    let b5 = contains(s, "e")
    let b6 = contains(["a" + s], "b" + s)
    let b7 = contains([P(x=1), P(x=2)], P(x=2))
    let b8 = contains({[1]: 2}, [1])

    let c1 = index_of([1, 2, 3], 2)
    let c2 = index_of(xs, 3)
    let c3 = index_of("a" + s, "b")
    let c4 = index_of("abc", "b")
    let c5 = index_of(["a" + s], "b" + s)

    let d1 = starts_with("abc", "a")
    let d2 = starts_with("a" + s, "b" + s)
    let d3 = ends_with("abc", "c")
    let d4 = ends_with("a" + s, "b" + s)

    let e1 = sorted([3, 1, 2])
    let e2 = sorted(xs)
    let e3 = reverse([1, 2, 3])
    let e4 = reverse(xs)
    let e5 = enumerate([1, 2])
    let e6 = enumerate(xs)
    let e7 = slice([1, 2, 3], 0, 2)
    let e8 = slice(xs, 0, 2)
    let e9 = slice("a" + s, 0, 1)
    let e10 = slice(s, 0, 1)

    let f1 = keys({"a": 1})
    let f2 = keys(m)
    let f3 = values({"a": 1})
    let f4 = values(m)

    let g1 = join(["a", "b"], "-")
    let g2 = join(parts, s)
    let g3 = join(["a" + s], "-" + s)

    let h1 = split("a" + s, "," + s)
    let h2 = split(s, ",")
    let h3 = split_whitespace("a" + s)
    let h4 = split_whitespace(s)
    let h5 = lines("a" + s)
    let h6 = lines(s)

    let i1 = replace("a" + s, "b" + s, "c" + s)
    let i2 = replace(s, "b", "c")
    let j1 = ord("A" + "")
    let j2 = ord("A")
    let k1 = int("4" + "2")
    let k2 = int("42")
    let k3 = float("2." + "5")
    let k4 = float("2.5")

    let l1 = remove({"a": 1}, "a" + s)
    let l2 = remove(m, "a")
    let l3 = get_or({"a": 1}, "a" + s, 0)
    let l4 = get_or(m, "a", 0)
    let l5 = remove({[1]: 2}, [1])

    let n1 = path_join("a" + s, "b" + s)
    let n2 = path_join("a", "b")
    let n3 = path_parent("a" + s)
    let n4 = path_name("a" + s)
    let n5 = path_stem("a" + s)
    let n6 = path_extension("a" + s)
    let n7 = path_is_absolute("/" + s)
    let n8 = path_parent("a/b")
    let n9 = path_name("a/b")
    let n10 = path_stem("a/b.txt")
    let n11 = path_extension("a/b.txt")
    let n12 = path_is_absolute("/a")

    print(xs, m, s, parts)
    print(a1 + a2 + a3 + a4 + a5 + a6 + a7 + a8 + a9 + a10 + a11 + a12)
    print(b1, b2, b3, b4, b5, b6, b7, b8)
    print(c1 + c2 + c3 + c4 + c5)
    print(d1, d2, d3, d4)
    print(e1, e2, e3, e4, e5, e6, e7, e8, e9, e10)
    print(f1, f2, f3, f4)
    print(g1, g2, g3)
    print(h1, h2, h3, h4, h5, h6)
    print(i1, i2, j1, j2, k1, k2, k3, k4)
    print(l1, l2, l3, l4, l5)
    print(n1, n2, n3, n4, n5, n6, n7, n8, n9, n10, n11, n12)
"#;
    let compiled = vantyx::compile(source);
    assert!(
        !compiled.has_errors(),
        "codegen fixture failed to compile:\n{}",
        compiled.render("main.vtx", source)
    );
    let program = compiled.program.expect("parsed program");
    let model = compiled.model.expect("checked model");
    let ir = vantyx::ir::build(&program, &model).expect("IR build");
    let c = vantyx::codegen_c::emit(&ir, "main.vtx", source);

    let count = |needle: &str| c.matches(needle).count();

    // `len`: one fresh list literal, one fresh map literal, and two fresh
    // strings (`{1}` and `trim("x" + s)`). `str(Str)`, `str(Bool)`,
    // `trim(borrowed)`, and `repeat(...)` must stay borrowed because their
    // results may alias an input or be a static literal.
    assert_eq!(count("vantyx_list_destroy(vantyx_len_arg_"), 1);
    assert_eq!(count("vantyx_map_destroy(vantyx_len_arg_"), 1);
    assert_eq!(count("free((void*)vantyx_len_arg_"), 2);

    // `contains`: three fresh list literals, two fresh maps (Str and List
    // key), one fresh haystack, three fresh needles (two Str and one struct),
    // and one fresh map key.
    assert_eq!(count("vantyx_list_destroy(vantyx_contains_list_"), 3);
    assert_eq!(count("vantyx_map_destroy(vantyx_contains_map_"), 2);
    assert_eq!(count("free((void*)vantyx_contains_haystack_"), 1);
    assert_eq!(count("free((void*)vantyx_contains_needle_"), 3);
    assert_eq!(count("free((void*)vantyx_contains_key_"), 1);

    // `index_of`: two fresh lists, one fresh text, one fresh list needle.
    assert_eq!(count("vantyx_list_destroy(vantyx_index_list_"), 2);
    assert_eq!(count("free((void*)vantyx_index_text_"), 1);
    assert_eq!(count("free((void*)vantyx_index_needle_"), 1);

    // Affix tests free both fresh operands.
    assert_eq!(count("free((void*)vantyx_affix_text_"), 2);
    assert_eq!(count("free((void*)vantyx_affix_needle_"), 2);

    // Fresh list-copying and list-producing builtins.
    assert_eq!(count("vantyx_list_destroy(vantyx_sorted_arg_"), 1);
    assert_eq!(count("vantyx_list_destroy(vantyx_reverse_arg_"), 1);
    assert_eq!(count("vantyx_list_destroy(vantyx_enumerate_arg_"), 1);
    assert_eq!(count("vantyx_list_destroy(vantyx_slice_target_"), 1);
    assert_eq!(count("free((void*)vantyx_slice_target_"), 1);

    // `keys`/`values` copy out of a fresh map, then release it.
    assert_eq!(count("vantyx_map_destroy(vantyx_keys_map_"), 1);
    assert_eq!(count("vantyx_map_destroy(vantyx_values_map_"), 1);

    // `join` frees a fresh list and separator but not the borrowed pair.
    assert_eq!(count("vantyx_list_destroy(vantyx_join_list_"), 2);
    assert_eq!(count("free((void*)vantyx_join_separator_"), 1);

    // Splitting and line iteration copy every part, so fresh inputs go.
    assert_eq!(count("free((void*)vantyx_split_text_"), 1);
    assert_eq!(count("free((void*)vantyx_split_separator_"), 1);
    assert_eq!(count("free((void*)vantyx_split_ws_text_"), 1);
    assert_eq!(count("free((void*)vantyx_lines_text_"), 1);

    // `replace` frees all three fresh operands.
    assert_eq!(count("free((void*)vantyx_replace_text_"), 1);
    assert_eq!(count("free((void*)vantyx_replace_pattern_"), 1);
    assert_eq!(count("free((void*)vantyx_replace_replacement_"), 1);

    // Conversions and scalar text helpers.
    assert_eq!(count("free((void*)vantyx_ord_text_"), 1);
    assert_eq!(count("free((void*)vantyx_int_arg_"), 1);
    assert_eq!(count("free((void*)vantyx_float_arg_"), 1);

    // The map is retained by the program or mutated, so only a fresh lookup
    // key is released; a fresh structural key uses the shallow list destroy.
    assert_eq!(count("free((void*)vantyx_remove_key_"), 1);
    assert_eq!(count("vantyx_list_destroy(vantyx_remove_key_"), 1);
    assert_eq!(count("free((void*)vantyx_get_or_key_"), 1);
    assert_eq!(count("vantyx_map_destroy(vantyx_remove_map_"), 0);
    assert_eq!(count("vantyx_map_destroy(vantyx_get_or_map_"), 0);

    // Path helpers always allocate their results.
    assert_eq!(count("free((void*)vantyx_path_base_"), 1);
    assert_eq!(count("free((void*)vantyx_path_child_"), 1);
    assert_eq!(count("free((void*)vantyx_path_source_"), 5);

    // Escaped bindings and their storage must never be destroyed.
    assert!(!c.contains("vantyx_list_destroy(vantyx_l_xs"));
    assert!(!c.contains("vantyx_list_destroy(vantyx_l_parts"));
    assert!(!c.contains("vantyx_map_destroy(vantyx_l_m"));
    assert!(!c.contains("free((void*)vantyx_l_s"));
}

#[test]
fn two_operand_string_concat_reclaims_fresh_operands_in_generated_c() {
    // `vantyx_str_concat` copies both operands into a new buffer. A provably
    // fresh operand is therefore a temporary after the copy, including an
    // effect-free single-value interpolation such as `"{1}"`. Borrowed
    // strings (`str(Str)`, `trim` of borrowed input, `repeat` with count 1)
    // must never be freed, and a 3+ operand chain keeps its builder path.
    let source = r#"fn main():
    let s = "seed"
    let c1 = "value=" + str(1)
    let c2 = "{1}" + "{2}"
    let c3 = str(1) + str(2)
    let c4 = "x" + s
    let c5 = str(s) + "y"
    let c6 = trim(" x " + s) + "z"
    let c7 = trim(s) + "z"
    let c8 = repeat("ab", 1) + "!"
    let c9 = "a" + str(1) + "b"
    print(c1, c2, c3, c4, c5, c6, c7, c8, c9)
    print(s)
"#;
    let compiled = vantyx::compile(source);
    assert!(
        !compiled.has_errors(),
        "codegen fixture failed to compile:\n{}",
        compiled.render("main.vtx", source)
    );
    let program = compiled.program.expect("parsed program");
    let model = compiled.model.expect("checked model");
    let ir = vantyx::ir::build(&program, &model).expect("IR build");
    let c = vantyx::codegen_c::emit(&ir, "main.vtx", source);

    let count = |needle: &str| c.matches(needle).count();

    // c1 frees `str(1)`; c2 frees both single-value interpolations; c3 frees
    // both conversions; c6 frees `trim` of a fresh concatenation. c4, c5, c7,
    // and c8 have no owned operand. c9 uses the builder path, which frees its
    // fresh operand through `vantyx_interp_str_`, not the concat cleanup.
    assert_eq!(count("free((void*)vantyx_lhs_"), 3);
    assert_eq!(count("free((void*)vantyx_rhs_"), 3);
    assert_eq!(count("free((void*)vantyx_interp_str_"), 1);

    // The escaped binding is never released.
    assert!(!c.contains("free((void*)vantyx_l_s"));
}

#[test]
fn two_operand_string_concat_reclaims_fresh_operands_match() {
    // Fresh operands on either side, both sides, and nested in a longer chain
    // exercise the two-operand cleanup while the final prints prove that
    // escaped bindings and copied results stay valid. `str(Str)`, `trim` of
    // borrowed input, and `repeat` stay borrowed and must not be freed.
    assert_same(
        "two-operand-string-concat-reclamation",
        r#"fn main():
    let s = "seed"
    let fresh = "a" + str(1)
    var total = 0
    for i in range(0, 1000):
        total = total + len("value=" + str(i))
        total = total + len(str(i) + "value=")
        total = total + len(str(i) + str(i + 1))
        total = total + len("{i}" + "{i + 1}")
        total = total + len(trim(" x " + str(i)) + "z")
        total = total + len(str(s) + "y")
        total = total + len(trim(s) + "z")
        total = total + len(repeat("ab", 1) + "!")
        total = total + len("a" + str(i) + "b")
        total = total + len(("a" + str(i)) + ("b" + str(i)))
        if "value=" + str(i) == "value=" + str(i):
            total = total + 1
    print(total)
    print(s)
    print(fresh)
    print("value=" + str(7), str(8) + "tail", "{9}" + "{10}")
    print(trim("  x  ") + "!", repeat("ab", 1) + "!")
    print(str(s) + "/", "prefix/" + s)
"#,
    );
}

#[test]
fn comparison_operands_reclaim_fresh_values_in_generated_c() {
    // A comparison reads both operands and yields a Bool, so a provably
    // fresh heap operand is a temporary after the comparison: a fresh
    // string, list, map, tuple, struct, enum, or an effect-free
    // single-value interpolation such as `"{1}"`. Borrowed operands
    // (`str(Str)` returns its argument, `trim` of borrowed input, a
    // binding, or a scalar) must never be freed, and equality between two
    // fresh values frees both.
    let source = r#"struct P:
    x: Int

enum E:
    A
    B(value: Int)

fn main():
    let s = "seed"
    let xs = [1]
    let m = {"k": 1}
    let t = (1, 2)
    let p = P(x=1)
    let e = A()
    var n = 0
    if str(1) == "1":
        n = n + 1
    if "1" == str(1):
        n = n + 1
    if "{1}" == "1":
        n = n + 1
    if [1] == xs:
        n = n + 1
    if {"k": 1} == m:
        n = n + 1
    if (1, 2) == t:
        n = n + 1
    if P(x=1) == p:
        n = n + 1
    if A() == e:
        n = n + 1
    if B(1) != B(2):
        n = n + 1
    if "b" + str(1) < "c":
        n = n + 1
    if s == "seed":
        n = n + 1
    if str(s) == "1":
        n = n + 1
    if trim(s) == "seed":
        n = n + 1
    if 1 == 1:
        n = n + 1
    print(n)
"#;
    let compiled = vantyx::compile(source);
    assert!(
        !compiled.has_errors(),
        "codegen fixture failed to compile:\n{}",
        compiled.render("main.vtx", source)
    );
    let program = compiled.program.expect("parsed program");
    let model = compiled.model.expect("checked model");
    let ir = vantyx::ir::build(&program, &model).expect("IR build");
    let c = vantyx::codegen_c::emit(&ir, "main.vtx", source);

    let count = |needle: &str| c.matches(needle).count();

    // Fresh left operands: `str(1)`, `"{1}"`, the tuple, the struct, the
    // nullary variant, one side of `B(1) != B(2)`, and the fresh
    // concatenation compared with `<`. Fresh right operands: `str(1)`,
    // the other side of the variant inequality, and the inner operand of
    // the concatenation's own cleanup.
    assert_eq!(count("free((void*)vantyx_lhs_"), 7);
    assert_eq!(count("free((void*)vantyx_rhs_"), 3);
    assert_eq!(count("vantyx_list_destroy(vantyx_lhs_"), 1);
    assert_eq!(count("vantyx_map_destroy(vantyx_lhs_"), 1);

    // The escaped bindings, `str(Str)`, `trim` of borrowed input, and the
    // scalar comparison release nothing.
    assert!(!c.contains("free((void*)vantyx_l_s)"));
    assert!(!c.contains("vantyx_list_destroy(vantyx_l_s"));
    assert!(!c.contains("vantyx_map_destroy(vantyx_l_s"));
}

#[test]
fn comparison_operands_reclaim_fresh_values_match() {
    // Fresh operands on either side, both sides, nested aggregates, string
    // ordering, and equality between two fresh values exercise the
    // comparison reclamation sites while the final prints prove that
    // escaped bindings, shallow-copied nested values, and comparisons used
    // inside a function stay valid. Borrowed operands (`s`, `str(s)`,
    // `trim` of borrowed input, scalars) are never freed.
    assert_same(
        "comparison-operand-reclamation",
        r#"struct P:
    x: Int

enum E:
    A
    B(value: Int)

fn matches(a: Str, b: Str) -> Bool:
    return str(a) == str(b) and a + "!" != b

fn main():
    let s = "seed"
    let t = (1, 2)
    let p = P(x=1)
    let e = A()
    let fresh = [1, 2]
    var total = 0
    for i in range(0, 1000):
        if str(i) == "42":
            total = total + 1
        if "42" == str(i):
            total = total + 1
        if "{i}" == "{i}":
            total = total + 1
        if str(i) != str(i + 1):
            total = total + 1
        if "a" + str(i) < "b":
            total = total + 1
        if "b" >= str(i):
            total = total + 1
        if [i, i + 1] == fresh:
            total = total + 1
        if {"k": i} == {"k": i}:
            total = total + 1
        if {"k": i} != {"k": i + 1}:
            total = total + 1
        if (i, i + 1) == t:
            total = total + 1
        if P(x=i) == p:
            total = total + 1
        if A() == e:
            total = total + 1
        if B(i) != B(i + 1):
            total = total + 1
        if B(i) == B(i):
            total = total + 1
        if [str(i)] == [str(i)]:
            total = total + 1
        if [P(x=i)] == [P(x=i)]:
            total = total + 1
        if s == "seed":
            total = total + 1
        if str(s) == "seed":
            total = total + 1
        if trim(s) == "seed":
            total = total + 1
        if i == 0 or i < 1000:
            total = total + 1
        if len(str(i)) == len("x" + str(i)):
            total = total + 1
        if matches(str(i), str(i)):
            total = total + 1
    print(total)
    print(s)
    print(fresh)
    print(t)
    print(p)
    print(e)
    print(B(1))
    print(matches("a", "a"))
"#,
    );
}

#[test]
fn fresh_payloads_of_literal_containers_reclaim_in_generated_c() {
    // A consumer that already destroys a provably fresh container also
    // releases the payloads the same ownership facts prove fresh: a fresh
    // element, key, value, field, or payload expression, recursively for a
    // nested fresh container. Aliasing builtins (`sorted`, `reverse`,
    // `enumerate`, `slice`, `keys`, `values`) shallow-copy payloads into
    // their results, so their arguments stay shallow-only, and borrowed or
    // scalar slots are never freed.
    let source = r#"struct P:
    s: Str
    n: Int

enum E:
    A
    B(value: Str)

fn main():
    let s = "seed"
    let xs = [1, 2]
    var n = 0
    n = n + len([str(1), str(2)])
    n = n + len({"k": str(1), "j": s})
    if (str(1), 2) == (str(1), 2):
        n = n + 1
    if P(s=str(1), n=2) == P(s=str(1), n=2):
        n = n + 1
    if B(str(1)) == B(str(1)):
        n = n + 1
    if [str(1)] == [str(1)]:
        n = n + 1
    print([str(1), str(2)])
    print("{[str(1)]}")
    print(str([str(1)]))
    print(type([str(1)]))
    n = n + len(sorted([str(1)]))
    n = n + len(reverse([str(1)]))
    n = n + len(enumerate([str(1)]))
    n = n + len(slice([str(1)], 0, 1))
    n = n + len(keys({"k": str(1)}))
    n = n + len(values({"k": str(1)}))
    n = n + len([s])
    n = n + len([1, 2])
    n = n + len([str(s)])
    print(n)
    print(xs)
    print(s)
"#;
    let compiled = vantyx::compile(source);
    assert!(
        !compiled.has_errors(),
        "codegen fixture failed to compile:\n{}",
        compiled.render("main.vtx", source)
    );
    let program = compiled.program.expect("parsed program");
    let model = compiled.model.expect("checked model");
    let ir = vantyx::ir::build(&program, &model).expect("IR build");
    let c = vantyx::codegen_c::emit(&ir, "main.vtx", source);

    let count = |needle: &str| c.matches(needle).count();

    // Payload releases read back through the container layout: list items,
    // map values, tuple fields, struct fields, and variant payloads.
    assert_eq!(count("free((void*)((vantyx_str*)("), 10);
    assert_eq!(count("free((void*)(vantyx_lhs_"), 3);
    assert_eq!(count("free((void*)(vantyx_rhs_"), 3);

    // The six aliasing builtins keep their argument payloads reachable
    // through their results, so no payload release is emitted for them.
    for name in [
        "vantyx_sorted_arg_",
        "vantyx_reverse_arg_",
        "vantyx_enumerate_arg_",
        "vantyx_slice_target_",
        "vantyx_keys_map_",
        "vantyx_values_map_",
    ] {
        assert!(
            !c.contains(&format!("free((void*)((vantyx_str*)({name}")),
            "aliasing builtin argument released a payload:\n{c}"
        );
    }

    // Exactly ten payload releases exist in this fixture, so the borrowed
    // element `s`, the `str(Str)` conversion, and the scalar elements
    // released nothing.
    assert_eq!(count("free((void*)((vantyx_str*)("), 10);
}

#[test]
fn fresh_payloads_of_literal_containers_reclaim_match() {
    // Fresh payloads inside fresh literal containers are released after
    // every reader, including nested containers and struct/variant fields,
    // while the aliasing builtins' results keep their borrowed-through
    // result element pointers valid. The final prints of escaped bindings,
    // aliasing builtin results, and borrowed collections prove no
    // use-after-free.
    assert_same(
        "fresh-payload-reclamation",
        r#"struct P:
    s: Str
    n: Int

struct Q:
    items: List[Str]
    label: Str

enum E:
    A
    B(value: Str)

enum F:
    Pair(first: Str, rest: List[Str])

fn main():
    let s = "seed"
    let borrowed = ["a", "b"]
    var total = 0
    for i in range(0, 1000):
        total = total + len([str(i), str(i + 1)])
        total = total + len({"k": str(i), "j": s})
        total = total + len([[str(i)], [str(i + 1)]])
        if [str(i)] == [str(i)]:
            total = total + 1
        if (str(i), i) == (str(i), i):
            total = total + 1
        if P(s=str(i), n=i) == P(s=str(i), n=i):
            total = total + 1
        if B(str(i)) == B(str(i)):
            total = total + 1
        if B(str(i)) != B(str(i + 1)):
            total = total + 1
        if Pair(str(i), [str(i + 1)]) == Pair(str(i), [str(i + 1)]):
            total = total + 1
        if {[str(i)]: str(i)} == {[str(i)]: str(i)}:
            total = total + 1
        print([str(i), str(i + 1)])
        print("{[str(i)]}")
        print(str({"k": str(i)}))
        print(type([str(i)]))
        print(Q(items=[str(i)], label=str(i + 1)))
        print(Pair(str(i), [str(i + 1)]))
        print(sorted([str(i), str(i + 1)]))
        print(reverse([str(i)]))
        print(enumerate([str(i)]))
        print(slice([str(i), str(i + 1)], 0, 1))
        print(keys({"k": str(i)}))
        print(values({"k": str(i)}))
        total = total + len(join([str(i)], "-"))
        if contains([str(i)], str(i)):
            total = total + 1
        if contains({"k": str(i)}, "k"):
            total = total + 1
        if contains({[str(i)]: 1}, [str(i)]):
            total = total + 1
        total = total + len([s, "x"])
        total = total + len([str(s)])
        total = total + len([1, 2])
    print(total)
    print(s)
    print(borrowed)
"#,
    );
}

#[test]
fn read_only_builtins_reclaim_fresh_arguments_match() {
    // Repeated fresh arguments to every read-only builtin exercise the
    // reclamation sites; the final borrowed prints and structural-key lookups
    // prove that escaped bindings and shallow-copied nested values remain
    // valid after the temporary containers are released.
    assert_same(
        "read-only-builtin-reclamation",
        r#"struct P:
    x: Int

fn main():
    let xs = [3, 1, 2]
    let m = {"a": 1, "b": 2}
    let s = "  seed  "
    let parts = ["a", "b"]
    let sk = {[1]: 10}
    var total = 0
    for i in range(0, 1000):
        total = total + len([i, i + 1])
        total = total + len({"k": i})
        total = total + len("{i}")
        total = total + len(str(s))
        total = total + len(str(true))
        total = total + len(trim(s))
        total = total + len(repeat("ab", 3))
        total = total + len(repeat("ab", 1))
        total = total + len(trim("x" + s))
        if contains([i, i + 1], i):
            total = total + 1
        if contains({"k": i}, "k"):
            total = total + 1
        if contains("a" + s + str(i), "seed"):
            total = total + 1
        if contains([P(x=i), P(x=i + 1)], P(x=i + 1)):
            total = total + 1
        if contains({[i]: i}, [i]):
            total = total + 1
        if index_of([i, i + 1], i + 1) == 1:
            total = total + 1
        if index_of("a" + s + str(i), "seed") >= 0:
            total = total + 1
        if starts_with("a" + s, "  seed") or ends_with("a" + s, "seed  "):
            total = total + 1
        total = total + len(sorted([i + 2, i, i + 1]))
        total = total + len(reverse([i, i + 1]))
        total = total + len(enumerate([i, i + 1]))
        total = total + len(slice([i, i + 1, i + 2], 1, 3))
        total = total + len(slice("abcd" + str(i), 1, 3))
        total = total + len(keys({"k": i}))
        total = total + len(values({"k": i}))
        total = total + len(join(["a" + str(i), "b"], "-"))
        total = total + len(split("a" + str(i) + ",b", ","))
        total = total + len(split_whitespace("a " + str(i)))
        total = total + len(lines("a" + str(i) + "\nb"))
        total = total + len(replace("abc" + str(i), "b", "X"))
        total = total + ord("A" + "")
        total = total + int("4" + "2")
        total = total + len(str(float("2." + "5")))
        if remove({"k": i}, "k" + ""):
            total = total + 1
        total = total + get_or({"k": i}, "k" + "", 0)
        total = total + len(path_join("a" + str(i), "b"))
        total = total + len(path_parent("a" + str(i) + "/b"))
        total = total + len(path_name("a" + str(i) + "/b"))
        total = total + len(path_stem("a" + str(i) + "/b.txt"))
        total = total + len(path_extension("a" + str(i) + "/b.txt"))
        if path_is_absolute("/" + str(i)):
            total = total + 1
    print(total)
    print(xs, m, s, parts, sk)
    print(sorted(xs), reverse(xs), keys(m), values(m))
    print(split(s, " "))
    print(join(parts, "-"))
    print(contains(sk, [1]), get_or(sk, [1], 0))
    print(remove({[2]: 20}, [2]))
    print(xs, m, s)
"#,
    );
}

#[test]
fn functions_use_lexical_globals_matching() {
    // A callee resolves names against its own frame and the program's global
    // scope. Caller locals with the same name must not shadow the global.
    assert_same(
        "lexical-globals",
        "var total = 10\n\
         var other = 20\n\n\
         fn read_total() -> Int:\n\
         \x20   return total\n\n\
         fn bump_total() -> Int:\n\
         \x20   total = total + 1\n\
         \x20   return total\n\n\
         fn bump_other() -> Int:\n\
         \x20   other = other + 1\n\
         \x20   return other\n\n\
         fn main():\n\
         \x20   var total = 100\n\
         \x20   let other = \"caller-immutable\"\n\
         \x20   print(read_total())\n\
         \x20   print(bump_total())\n\
         \x20   print(total)\n\
         \x20   print(bump_other())\n\
         \x20   print(other)\n\n\
         main()\n",
    );
}

#[test]
fn evaluation_order_matches() {
    assert_same(
        "order",
        "fn mark(n: Int) -> Int:\n\
         \x20   print(\"eval {n}\")\n\
         \x20   return n\n\n\
         fn main():\n\
         \x20   print(mark(1) + mark(2))\n\
         \x20   print(\"vals {mark(3)} {mark(4)}\")\n",
    );
}

#[test]
fn named_constructor_arguments_evaluate_in_source_order() {
    // Named struct-constructor arguments may be written in any order, but
    // evaluation follows the source text. The native backend used to reorder
    // them into declaration order before emitting the C call.
    assert_same(
        "named-constructor-order",
        "struct Pair:\n\
         \x20   left: Int\n\
         \x20   right: Int\n\n\
         struct Triple:\n\
         \x20   a: Int\n\
         \x20   b: Int\n\
         \x20   c: Int\n\n\
         fn note(label: Str, value: Int) -> Int:\n\
         \x20   print(label)\n\
         \x20   return value\n\n\
         fn main():\n\
         \x20   let p = Pair(right=note(\"right\", 2), left=note(\"left\", 1))\n\
         \x20   print(p)\n\
         \x20   let q = Triple(c=note(\"c\", 3), a=note(\"a\", 1), b=note(\"b\", 2))\n\
         \x20   print(q)\n\
         \x20   let r = Pair(note(\"first\", 10), note(\"second\", 20))\n\
         \x20   print(r)\n",
    );
    assert_same(
        "named-constructor-error-order",
        "struct Pair:\n\
         \x20   left: Int\n\
         \x20   right: Int\n\n\
         fn note(label: Str, value: Int) -> Int:\n\
         \x20   print(label)\n\
         \x20   return value\n\n\
         fn fail() -> Int:\n\
         \x20   assert(false)\n\
         \x20   return 0\n\n\
         fn main():\n\
         \x20   let p = Pair(right=fail(), left=note(\"left\", 1))\n\
         \x20   print(p)\n",
    );
}

#[test]
fn bool_evaluates_its_argument() {
    // The native backend used to drop a statically non-Bool `bool` argument
    // when emitting the R0007 failure, losing its observable side effects.
    assert_same(
        "bool-argument-evaluation",
        "fn flag() -> Bool:\n\
         \x20   print(\"flag\")\n\
         \x20   return true\n\n\
         fn side() -> Int:\n\
         \x20   print(\"side\")\n\
         \x20   return 1\n\n\
         fn main():\n\
         \x20   print(bool(flag()))\n\
         \x20   print(bool(side()))\n",
    );
}

#[test]
fn unit_equality_evaluates_both_operands() {
    // Unit equality is statically true (or false for `!=`), but the language
    // still evaluates both operands left to right. The native backend used to
    // drop a sole effectful operand because it only hoisted when both sides
    // had effects and then rendered a constant.
    assert_same(
        "unit-equality-operands",
        "fn side(tag: Str) -> Unit:\n\
         \x20   print(tag)\n\n\
         fn main():\n\
         \x20   let u: Unit = side(\"decl\")\n\
         \x20   print(u)\n\
         \x20   print(u == side(\"cmp\"))\n\
         \x20   print(u != side(\"cmp2\"))\n\
         \x20   print(side(\"l\") == side(\"r\"))\n\
         \x20   print(side(\"l2\") != side(\"r2\"))\n",
    );
}

#[test]
fn unit_interpolation_evaluates_expressions() {
    // A Unit renders as `()`, but an interpolated expression is still an
    // expression: the interpreter evaluates it, so native code must too.
    assert_same(
        "unit-interpolation",
        "fn single() -> Unit:\n\
         \x20   print(\"s1\")\n\n\
         fn multi1() -> Unit:\n\
         \x20   print(\"m1\")\n\n\
         fn multi2() -> Unit:\n\
         \x20   print(\"m2\")\n\n\
         fn main():\n\
         \x20   let a = \"{single()}\"\n\
         \x20   print(a)\n\
         \x20   let b = \"x{multi1()}y{multi2()}z\"\n\
         \x20   print(b)\n\
         \x20   print(\"pre{multi1()}post\")\n",
    );
}

#[test]
fn string_building_matches_interpreter() {
    assert_same(
        "string-building",
        "enum Shape:\n\
         \x20   Circle(radius: Float)\n\
         \x20   Square(side: Int)\n\n\
         struct Point:\n\
         \x20   x: Int\n\
         \x20   y: Int\n\n\
         struct Box:\n\
         \x20   value: Str\n\n\
         fn side(tag: Str) -> Str:\n\
         \x20   print(\"side {tag}\")\n\
         \x20   return tag\n\n\
         fn bump(box: Box) -> Str:\n\
         \x20   box.value = \"g1\"\n\
         \x20   return \"B\"\n\n\
         fn unit_value() -> Unit:\n\
         \x20   print(\"unit side\")\n\n\
         fn main():\n\
         \x20   let unit: Unit = unit_value()\n\
         \x20   let flag: Bool = true\n\
         \x20   let count: Int = -42\n\
         \x20   let ratio: Float = -0.0\n\
         \x20   let name: Str = \"héllo\"\n\
         \x20   print(\"{unit}|{flag}|{count}|{ratio}|{name}\")\n\
         \x20   print(\"a\" + side(\"1\") + \"b\" + side(\"2\") + \"c\")\n\
         \x20   print(side(\"R\") + (\"x\" + side(\"3\")))\n\
         \x20   let box = Box(value=\"g0\")\n\
         \x20   print(box.value + bump(box) + box.value)\n\
         \x20   print(\"{count + 1}-{ratio + 1.5}\")\n\
         \x20   let p = Point(x=3, y=4)\n\
         \x20   let shape = Circle(2.5)\n\
         \x20   print(\"{p} {shape}\")\n\
         \x20   print(\"pair \" + \"{count}\" + \"!\")\n\
         \x20   print(\"unit call {unit_value()} end\")\n\
         \x20   print(\"{name}{name}{name}\")\n\
         \x20   let long: Str = \"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ\"\n\
         \x20   print(\"{long}{long}{long}\")\n",
    );
}

#[test]
fn string_building_error_order_matches() {
    let source = "fn fail() -> Str:\n\
                  \x20   print(\"before fail\")\n\
                  \x20   return str(1 // 0)\n\n\
                  fn main():\n\
                  \x20   print(\"x\" + fail() + \"y\")\n";
    let Some(engines) = run_engines("string-building-error", source) else {
        return;
    };
    assert!(engines.build.status.success());
    let native = engines.native.expect("native output");
    assert_eq!(engines.interpreter.status.code(), Some(2));
    assert_eq!(native.status.code(), Some(2));
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        String::from_utf8_lossy(&native.stdout),
        "stdout differs before the string-building error"
    );
    assert!(
        String::from_utf8_lossy(&native.stdout).contains("before fail"),
        "the failing operand must run after the earlier parts"
    );
    assert_eq!(
        first_error_line(&engines.interpreter),
        first_error_line(&native),
        "error headline differs for string-building-error"
    );
}

#[test]
fn conversions_and_strings_match() {
    assert_same(
        "conversions",
        "fn main():\n\
         \x20   print(int(\"42\"), float(\"2.5\"), int(2.0), str(42))\n\
         \x20   print(len(\"héllo\"))\n\
         \x20   print(\"a\" < \"b\", \"a\" == \"a\", \"a\" != \"b\")\n\
         \x20   print(type(1), type(1.0), type(\"x\"), type(true))\n\
         \x20   print(abs(-5), min(2, 3), max(2, 3))\n\
         \x20   print()\n",
    );
}

#[test]
fn float_min_max_ties_match() {
    assert_same(
        "float-min-max-ties",
        "fn main():\n\
         \x20   print(min(-0.0, 0.0), max(-0.0, 0.0), min(0.0, -0.0), max(0.0, -0.0))\n\
         \x20   print(min(-1.0, -0.0), max(-1.0, -0.0), min(-0.0, -1.0), max(-0.0, -1.0))\n\
         \x20   let n = float(\"NaN\")\n\
         \x20   print(min(n, 1.0), max(n, 1.0), min(1.0, n), max(1.0, n))\n",
    );
}

#[test]
fn print_evaluates_arguments_before_writing() {
    assert_same(
        "print-two-phase",
        "fn bump(xs: List[Int]) -> Int:\n\
         \x20   push(xs, 9)\n\
         \x20   return 1\n\n\
         fn main():\n\
         \x20   let xs = [1]\n\
         \x20   print(xs, bump(xs))\n\
         \x20   print(\"partial\", floor(5e300))\n",
    );
}

#[test]
fn type_evaluates_arguments() {
    assert_same(
        "type-side-effects",
        "fn bump(xs: List[Int]) -> Int:\n\
         \x20   push(xs, 2)\n\
         \x20   return len(xs)\n\n\
         fn main():\n\
         \x20   let xs = [1]\n\
         \x20   print(type(bump(xs)), xs)\n\
         \x20   print(type(print(\"inner\")))\n\
         \x20   print(type(assert(true)))\n\
         \x20   print(type(assert(false)))\n",
    );
}

#[test]
fn numeric_string_grammar_matches() {
    // The interpreter trims Unicode whitespace and then applies Rust's strict
    // integer/float grammar. `strtoll`/`strtod` accept extra C forms and
    // reject Unicode whitespace, so the native runtime validates the grammar.
    assert_same(
        "numeric-grammar-accepted",
        "fn main():\n\
         \x20   print(int(\" 12 \"), int(\"\u{a0}12\u{a0}\"), int(\"+7\"), int(\"-0\"))\n\
         \x20   print(float(\"1.\"), float(\".5\"), float(\"1.e3\"), float(\".5e2\"))\n\
         \x20   print(float(\"1e999\"), float(\"-1e999\"), float(\"1e-999\"))\n\
         \x20   print(float(\"inf\"), float(\"-Infinity\"), float(\"NaN\"), float(\"+nan\"))\n",
    );
    for (name, source) in [
        ("hex-float", "fn main():\n    print(float(\"0x1p3\"))\n"),
        ("nan-payload", "fn main():\n    print(float(\"nan(1)\"))\n"),
        ("trailing-garbage", "fn main():\n    print(int(\"12x\"))\n"),
        ("underscore", "fn main():\n    print(int(\"1_0\"))\n"),
        (
            "int-overflow",
            "fn main():\n    print(int(\"9223372036854775808\"))\n",
        ),
    ] {
        let Some(engines) = run_engines(name, source) else {
            return;
        };
        assert!(
            engines.build.status.success(),
            "native build failed for `{name}`:\n{}",
            String::from_utf8_lossy(&engines.build.stderr)
        );
        assert_eq!(
            engines.interpreter.status.code(),
            Some(2),
            "interpreter accepted `{name}`"
        );
        let native = engines
            .native
            .expect("native output after successful build");
        assert_eq!(native.status.code(), Some(2), "native accepted `{name}`");
        assert!(
            String::from_utf8_lossy(&engines.interpreter.stderr).contains("error[R0007]"),
            "interpreter diagnostic missing for `{name}`"
        );
        assert!(
            String::from_utf8_lossy(&native.stderr).contains("error[R0007]"),
            "native diagnostic missing for `{name}`"
        );
    }
}

#[test]
fn range_loops_match() {
    assert_same(
        "ranges",
        "fn main():\n\
         \x20   for i in range(3):\n\
         \x20       print(i)\n\
         \x20   for i in range(1, 4):\n\
         \x20       print(i)\n\
         \x20   for i in range(5, 0, -2):\n\
         \x20       print(i)\n\
         \x20   for i in range(10):\n\
         \x20       if i == 2:\n\
         \x20           continue\n\
         \x20       if i == 5:\n\
         \x20           break\n\
         \x20       print(i)\n\
         \x20   for i in range(2, 2):\n\
         \x20       print(i)\n",
    );
}

#[test]
fn range_values_match() {
    assert_same(
        "range-values",
        "fn mark(label: Str, value: Int) -> Int:\n\
         \x20   print(label)\n\
         \x20   return value\n\
         fn main():\n\
         \x20   print(range(5))\n\
         \x20   print(range(2, 5))\n\
         \x20   print(range(5, 0, -2))\n\
         \x20   print(range(0))\n\
         \x20   print(range(2, 2))\n\
         \x20   print(len(range(7)))\n\
         \x20   let xs = range(4)\n\
         \x20   print(xs[2])\n\
         \x20   print(xs)\n\
         \x20   print(range(5)[2])\n\
         \x20   print(range(1 + 1, 2 * 3, 2))\n\
         \x20   print(range(mark(\"a\", 1), mark(\"b\", 5), mark(\"c\", 2)))\n",
    );
}

#[test]
fn top_level_code_matches() {
    assert_same(
        "top-level",
        "let greeting = \"hi\"\n\
         for n in range(3):\n\
         \x20   print(\"{greeting} {n}\")\n",
    );
}

#[test]
fn runtime_division_by_zero_exits_two() {
    let Some(engines) = run_engines("division-error", "fn main():\n    print(1 // 0)\n") else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(native.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&native.stderr);
    assert!(stderr.contains("error[R0001]"), "{stderr}");
    assert_eq!(engines.interpreter.status.code(), Some(2));
}

#[test]
fn runtime_overflow_exits_two() {
    let Some(engines) = run_engines(
        "overflow-error",
        "fn main():\n    print(9223372036854775807 + 1)\n",
    ) else {
        return;
    };
    assert!(engines.build.status.success());
    let native = engines.native.expect("native output");
    assert_eq!(native.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&native.stderr).contains("error[R0002]"));
}

#[test]
fn runtime_assert_and_conversion_errors_exit_two() {
    let Some(engines) = run_engines("assert-error", "fn main():\n    assert(false)\n") else {
        return;
    };
    assert!(engines.build.status.success());
    let native = engines.native.expect("native output");
    assert_eq!(native.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&native.stderr).contains("error[R0006]"));

    let Some(engines) = run_engines("conversion-error", "fn main():\n    print(int(2.5))\n") else {
        return;
    };
    assert!(engines.build.status.success());
    let native = engines.native.expect("native output");
    assert_eq!(native.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&native.stderr).contains("error[R0007]"));
}

#[test]
fn uninitialized_global_read_exits_two() {
    let Some(engines) = run_engines(
        "uninitialized-global",
        "var x = later()\n\n\
         fn later() -> Int:\n\
         \x20   return x\n\n\
         fn main():\n\
         \x20   print(x)\n\n\
         main()\n",
    ) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(native.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&native.stderr).contains("error[R0009]"));
    assert_eq!(engines.interpreter.status.code(), Some(2));
}

#[test]
fn uninitialized_global_write_exits_two() {
    // The native backend used to initialize a global through an ordinary
    // assignment even when its declaration statement had not run yet. The
    // interpreter raises R0009, and side effects in the right side still
    // happen before the failure because the value is evaluated first.
    let source = "fn setg() -> Int:\n\
                  \x20   g = note()\n\
                  \x20   return 0\n\n\
                  fn note() -> Int:\n\
                  \x20   print(\"rhs\")\n\
                  \x20   return 5\n\n\
                  print(setg())\n\
                  var g = 1\n\
                  print(g)\n";
    let Some(engines) = run_engines("uninitialized-global-write", source) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(engines.interpreter.status.code(), Some(2));
    assert_eq!(native.status.code(), Some(2));
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        "rhs\n"
    );
    assert_eq!(String::from_utf8_lossy(&native.stdout), "rhs\n");
    assert!(String::from_utf8_lossy(&native.stderr).contains("error[R0009]"));

    // A global declaration whose own initializer calls a function that writes
    // the same global must fail too, rather than letting the declaration win.
    let self_init = "fn setg() -> Int:\n\
                     \x20   g = 5\n\
                     \x20   return 0\n\n\
                     var g = setg()\n\
                     print(g)\n";
    let Some(engines) = run_engines("uninitialized-global-self-init", self_init) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(engines.interpreter.status.code(), Some(2));
    assert_eq!(native.status.code(), Some(2));
    assert!(engines.interpreter.stdout.is_empty());
    assert!(native.stdout.is_empty());

    assert_same(
        "global-write-after-declaration",
        "fn setg() -> Int:\n\
         \x20   g = 5\n\
         \x20   return 0\n\n\
         var g = 1\n\
         print(setg())\n\
         print(g)\n",
    );
}

#[test]
fn list_literals_and_indexing_match() {
    assert_same(
        "list-literals",
        "fn main():\n\
         \x20   let xs = [1, 2, 3]\n\
         \x20   print(xs)\n\
         \x20   print(len(xs))\n\
         \x20   print(xs[0], xs[2])\n\
         \x20   xs[1] = 20\n\
         \x20   print(xs)\n\
         \x20   print(type(xs))\n\
         \x20   let empty: List[Str] = []\n\
         \x20   print(empty, len(empty))\n",
    );
}

#[test]
fn list_mutation_and_aliasing_match() {
    assert_same(
        "list-aliasing",
        "fn main():\n\
         \x20   let a = [1, 2]\n\
         \x20   let b = a\n\
         \x20   push(b, 3)\n\
         \x20   b[0] = 10\n\
         \x20   print(a)\n\
         \x20   print(b)\n\
         \x20   print(len(a))\n",
    );
}

#[test]
fn list_builtins_match() {
    assert_same(
        "list-builtins",
        "fn main():\n\
         \x20   let xs: List[Int] = []\n\
         \x20   push(xs, 1)\n\
         \x20   push(xs, 2)\n\
         \x20   print(xs, len(xs), contains(xs, 1), contains(xs, 9))\n\
         \x20   print(pop(xs))\n\
         \x20   print(xs)\n\
         \x20   print(contains(\"hello\", \"ell\"), contains(\"hello\", \"xyz\"))\n",
    );
}

#[test]
fn list_insert_and_remove_at_boundaries_match() {
    assert_same(
        "list-insert-remove-at",
        "fn main():\n\
         \x20   let xs: List[Int] = []\n\
         \x20   insert(xs, 0, 1)\n\
         \x20   insert(xs, 0, 0)\n\
         \x20   insert(xs, 2, 2)\n\
         \x20   insert(xs, 3, 3)\n\
         \x20   print(xs)\n\
         \x20   print(remove_at(xs, 0))\n\
         \x20   print(xs)\n\
         \x20   print(remove_at(xs, 2))\n\
         \x20   print(xs)\n\
         \x20   let ys: List[Str] = [\"b\", \"d\"]\n\
         \x20   insert(ys, 1, \"c\")\n\
         \x20   insert(ys, 0, \"a\")\n\
         \x20   insert(ys, 4, \"e\")\n\
         \x20   print(ys)\n\
         \x20   print(remove_at(ys, 4))\n\
         \x20   print(ys)\n\
         \x20   let nested: List[List[Int]] = [[1], [3]]\n\
         \x20   insert(nested, 1, [2])\n\
         \x20   print(nested)\n\
         \x20   print(remove_at(nested, 1))\n\
         \x20   print(nested)\n",
    );
}

#[test]
fn list_positional_mutation_evaluation_order_matches() {
    assert_same(
        "list-positional-order",
        "fn mark(what: Str, n: Int) -> Int:\n\
         \x20   print(what)\n\
         \x20   return n\n\
         \n\
         fn main():\n\
         \x20   let xs: List[Int] = [1, 2]\n\
         \x20   insert(xs, mark(\"index\", 1), mark(\"value\", 9))\n\
         \x20   print(xs)\n\
         \x20   print(remove_at(xs, mark(\"remove-index\", 0)))\n\
         \x20   print(xs)\n",
    );
}

#[test]
fn slice_list_and_string_matches() {
    assert_same(
        "slice-boundaries",
        "fn main():\n\
         \x20   let xs = [1, 2, 3, 4]\n\
         \x20   print(slice(xs, 0, 4))\n\
         \x20   print(slice(xs, 1, 3))\n\
         \x20   print(slice(xs, 0, 0))\n\
         \x20   print(slice(xs, 4, 4))\n\
         \x20   xs[0] = 9\n\
         \x20   print(slice(xs, 0, 2))\n\
         \x20   let nested: List[List[Int]] = [[1], [2, 3], []]\n\
         \x20   let part = slice(nested, 1, 3)\n\
         \x20   print(part)\n\
         \x20   insert(part, 0, [0])\n\
         \x20   print(part)\n\
         \x20   print(nested)\n\
         \x20   let text = \"h\u{e9}llo\u{1F44B}\"\n\
         \x20   print(slice(text, 0, 6))\n\
         \x20   print(slice(text, 1, 3))\n\
         \x20   print(slice(text, 0, 0))\n\
         \x20   print(slice(text, 6, 6))\n\
         \x20   print(len(slice(text, 1, 4)))\n\
         \x20   print(slice(\"\", 0, 0))\n",
    );
}

#[test]
fn slice_evaluation_order_matches() {
    assert_same(
        "slice-order",
        "fn mark(what: Str, n: Int) -> Int:\n\
         \x20   print(what)\n\
         \x20   return n\n\
         \n\
         fn make() -> List[Int]:\n\
         \x20   print(\"target\")\n\
         \x20   return [1, 2, 3, 4]\n\
         \n\
         fn main():\n\
         \x20   print(slice(make(), mark(\"start\", 1), mark(\"end\", 3)))\n\
         \x20   print(slice(\"abcd\", mark(\"s2\", 0), mark(\"e2\", 2)))\n",
    );
}

#[test]
fn slice_out_of_range_headlines_match() {
    assert_error_headlines_match(
        "slice-list-out-of-range",
        "fn main():\n    print(slice([1, 2], 1, 3))\n",
    );
    assert_error_headlines_match(
        "slice-string-out-of-range",
        "fn main():\n    print(slice(\"abc\", 0, 4))\n",
    );
}

#[test]
fn dynamic_slice_is_rejected_with_e0401() {
    let cases = [
        (
            "slice-any-list-unsupported",
            "fn main():\n    let xs: Any = [1]\n    print(slice(xs, 0, 1))\n",
        ),
        (
            "slice-any-string-unsupported",
            "fn main():\n    let text: Any = \"abc\"\n    print(slice(text, 0, 1))\n",
        ),
        (
            "slice-empty-list-unsupported",
            "fn main():\n    print(slice([], 0, 0))\n",
        ),
    ];
    for (name, source) in cases {
        let Some(engines) = run_engines(name, source) else {
            return;
        };
        assert_eq!(engines.build.status.code(), Some(1), "{name}");
        let stderr = String::from_utf8_lossy(&engines.build.stderr);
        assert!(stderr.contains("error[E0401]"), "{name}: {stderr}");
        assert!(stderr.contains("Any"), "{name}: {stderr}");
    }
}

#[test]
fn extend_appends_in_order_matches() {
    assert_same(
        "extend-boundaries",
        "fn main():\n\
         \x20   let xs: List[Int] = []\n\
         \x20   extend(xs, [1, 2])\n\
         \x20   print(xs)\n\
         \x20   extend(xs, [3])\n\
         \x20   print(xs)\n\
         \x20   extend(xs, [])\n\
         \x20   print(xs)\n\
         \x20   extend(xs, xs)\n\
         \x20   print(xs)\n\
         \x20   let alias = xs\n\
         \x20   extend(alias, [9])\n\
         \x20   print(xs)\n\
         \x20   let words: List[Str] = [\"a\"]\n\
         \x20   extend(words, [\"b\", \"c\"])\n\
         \x20   print(words)\n\
         \x20   let nested: List[List[Int]] = [[1]]\n\
         \x20   extend(nested, [[2], []])\n\
         \x20   print(nested)\n\
         \x20   let extra = nested\n\
         \x20   extend(nested, extra)\n\
         \x20   print(nested)\n",
    );
}

#[test]
fn extend_evaluation_order_matches() {
    assert_same(
        "extend-order",
        "fn mark(what: Str) -> List[Int]:\n\
         \x20   print(what)\n\
         \x20   return [1, 2]\n\
         \n\
         fn make() -> List[Int]:\n\
         \x20   print(\"target\")\n\
         \x20   return [0]\n\
         \n\
         fn main():\n\
         \x20   let xs = make()\n\
         \x20   extend(xs, mark(\"source\"))\n\
         \x20   print(xs)\n",
    );
}

#[test]
fn extend_empty_literal_inference_matches() {
    assert_same(
        "extend-empty-literals",
        "fn main():\n\
         \x20   let xs: List[Int] = []\n\
         \x20   extend(xs, [1, 2])\n\
         \x20   print(xs)\n\
         \x20   extend(xs, [])\n\
         \x20   print(xs)\n\
         \x20   extend([], [3, 4])\n\
         \x20   let ys: List[Str] = [\"a\"]\n\
         \x20   extend(ys, [])\n\
         \x20   print(ys)\n",
    );
}

#[test]
fn dynamic_extend_is_rejected_with_e0401() {
    let cases = [
        (
            "extend-any-target-unsupported",
            "fn main():\n    let xs: Any = [1]\n    extend(xs, [2])\n",
        ),
        (
            "extend-any-source-unsupported",
            "fn main():\n    let xs: List[Int] = [1]\n    let ys: Any = [2]\n    extend(xs, ys)\n",
        ),
        (
            "extend-empty-literals-unsupported",
            "fn main():\n    extend([], [])\n",
        ),
    ];
    for (name, source) in cases {
        let Some(engines) = run_engines(name, source) else {
            return;
        };
        assert_eq!(engines.build.status.code(), Some(1), "{name}");
        let stderr = String::from_utf8_lossy(&engines.build.stderr);
        assert!(stderr.contains("error[E0401]"), "{name}: {stderr}");
        assert!(stderr.contains("Any"), "{name}: {stderr}");
    }
}

#[test]
fn list_index_of_matches() {
    assert_same(
        "list-index-of",
        "fn main():\n\
         \x20   let xs = [10, 20, 30, 20]\n\
         \x20   print(index_of(xs, 10))\n\
         \x20   print(index_of(xs, 20))\n\
         \x20   print(index_of(xs, 30))\n\
         \x20   print(index_of(xs, 40))\n\
         \x20   print(index_of([], 1))\n\
         \x20   let words: List[Str] = [\"a\", \"b\", \"a\"]\n\
         \x20   print(index_of(words, \"a\"))\n\
         \x20   print(index_of(words, \"c\"))\n\
         \x20   let nested: List[List[Int]] = [[1], [2, 3]]\n\
         \x20   print(index_of(nested, [2, 3]))\n\
         \x20   print(index_of(nested, []))\n",
    );
}

#[test]
fn list_index_of_evaluation_order_matches() {
    assert_same(
        "list-index-of-order",
        "fn mark(what: Str, n: Int) -> Int:\n\
         \x20   print(what)\n\
         \x20   return n\n\
         \n\
         fn make() -> List[Int]:\n\
         \x20   print(\"target\")\n\
         \x20   return [1, 2, 3]\n\
         \n\
         fn main():\n\
         \x20   print(index_of(make(), mark(\"needle\", 2)))\n",
    );
}

#[test]
fn list_index_of_empty_literal_inference_matches() {
    assert_same(
        "list-index-of-empty",
        "fn main():\n\
         \x20   print(index_of([], 1))\n\
         \x20   print(index_of([], \"x\"))\n\
         \x20   let xs: List[Int] = []\n\
         \x20   print(index_of(xs, 1))\n",
    );
}

#[test]
fn dynamic_list_index_of_is_rejected_with_e0401() {
    let cases = [
        (
            "list-index-of-any-target",
            "fn main():\n    let xs: Any = [1]\n    print(index_of(xs, 1))\n",
        ),
        (
            "list-index-of-any-needle",
            "fn main():\n    let xs: List[Int] = [1]\n    let n: Any = 1\n    print(index_of(xs, n))\n",
        ),
        (
            "list-index-of-any-elements",
            "fn main():\n    let xs: List[Any] = [1, \"two\"]\n    print(index_of(xs, 1))\n",
        ),
    ];
    for (name, source) in cases {
        let Some(engines) = run_engines(name, source) else {
            return;
        };
        assert_eq!(engines.build.status.code(), Some(1), "{name}");
        let stderr = String::from_utf8_lossy(&engines.build.stderr);
        assert!(stderr.contains("error[E0401]"), "{name}: {stderr}");
        assert!(stderr.contains("Any"), "{name}: {stderr}");
    }
}

#[test]
fn swap_matches() {
    assert_same(
        "swap-boundaries",
        "struct Point:\n\
         \x20   x: Int\n\
         \x20   y: Int\n\
         \n\
         fn main():\n\
         \x20   let xs = [1, 2, 3, 4]\n\
         \x20   swap(xs, 0, 3)\n\
         \x20   print(xs)\n\
         \x20   swap(xs, 1, 1)\n\
         \x20   print(xs)\n\
         \x20   let alias = xs\n\
         \x20   swap(alias, 0, 2)\n\
         \x20   print(xs)\n\
         \x20   let words: List[Str] = [\"a\", \"b\", \"c\"]\n\
         \x20   swap(words, 0, 2)\n\
         \x20   print(words)\n\
         \x20   let nested: List[List[Int]] = [[1], [2], [3]]\n\
         \x20   swap(nested, 0, 1)\n\
         \x20   print(nested)\n\
         \x20   let ps = [Point(1, 1), Point(2, 2), Point(3, 3)]\n\
         \x20   swap(ps, 0, 2)\n\
         \x20   print(ps)\n\
         \x20   let single: List[Int] = [7]\n\
         \x20   swap(single, 0, 0)\n\
         \x20   print(single)\n",
    );
}

#[test]
fn swap_evaluation_order_matches() {
    assert_same(
        "swap-order",
        "fn make() -> List[Int]:\n\
         \x20   print(\"list\")\n\
         \x20   return [1, 2, 3]\n\
         \n\
         fn mark(what: Str, index: Int) -> Int:\n\
         \x20   print(what)\n\
         \x20   return index\n\
         \n\
         fn main():\n\
         \x20   swap(make(), mark(\"first\", 0), mark(\"second\", 2))\n",
    );
}

#[test]
fn swap_out_of_range_headlines_match() {
    assert_error_headlines_match(
        "swap-first-out-of-range",
        "fn main():\n    let xs: List[Int] = [1, 2]\n    swap(xs, 2, 0)\n",
    );
    assert_error_headlines_match(
        "swap-second-out-of-range",
        "fn main():\n    let xs: List[Int] = [1, 2]\n    swap(xs, 0, -1)\n",
    );
    assert_error_headlines_match(
        "swap-both-out-of-range",
        "fn main():\n    let xs: List[Int] = [1, 2]\n    swap(xs, 5, 5)\n",
    );
}

#[test]
fn dynamic_swap_is_rejected_with_e0401() {
    let cases = [
        (
            "swap-any-target-unsupported",
            "fn main():\n    let xs: Any = [1]\n    swap(xs, 0, 0)\n",
        ),
        (
            "swap-any-first-unsupported",
            "fn main():\n    let xs: List[Int] = [1]\n    let i: Any = 0\n    swap(xs, i, 0)\n",
        ),
        (
            "swap-any-second-unsupported",
            "fn main():\n    let xs: List[Int] = [1]\n    let i: Any = 0\n    swap(xs, 0, i)\n",
        ),
        (
            "swap-empty-literal-unsupported",
            "fn main():\n    swap([], 0, 0)\n",
        ),
    ];
    for (name, source) in cases {
        let Some(engines) = run_engines(name, source) else {
            return;
        };
        assert_eq!(engines.build.status.code(), Some(1), "{name}");
        let stderr = String::from_utf8_lossy(&engines.build.stderr);
        assert!(stderr.contains("error[E0401]"), "{name}: {stderr}");
        assert!(stderr.contains("Any"), "{name}: {stderr}");
    }
}

#[test]
fn get_or_matches() {
    assert_same(
        "get-or-boundaries",
        "fn note() -> Int:\n\
         \x20   print(\"default\")\n\
         \x20   return -1\n\
         \n\
         fn main():\n\
         \x20   let scores: Map[Str, Int] = {\"a\": 1, \"b\": 2}\n\
         \x20   print(get_or(scores, \"a\", 0))\n\
         \x20   print(get_or(scores, \"b\", 0))\n\
         \x20   print(get_or(scores, \"missing\", -1))\n\
         \x20   print(get_or({}, \"x\", 7))\n\
         \x20   print(get_or({}, true, \"v\"))\n\
         \x20   let nested: Map[Str, List[Int]] = {\"xs\": [1, 2]}\n\
         \x20   print(get_or(nested, \"xs\", []))\n\
         \x20   print(get_or(nested, \"missing\", [9]))\n\
         \x20   let by_key: Map[List[Int], Str] = {[1, 2]: \"pair\"}\n\
         \x20   print(get_or(by_key, [1, 2], \"none\"))\n\
         \x20   print(get_or(by_key, [2], \"none\"))\n\
         \x20   print(get_or(scores, \"a\", note()))\n",
    );
}

#[test]
fn get_or_evaluation_order_matches() {
    assert_same(
        "get-or-order",
        "fn make() -> Map[Str, Int]:\n\
         \x20   print(\"map\")\n\
         \x20   return {\"a\": 1}\n\
         \n\
         fn mark_key(what: Str, value: Str) -> Str:\n\
         \x20   print(what)\n\
         \x20   return value\n\
         \n\
         fn mark_value(what: Str, value: Int) -> Int:\n\
         \x20   print(what)\n\
         \x20   return value\n\
         \n\
         fn main():\n\
         \x20   print(get_or(make(), mark_key(\"key\", \"a\"), mark_value(\"default\", 9)))\n\
         \x20   print(get_or(make(), \"a\", mark_value(\"default2\", 9)))\n",
    );
}

#[test]
fn get_or_empty_map_inference_matches() {
    assert_same(
        "get-or-empty-maps",
        "fn main():\n\
         \x20   print(get_or({}, \"x\", 7))\n\
         \x20   print(get_or({}, true, \"v\"))\n\
         \x20   print(get_or({}, 1, 2.5))\n",
    );
}

#[test]
fn dynamic_get_or_is_rejected_with_e0401() {
    let cases = [
        (
            "get-or-any-target-unsupported",
            "fn main():\n    let m: Any = {\"a\": 1}\n    print(get_or(m, \"a\", 0))\n",
        ),
        (
            "get-or-any-key-unsupported",
            "fn main():\n    let m: Map[Str, Int] = {\"a\": 1}\n    let k: Any = \"a\"\n    print(get_or(m, k, 0))\n",
        ),
        (
            "get-or-any-default-unsupported",
            "fn main():\n    let m: Map[Str, Int] = {\"a\": 1}\n    let d: Any = 0\n    print(get_or(m, \"a\", d))\n",
        ),
        (
            "get-or-any-map-unsupported",
            "fn main():\n    let m: Map[Any, Any] = {}\n    print(get_or(m, 1, 2))\n",
        ),
    ];
    for (name, source) in cases {
        let Some(engines) = run_engines(name, source) else {
            return;
        };
        assert_eq!(engines.build.status.code(), Some(1), "{name}");
        let stderr = String::from_utf8_lossy(&engines.build.stderr);
        assert!(stderr.contains("error[E0401]"), "{name}: {stderr}");
        assert!(stderr.contains("Any"), "{name}: {stderr}");
    }
}

#[test]
fn sort_matches() {
    assert_same(
        "sort-boundaries",
        "fn main():\n\
         \x20   let ints = [3, -1, 2, 0, -1]\n\
         \x20   sort(ints)\n\
         \x20   print(ints)\n\
         \x20   let alias = ints\n\
         \x20   sort(alias)\n\
         \x20   print(ints)\n\
         \x20   let strings: List[Str] = [\"b\", \"a\", \"aa\", \"\", \"A\", \"z\", \"é\"]\n\
         \x20   sort(strings)\n\
         \x20   print(strings)\n\
         \x20   let flags: List[Bool] = [true, false, true]\n\
         \x20   sort(flags)\n\
         \x20   print(flags)\n\
         \x20   let floats: List[Float] = [2.5, -0.0, 0.0, 1.5, float(\"NaN\"), -1.0, float(\"NaN\")]\n\
         \x20   sort(floats)\n\
         \x20   print(floats)\n\
         \x20   let zeros: List[Float] = [0.0, -0.0]\n\
         \x20   sort(zeros)\n\
         \x20   print(zeros)\n\
         \x20   let empty: List[Int] = []\n\
         \x20   sort(empty)\n\
         \x20   print(empty)\n\
         \x20   let one: List[Int] = [7]\n\
         \x20   sort(one)\n\
         \x20   print(one)\n\
         \x20   print(sort(one))\n",
    );
}

#[test]
fn sort_evaluation_order_matches() {
    assert_same(
        "sort-order",
        "fn make() -> List[Int]:\n\
         \x20   print(\"list\")\n\
         \x20   return [2, 1]\n\
         \n\
         fn main():\n\
         \x20   let xs = make()\n\
         \x20   sort(xs)\n\
         \x20   print(xs)\n",
    );
}

#[test]
fn any_sort_is_rejected_with_e0401() {
    let cases = [
        (
            "sort-any-target-unsupported",
            "fn main():\n    let xs: Any = [1]\n    sort(xs)\n",
        ),
        (
            "sort-any-parameter-unsupported",
            "fn order(xs: Any) -> Unit:\n    sort(xs)\n\nfn main():\n    order([1])\n",
        ),
    ];
    for (name, source) in cases {
        let Some(engines) = run_engines(name, source) else {
            return;
        };
        assert_eq!(engines.build.status.code(), Some(1), "{name}");
        let stderr = String::from_utf8_lossy(&engines.build.stderr);
        assert!(stderr.contains("error[E0401]"), "{name}: {stderr}");
        assert!(stderr.contains("Any"), "{name}: {stderr}");
    }
}

#[test]
fn split_whitespace_matches() {
    assert_same(
        "split-whitespace",
        "fn main():\n\
         \x20   print(split_whitespace(\"  alpha\\tbeta\\n gamma  \"))\n\
         \x20   print(split_whitespace(\"\"))\n\
         \x20   print(split_whitespace(\"   \\t\\n\"))\n\
         \x20   print(split_whitespace(\"one\"))\n\
         \x20   print(split_whitespace(\"a\u{a0}b\u{2003}c\"))\n\
         \x20   print(split_whitespace(\"a\u{200b}b\"))\n\
         \x20   print(split_whitespace(\"é 👋\"))\n",
    );
}

#[test]
fn split_whitespace_evaluation_order_matches() {
    assert_same(
        "split-whitespace-order",
        "fn make() -> Str:\n\
         \x20   print(\"text\")\n\
         \x20   return \" a  b \"\n\
         \n\
         fn main():\n\
         \x20   print(split_whitespace(make()))\n",
    );
}

#[test]
fn dynamic_split_whitespace_is_rejected_with_e0401() {
    let cases = [
        (
            "split-whitespace-any-binding",
            "fn main():\n    let text: Any = \" a \"\n    print(split_whitespace(text))\n",
        ),
        (
            "split-whitespace-any-parameter",
            "fn fields(text: Any) -> List[Str]:\n    return split_whitespace(text)\n\nfn main():\n    print(fields(\" a \"))\n",
        ),
    ];
    for (name, source) in cases {
        let Some(engines) = run_engines(name, source) else {
            return;
        };
        assert_eq!(engines.build.status.code(), Some(1), "{name}");
        let stderr = String::from_utf8_lossy(&engines.build.stderr);
        assert!(stderr.contains("error[E0401]"), "{name}: {stderr}");
        assert!(stderr.contains("Any"), "{name}: {stderr}");
    }
}

#[test]
fn join_accepts_empty_list_literals() {
    assert_same(
        "join-empty",
        "fn main():\n\
         \x20   print(join([], \",\"))\n\
         \x20   print(join([], \"\"))\n\
         \x20   let xs: List[Str] = []\n\
         \x20   print(join(xs, \"-\"))\n\
         \x20   print(join([\"a\", \"b\"], \",\"))\n\
         \x20   print(join([\"\"], \",\"))\n",
    );
}

#[test]
fn contains_and_push_accept_empty_list_literals() {
    // The needle or pushed value supplies the element type, so these direct
    // empty literals no longer reach the native backend as `List[Any]`.
    assert_same(
        "empty-list-contains-push",
        "var calls: Int = 0\n\
         \n\
         fn bump() -> Int:\n\
         \x20   calls += 1\n\
         \x20   return calls\n\
         \n\
         fn main():\n\
         \x20   print(contains([], 1))\n\
         \x20   print(contains([], \"x\"))\n\
         \x20   print(contains([], 1.5))\n\
         \x20   print(contains([], true))\n\
         \x20   print(contains([], [1, 2]))\n\
         \x20   push([], 7)\n\
         \x20   print(contains([], bump()))\n\
         \x20   push([], bump())\n\
         \x20   print(calls)\n\
         \x20   print(contains([1, 2], 1))\n\
         \n\
         main()\n",
    );
}

#[test]
fn sorted_scalar_lists_match() {
    assert_same(
        "sorted",
        "fn main():\n\
         \x20   let ints: List[Int] = [3, -1, 2, 0, -1]\n\
         \x20   print(sorted(ints))\n\
         \x20   print(ints)\n\
         \x20   let ordered = sorted(ints)\n\
         \x20   push(ordered, 99)\n\
         \x20   print(ordered)\n\
         \x20   print(ints)\n\
         \x20   let strings: List[Str] = [\"b\", \"a\", \"aa\", \"\", \"A\", \"z\", \"é\"]\n\
         \x20   print(sorted(strings))\n\
         \x20   let flags: List[Bool] = [true, false, true]\n\
         \x20   print(sorted(flags))\n\
         \x20   let floats: List[Float] = [2.5, -0.0, 0.0, 1.5, float(\"NaN\"), -1.0, float(\"NaN\")]\n\
         \x20   print(sorted(floats))\n\
         \x20   print(sorted([0.0, -0.0]))\n\
         \x20   let empty: List[Int] = []\n\
         \x20   print(sorted(empty))\n\
         \x20   let one: List[Str] = [\"only\"]\n\
         \x20   print(sorted(one))\n\
         \x20   let duplicates: List[Int] = [1, 1, 0, 0, 2, 2]\n\
         \x20   print(sorted(duplicates))\n\
         \x20   print(sorted([3, 1, 2]))\n",
    );
}

#[test]
fn reverse_lists_match() {
    assert_same(
        "reverse",
        "struct Point:\n\
         \x20   x: Int\n\
         \x20   label: Str\n\
         \n\
         enum Item:\n\
         \x20   Num(value: Int)\n\
         \x20   Text(text: Str)\n\
         \x20   Empty\n\
         \n\
         fn note(label: Str, value: Int) -> Int:\n\
         \x20   print(label)\n\
         \x20   return value\n\
         \n\
         fn main():\n\
         \x20   let ints: List[Int] = [1, 2, 3]\n\
         \x20   let reversed_ints = reverse(ints)\n\
         \x20   print(reversed_ints)\n\
         \x20   print(ints)\n\
         \x20   push(reversed_ints, 4)\n\
         \x20   print(reversed_ints)\n\
         \x20   print(ints)\n\
         \x20   let strings: List[Str] = [\"a\", \"b\", \"é\"]\n\
         \x20   print(reverse(strings))\n\
         \x20   let flags: List[Bool] = [true, false]\n\
         \x20   print(reverse(flags))\n\
         \x20   let floats: List[Float] = [1.5, -0.0, float(\"NaN\")]\n\
         \x20   print(reverse(floats))\n\
         \x20   let nested: List[List[Int]] = [[1], [2, 3], []]\n\
         \x20   let nested_reversed = reverse(nested)\n\
         \x20   print(nested_reversed)\n\
         \x20   push(nested_reversed[0], 4)\n\
         \x20   print(nested)\n\
         \x20   let points: List[Point] = [Point(x=1, label=\"a\"), Point(x=2, label=\"b\")]\n\
         \x20   print(reverse(points))\n\
         \x20   let items: List[Item] = [Num(1), Text(\"x\"), Empty()]\n\
         \x20   let reversed_items = reverse(items)\n\
         \x20   print(reversed_items[0] == Empty(), reversed_items[1] == Text(\"x\"), reversed_items[2] == Num(1))\n\
         \x20   let empty: List[Int] = []\n\
         \x20   print(reverse(empty))\n\
         \x20   print(reverse([note(\"left\", 1), note(\"right\", 2)]))\n",
    );
}

#[test]
fn dynamic_reverse_is_rejected_with_e0401() {
    let Some(engines) = run_engines(
        "reverse-any-unsupported",
        "fn main():\n    let value: Any = [1, 2, 3]\n    print(reverse(value))\n",
    ) else {
        return;
    };
    assert_eq!(engines.build.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&engines.build.stderr);
    assert!(stderr.contains("error[E0401]"), "{stderr}");
    assert!(stderr.contains("Any"), "{stderr}");
}

#[test]
fn enumerate_lists_match() {
    assert_same(
        "enumerate",
        "struct Point:\n\
         \x20   x: Int\n\
         \x20   label: Str\n\
         \n\
         enum Item:\n\
         \x20   Num(value: Int)\n\
         \x20   Text(text: Str)\n\
         \x20   Empty\n\
         \n\
         fn note(label: Str, value: Int) -> Int:\n\
         \x20   print(label)\n\
         \x20   return value\n\
         \n\
         fn main():\n\
         \x20   let names = [\"a\", \"b\", \"c\"]\n\
         \x20   let pairs = enumerate(names)\n\
         \x20   print(pairs)\n\
         \x20   print(pairs[1].0, pairs[1].1)\n\
         \x20   for (index, name) in enumerate(names):\n\
         \x20       print(index, name)\n\
         \x20   print(enumerate(range(3)))\n\
         \x20   let flags: List[Bool] = [true, false]\n\
         \x20   print(enumerate(flags))\n\
         \x20   let floats: List[Float] = [1.5, -0.0, float(\"NaN\")]\n\
         \x20   print(enumerate(floats))\n\
         \x20   let nested: List[List[Int]] = [[1], [2, 3], []]\n\
         \x20   let enumerated_nested = enumerate(nested)\n\
         \x20   print(enumerated_nested)\n\
         \x20   push(nested[0], 9)\n\
         \x20   print(enumerated_nested[0].1)\n\
         \x20   let points: List[Point] = [Point(x=1, label=\"a\"), Point(x=2, label=\"b\")]\n\
         \x20   print(enumerate(points))\n\
         \x20   let items: List[Item] = [Num(1), Text(\"x\"), Empty()]\n\
         \x20   let enumerated_items = enumerate(items)\n\
         \x20   print(enumerated_items[1].1 == Text(\"x\"))\n\
         \x20   let tuples: List[(Int, Str)] = [(1, \"x\"), (2, \"y\")]\n\
         \x20   print(enumerate(tuples))\n\
         \x20   print(enumerate([5, 6])[1] == (1, 6))\n\
         \x20   let empty: List[Int] = []\n\
         \x20   print(enumerate(empty))\n\
         \x20   print(enumerate([note(\"left\", 1), note(\"right\", 2)]))\n",
    );
}

#[test]
fn dynamic_enumerate_is_rejected_with_e0401() {
    let Some(engines) = run_engines(
        "enumerate-any-unsupported",
        "fn main():\n    let value: Any = [1, 2, 3]\n    print(enumerate(value))\n",
    ) else {
        return;
    };
    assert_eq!(engines.build.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&engines.build.stderr);
    assert!(stderr.contains("error[E0401]"), "{stderr}");
    assert!(stderr.contains("Any"), "{stderr}");
}

#[test]
fn untyped_empty_enumerate_is_rejected_with_e0401() {
    let Some(engines) = run_engines(
        "enumerate-empty-unsupported",
        "fn main():\n    print(enumerate([]))\n",
    ) else {
        return;
    };
    assert_eq!(engines.build.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&engines.build.stderr);
    assert!(stderr.contains("error[E0401]"), "{stderr}");
    assert!(stderr.contains("Any"), "{stderr}");
}

#[test]
fn float_display_matches() {
    assert_same(
        "float-display",
        "fn main():\n\
         \x20   print(0.1 + 0.2)\n\
         \x20   print(1.0 / 3.0)\n\
         \x20   print(1.5, 2.25, 1.0, -0.0)\n\
         \x20   print(1e20)\n\
         \x20   print(1e-10)\n\
         \x20   print(5e-324)\n\
         \x20   print(123456789.123456789)\n\
         \x20   print([0.1 + 0.2, 1.0 / 3.0, 1e20])\n",
    );
}

#[test]
fn list_element_types_match() {
    assert_same(
        "list-element-types",
        "fn main():\n\
         \x20   print([true, false], contains([true], true))\n\
         \x20   print([1.5, 2.25])\n\
         \x20   print([\"a\", \"b\"], contains([\"a\"], \"a\"))\n\
         \x20   let nested: List[List[Str]] = [[\"x\"], []]\n\
         \x20   print(nested)\n",
    );
}

#[test]
fn recursive_struct_list_display_matches() {
    assert_same(
        "recursive-struct-list",
        "struct Node:\n\
         \x20   name: Str\n\
         \x20   children: List[Node]\n\n\
         fn main():\n\
         \x20   let n = Node(name=\"root\", children=[])\n\
         \x20   push(n.children, n)\n\
         \x20   print(n)\n",
    );
}

#[test]
fn large_collection_display_matches() {
    assert_same(
        "large-collection-display",
        "struct Item:\n\
         \x20   id: Int\n\
         \x20   name: Str\n\
         \x20   tags: List[Int]\n\n\
         enum Shape:\n\
         \x20   Circle(radius: Float)\n\
         \x20   Polygon(points: List[Int])\n\
         \x20   Empty\n\n\
         enum Chain:\n\
         \x20   End\n\
         \x20   Link(next: Chain)\n\n\
         fn build(n: Int) -> Chain:\n\
         \x20   if n == 0:\n\
         \x20       return End()\n\
         \x20   return Link(build(n - 1))\n\n\
         fn main():\n\
         \x20   var xs: List[Int] = []\n\
         \x20   var i: Int = 0\n\
         \x20   while i < 5000:\n\
         \x20       push(xs, i)\n\
         \x20       i = i + 1\n\
         \x20   print(len(str(xs)))\n\
         \x20   let item = Item(id=7, name=\"héllo\", tags=xs)\n\
         \x20   print(len(str(item)))\n\
         \x20   print(item)\n\
         \x20   let shapes: List[Shape] = [Circle(2.5), Polygon([1, 2, 3]), Empty()]\n\
         \x20   print(shapes)\n\
         \x20   var m: Map[Str, Int] = {}\n\
         \x20   var j: Int = 0\n\
         \x20   while j < 2000:\n\
         \x20       m[str(j)] = j\n\
         \x20       j = j + 1\n\
         \x20   print(len(str(m)))\n\
         \x20   print(m[\"1999\"])\n\
         \x20   print(len(str(build(70))))\n",
    );
}

#[test]
fn list_iteration_and_mutation_match() {
    assert_same(
        "list-iteration",
        "fn main():\n\
         \x20   let xs = [1, 2, 3]\n\
         \x20   for x in xs:\n\
         \x20       print(x)\n\
         \x20       if x == 1:\n\
         \x20           push(xs, 4)\n\
         \x20       if x == 2:\n\
         \x20           continue\n\
         \x20       if x == 3:\n\
         \x20           break\n\
         \x20   print(xs)\n\
         \x20   print(len(xs))\n",
    );
}

#[test]
fn nested_lists_match() {
    assert_same(
        "nested-lists",
        "fn main():\n\
         \x20   let grid: List[List[Int]] = [[1, 2], [3]]\n\
         \x20   print(grid)\n\
         \x20   print(grid[1][0])\n\
         \x20   grid[1][0] = 30\n\
         \x20   print(grid)\n\
         \x20   print(contains(grid, [2, 3]))\n\
         \x20   print(contains(grid, [2]))\n",
    );
}

#[test]
fn lists_of_structs_match() {
    assert_same(
        "list-of-structs",
        "struct Box:\n\
         \x20   values: List[Int]\n\n\
         fn main():\n\
         \x20   let a = Box(values=[1, 2])\n\
         \x20   let b = Box(values=[1, 2])\n\
         \x20   push(a.values, 3)\n\
         \x20   print(contains([a, b], Box(values=[1, 2, 3])))\n\
         \x20   print(contains([a, b], Box(values=[9])))\n\
         \x20   let p = [a, b]\n\
         \x20   print(p)\n\
         \x20   let alias = a\n\
         \x20   push(alias.values, 4)\n\
         \x20   print(a)\n",
    );
}

#[test]
fn list_fields_and_functions_match() {
    assert_same(
        "list-fields",
        "struct Bag:\n\
         \x20   items: List[Int]\n\
         \x20   label: Str\n\n\
         fn total(xs: List[Int]) -> Int:\n\
         \x20   var sum = 0\n\
         \x20   for x in xs:\n\
         \x20       sum = sum + x\n\
         \x20   return sum\n\n\
         fn make() -> List[Int]:\n\
         \x20   return [1, 2, 3]\n\n\
         fn main():\n\
         \x20   let b = Bag(items=make(), label=\"nums\")\n\
         \x20   push(b.items, 4)\n\
         \x20   print(b)\n\
         \x20   print(total(b.items))\n\
         \x20   print(total(make()))\n",
    );
}

#[test]
fn list_index_evaluation_order_matches() {
    assert_same(
        "list-index-order",
        "fn mark(what: Str, n: Int) -> Int:\n\
         \x20   print(what)\n\
         \x20   return n\n\n\
         fn main():\n\
         \x20   let xs = [1, 2]\n\
         \x20   xs[mark(\"index\", 1)] = mark(\"value\", 9)\n\
         \x20   print(xs)\n\
         \x20   xs[mark(\"read-index\", 0)] = xs[mark(\"read-value\", 1)] + 1\n\
         \x20   print(xs)\n",
    );
}

#[test]
fn list_bounds_error_exits_two() {
    let Some(engines) = run_engines(
        "list-bounds",
        "fn main():\n\
         \x20   let xs = [1, 2]\n\
         \x20   print(\"before\")\n\
         \x20   print(xs[5])\n",
    ) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(native.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&native.stderr).contains("error[R0003]"),
        "{}",
        String::from_utf8_lossy(&native.stderr)
    );
    assert_eq!(engines.interpreter.status.code(), Some(2));
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        String::from_utf8_lossy(&native.stdout)
    );
}

#[test]
fn list_negative_index_exits_two() {
    let Some(engines) = run_engines(
        "list-negative-index",
        "fn main():\n\
         \x20   let xs = [1, 2]\n\
         \x20   print(xs[-1])\n",
    ) else {
        return;
    };
    assert!(engines.build.status.success());
    let native = engines.native.expect("native output");
    assert_eq!(native.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&native.stderr).contains("error[R0003]"),
        "{}",
        String::from_utf8_lossy(&native.stderr)
    );
    assert_eq!(engines.interpreter.status.code(), Some(2));
}

#[test]
fn pop_empty_list_exits_two() {
    let Some(engines) = run_engines(
        "list-pop-empty",
        "fn main():\n\
         \x20   let xs: List[Int] = []\n\
         \x20   print(pop(xs))\n",
    ) else {
        return;
    };
    assert!(engines.build.status.success());
    let native = engines.native.expect("native output");
    assert_eq!(native.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&native.stderr).contains("error[R0003]"),
        "{}",
        String::from_utf8_lossy(&native.stderr)
    );
    assert_eq!(engines.interpreter.status.code(), Some(2));
}

#[test]
fn list_positional_mutation_out_of_range_headlines_match() {
    assert_error_headlines_match(
        "list-insert-out-of-range",
        "fn main():\n    let xs: List[Int] = [1]\n    insert(xs, 2, 3)\n",
    );
    assert_error_headlines_match(
        "list-remove-at-out-of-range",
        "fn main():\n    let xs: List[Int] = [1]\n    print(remove_at(xs, 1))\n",
    );
}

#[test]
fn untyped_empty_list_is_rejected_with_e0401() {
    let Some(engines) = run_engines(
        "empty-list-unsupported",
        "fn main():\n    let xs = []\n    print(xs)\n",
    ) else {
        return;
    };
    assert_eq!(engines.build.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&engines.build.stderr);
    assert!(stderr.contains("error[E0401]"), "{stderr}");
    assert!(stderr.contains("Any"), "{stderr}");
}

#[test]
fn list_of_any_is_rejected_with_e0401() {
    let Some(engines) = run_engines(
        "list-any-unsupported",
        "fn main():\n    let xs: List[Any] = [1, \"two\"]\n    print(xs)\n",
    ) else {
        return;
    };
    assert_eq!(engines.build.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&engines.build.stderr);
    assert!(stderr.contains("error[E0401]"), "{stderr}");
    assert!(stderr.contains("Any"), "{stderr}");
}

#[test]
fn dynamic_insert_is_rejected_with_e0401() {
    let Some(engines) = run_engines(
        "insert-any-unsupported",
        "fn main():\n    let xs: Any = [1]\n    insert(xs, 0, 2)\n",
    ) else {
        return;
    };
    assert_eq!(engines.build.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&engines.build.stderr);
    assert!(stderr.contains("error[E0401]"), "{stderr}");
    assert!(stderr.contains("Any"), "{stderr}");
}

#[test]
fn dynamic_remove_at_is_rejected_with_e0401() {
    let Some(engines) = run_engines(
        "remove-at-any-unsupported",
        "fn main():\n    let xs: Any = [1]\n    print(remove_at(xs, 0))\n",
    ) else {
        return;
    };
    assert_eq!(engines.build.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&engines.build.stderr);
    assert!(stderr.contains("error[E0401]"), "{stderr}");
    assert!(stderr.contains("Any"), "{stderr}");
}

#[test]
fn gradual_container_alias_writes_are_rejected_with_e0401() {
    for (name, source) in [
        (
            "gradual-alias-push-unsupported",
            "fn main():\n    let xs: List[Int] = [1]\n    let alias: Any = xs\n    push(alias, \"s\")\n",
        ),
        (
            "gradual-alias-map-unsupported",
            "fn main():\n    let m: Map[Int, Int] = {1: 2}\n    let alias: Any = m\n    alias[1] = 3\n",
        ),
    ] {
        let Some(engines) = run_engines(name, source) else {
            return;
        };
        assert_eq!(engines.build.status.code(), Some(1), "{name}");
        let stderr = String::from_utf8_lossy(&engines.build.stderr);
        assert!(stderr.contains("error[E0401]"), "{name}: {stderr}");
        assert!(stderr.contains("Any"), "{name}: {stderr}");
    }
}

#[test]
fn dynamic_any_is_rejected_with_e0401() {
    let Some(engines) = run_engines(
        "any-unsupported",
        "fn identity(x: Any) -> Any:\n\
         \x20   return x\n\n\
         fn main():\n\
         \x20   print(identity(1))\n",
    ) else {
        return;
    };
    assert_eq!(engines.build.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&engines.build.stderr);
    assert!(stderr.contains("error[E0401]"), "{stderr}");
    assert!(stderr.contains("Any"), "{stderr}");
}

#[test]
fn dynamic_map_remove_is_rejected_with_e0401() {
    let Some(engines) = run_engines(
        "remove-any-unsupported",
        "fn main():\n    let m: Any = {\"a\": 1}\n    print(remove(m, \"a\"))\n",
    ) else {
        return;
    };
    assert_eq!(engines.build.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&engines.build.stderr);
    assert!(stderr.contains("error[E0401]"), "{stderr}");
    assert!(stderr.contains("Any"), "{stderr}");
}

#[test]
fn value_return_without_annotation_is_rejected() {
    let Some(engines) = run_engines(
        "unannotated-return",
        "fn answer():\n\
         \x20   return 42\n\n\
         fn main():\n\
         \x20   print(answer())\n",
    ) else {
        return;
    };
    assert_eq!(engines.build.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&engines.build.stderr);
    assert!(stderr.contains("error[E0401]"), "{stderr}");
    assert!(stderr.contains("return type annotation"), "{stderr}");
}

#[test]
fn string_indexing_matches() {
    assert_same(
        "string-index",
        "fn text(s: Str) -> Str:\n\
         \x20   print(\"base\")\n\
         \x20   return s\n\n\
         fn index(n: Int) -> Int:\n\
         \x20   print(\"index\")\n\
         \x20   return n\n\n\
         fn main():\n\
         \x20   let s = \"hello\"\n\
         \x20   print(s[0], s[4])\n\
         \x20   print(len(s), type(s[0]))\n\
         \x20   print(text(\"abc\")[index(1)])\n\
         \x20   var i = 0\n\
         \x20   while i < len(s):\n\
         \x20       print(s[i])\n\
         \x20       i = i + 1\n",
    );
}

#[test]
fn string_unicode_indexing_and_iteration_match() {
    assert_same(
        "string-unicode",
        "fn first(s: Str) -> Str:\n\
         \x20   return s[0]\n\n\
         fn main():\n\
         \x20   let s = \"héllo wörld 🚀\"\n\
         \x20   print(len(s))\n\
         \x20   print(s[0], s[1], s[2])\n\
         \x20   print(s[6], s[7])\n\
         \x20   print(s[12])\n\
         \x20   print(first(\"é\"))\n\
         \x20   var out = \"\"\n\
         \x20   for c in s:\n\
         \x20       out = out + c + \".\"\n\
         \x20   print(out)\n",
    );
}

#[test]
fn string_ascii_indexing_iteration_and_concat_match() {
    assert_same(
        "string-ascii-cache",
        "fn main():\n\
         \x20   let s = \"abcXYZ019 !?,.-+\"\n\
         \x20   print(len(s))\n\
         \x20   var out = \"\"\n\
         \x20   for c in s:\n\
         \x20       out = out + c + \"|\"\n\
         \x20   print(out)\n\
         \x20   print(s[0], s[5], s[15])\n\
         \x20   var reversed = \"\"\n\
         \x20   var i = len(s) - 1\n\
         \x20   while i >= 0:\n\
         \x20       reversed = reversed + s[i]\n\
         \x20       i = i - 1\n\
         \x20   print(reversed)\n",
    );
}

#[test]
fn string_iteration_control_flow_matches() {
    assert_same(
        "string-iteration",
        "fn find(s: Str, needle: Str) -> Int:\n\
         \x20   var i = 0\n\
         \x20   for c in s:\n\
         \x20       if c == needle:\n\
         \x20           return i\n\
         \x20       i = i + 1\n\
         \x20   return -1\n\n\
         fn main():\n\
         \x20   for c in \"abc\":\n\
         \x20       print(c)\n\
         \x20       if c == \"b\":\n\
         \x20           continue\n\
         \x20       if c == \"c\":\n\
         \x20           break\n\
         \x20   print(\"done\")\n\
         \x20   print(find(\"héllo\", \"l\"), find(\"héllo\", \"z\"))\n",
    );
}

#[test]
fn string_bounds_and_negative_index_exit_two() {
    for (name, source) in [
        (
            "string-bounds",
            "fn main():\n\
             \x20   let s = \"abc\"\n\
             \x20   print(\"before\")\n\
             \x20   print(s[3])\n",
        ),
        (
            "string-negative-index",
            "fn main():\n\
             \x20   let s = \"abc\"\n\
             \x20   print(s[-1])\n",
        ),
    ] {
        let Some(engines) = run_engines(name, source) else {
            return;
        };
        assert!(
            engines.build.status.success(),
            "build failed: {}",
            String::from_utf8_lossy(&engines.build.stderr)
        );
        let native = engines.native.expect("native output");
        assert_eq!(native.status.code(), Some(2));
        assert!(
            String::from_utf8_lossy(&native.stderr).contains("error[R0003]"),
            "{}",
            String::from_utf8_lossy(&native.stderr)
        );
        assert_eq!(engines.interpreter.status.code(), Some(2));
        assert_eq!(
            String::from_utf8_lossy(&engines.interpreter.stdout),
            String::from_utf8_lossy(&native.stdout)
        );
    }
}

#[test]
fn native_nul_in_string_is_rejected_with_e0401() {
    let Some(engines) = run_engines(
        "nul-string-unsupported",
        "fn main():\n    let s = \"a\0b\"\n    print(s)\n",
    ) else {
        return;
    };
    assert_eq!(engines.interpreter.status.code(), Some(0));
    assert_eq!(engines.build.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&engines.build.stderr);
    assert!(stderr.contains("error[E0401]"), "{stderr}");
    assert!(stderr.contains("NUL"), "{stderr}");
}

#[test]
fn native_call_depth_limit_exits_two() {
    let Some(engines) = run_engines(
        "native-recursion-limit",
        "fn loop(n: Int) -> Int:\n\
         \x20   return loop(n + 1)\n\n\
         fn main():\n\
         \x20   print(loop(0))\n",
    ) else {
        return;
    };
    assert!(engines.build.status.success());
    let native = engines.native.expect("native output");
    assert_eq!(native.status.code(), Some(2));
    assert_eq!(engines.interpreter.status.code(), Some(2));
    let interpreter_stderr = String::from_utf8_lossy(&engines.interpreter.stderr);
    let native_stderr = String::from_utf8_lossy(&native.stderr);
    assert!(native_stderr.contains("error[R0012]"), "{}", native_stderr);
    // The depth limit is reported at the call site, not at the callee
    // declaration. Compare the headline and location lines; the interpreter
    // also prints a source excerpt and stack trace below them.
    let interpreter_head: Vec<&str> = interpreter_stderr.lines().take(2).collect();
    let native_head: Vec<&str> = native_stderr.lines().take(2).collect();
    assert_eq!(
        native_head, interpreter_head,
        "depth-limit location differs\ninterpreter stderr:\n{interpreter_stderr}\nnative stderr:\n{native_stderr}"
    );
}

#[test]
fn map_literals_and_builtins_match() {
    assert_same(
        "map-basics",
        "fn main():\n\
         \x20   let scores = {\"alice\": 3, \"bob\": 5}\n\
         \x20   print(scores)\n\
         \x20   print(scores[\"alice\"])\n\
         \x20   print(len(scores))\n\
         \x20   print(contains(scores, \"bob\"))\n\
         \x20   print(contains(scores, \"carol\"))\n\
         \x20   print(keys(scores))\n\
         \x20   print(values(scores))\n\
         \x20   let ids = {2: \"two\", 1: \"one\"}\n\
         \x20   print(ids[1], contains(ids, 2), keys(ids), values(ids))\n",
    );
}

#[test]
fn map_mutation_and_iteration_match() {
    assert_same(
        "map-mutation",
        "fn main():\n\
         \x20   var counts = {\"a\": 1, \"b\": 2}\n\
         \x20   counts[\"c\"] = 3\n\
         \x20   counts[\"a\"] = 10\n\
         \x20   counts[\"b\"] += 5\n\
         \x20   for key in counts:\n\
         \x20       print(\"{key}={counts[key]}\")\n\
         \x20   print(counts)\n\
         \x20   let alias = counts\n\
         \x20   alias[\"d\"] = 4\n\
         \x20   print(counts)\n\
         \x20   print(alias)\n",
    );
}

#[test]
fn map_remove_matches() {
    assert_same(
        "map-remove",
        "struct Key:\n\
         \x20   n: Int\n\n\
         var calls: Int = 0\n\n\
         fn next_key() -> Str:\n\
         \x20   calls = calls + 1\n\
         \x20   print(\"key\", calls)\n\
         \x20   return \"a\"\n\n\
         fn main():\n\
         \x20   var m: Map[Str, Int] = {\"a\": 1, \"b\": 2, \"c\": 3}\n\
         \x20   print(remove(m, \"b\"), m, len(m), keys(m), values(m))\n\
         \x20   print(remove(m, \"missing\"), m)\n\
         \x20   let alias: Map[Str, Int] = m\n\
         \x20   print(remove(alias, \"a\"), m, alias)\n\
         \x20   m[\"a\"] = 10\n\
         \x20   print(remove(m, next_key()), calls, m)\n\
         \x20   var structs: Map[Key, Str] = {Key(1): \"one\", Key(2): \"two\"}\n\
         \x20   print(remove(structs, Key(1)), structs, remove(structs, Key(9)))\n\
         \x20   var lists: Map[List[Int], Str] = {[1]: \"a\", []: \"empty\"}\n\
         \x20   print(remove(lists, []), lists)\n\
         \x20   var floats: Map[Float, Str] = {-0.0: \"zero\", 1.5: \"one\"}\n\
         \x20   print(remove(floats, 0.0), floats)\n\
         \x20   var big: Map[Int, Int] = {}\n\
         \x20   var i: Int = 0\n\
         \x20   while i < 500:\n\
         \x20       big[i] = i * 10\n\
         \x20       i = i + 1\n\
         \x20   var j: Int = 0\n\
         \x20   while j < 500:\n\
         \x20       if j % 3 == 0:\n\
         \x20           remove(big, j)\n\
         \x20       j = j + 1\n\
         \x20   print(len(big), big[1], big[199], contains(big, 0), contains(big, 3))\n\
         \x20   print(remove(big, 1), remove(big, 199), len(big), keys(big)[0], values(big)[0])\n\
         \x20   var iter: Map[Str, Int] = {\"a\": 1, \"b\": 2, \"c\": 3, \"d\": 4}\n\
         \x20   for k in iter:\n\
         \x20       print(\"visit\", k, len(iter))\n\
         \x20       if k == \"b\":\n\
         \x20           remove(iter, \"d\")\n\
         \x20           remove(iter, \"a\")\n\
         \x20   print(iter, len(iter), keys(iter))\n\
         \x20   let left: Map[Str, Int] = {\"a\": 1, \"b\": 2}\n\
         \x20   remove(left, \"a\")\n\
         \x20   let right: Map[Str, Int] = {\"b\": 2}\n\
         \x20   print(left == right)\n",
    );
}

#[test]
fn large_scalar_maps_match() {
    assert_same(
        "map-large",
        "fn main():\n\
         \x20   var numbers: Map[Int, Int] = {}\n\
         \x20   var i = 0\n\
         \x20   while i < 5000:\n\
         \x20       numbers[i] = i * 3\n\
         \x20       i = i + 1\n\
         \x20   var total = 0\n\
         \x20   i = 0\n\
         \x20   while i < 5000:\n\
         \x20       total = total + numbers[i]\n\
         \x20       i = i + 1\n\
         \x20   numbers[2500] = 1\n\
         \x20   print(len(numbers), total, numbers[2500])\n\
         \x20   print(keys(numbers)[0], keys(numbers)[2500], keys(numbers)[4999])\n\
         \x20   var words: Map[Str, Int] = {}\n\
         \x20   var j = 0\n\
         \x20   while j < 1000:\n\
         \x20       words[\"k{j}\"] = j\n\
         \x20       j = j + 1\n\
         \x20   print(len(words), words[\"k0\"], words[\"k999\"], contains(words, \"missing\"))\n\
         \x20   var floats: Map[Float, Str] = {1.5: \"a\", 2.5: \"b\"}\n\
         \x20   print(floats[1.5], contains(floats, 2.5), len(floats))\n\
         \x20   var flags = {true: 1, false: 2}\n\
         \x20   print(flags, flags[true], flags[false], keys(flags), values(flags))\n\
         \x20   var zeros = {-0.0: \"neg\", 0.0: \"pos\"}\n\
         \x20   print(zeros, len(zeros), zeros[0.0], contains(zeros, -0.0))\n",
    );
}

#[test]
fn map_of_struct_keys_matches() {
    assert_same(
        "map-struct-keys",
        "struct Point:\n\
         \x20   x: Int\n\
         \x20   y: Int\n\n\
         fn main():\n\
         \x20   let labels = {Point(1, 2): \"a\", Point(3, 4): \"b\"}\n\
         \x20   print(labels[Point(1, 2)])\n\
         \x20   print(contains(labels, Point(3, 4)))\n\
         \x20   print(contains(labels, Point(9, 9)))\n\
         \x20   print(keys(labels))\n\
         \x20   print(values(labels))\n\
         \x20   print(labels)\n",
    );
}

#[test]
fn nested_map_equality_matches() {
    assert_same(
        "map-equality",
        "fn main():\n\
         \x20   let grid = {\"a\": {\"x\": 1}, \"b\": {\"x\": 2}}\n\
         \x20   let same = {\"b\": {\"x\": 2}, \"a\": {\"x\": 1}}\n\
         \x20   let other = {\"a\": {\"x\": 1}, \"b\": {\"x\": 3}}\n\
         \x20   print(grid == same)\n\
         \x20   print(grid != same)\n\
         \x20   print(grid == other)\n\
         \x20   print(grid[\"a\"][\"x\"])\n\
         \x20   print(grid)\n",
    );
}

#[test]
fn map_missing_key_exits_two() {
    let Some(engines) = run_engines(
        "map-missing-key",
        "fn main():\n\
         \x20   let scores = {\"a\": 1}\n\
         \x20   print(\"before\")\n\
         \x20   print(scores[\"b\"])\n",
    ) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(native.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&native.stderr).contains("error[R0008]"),
        "{}",
        String::from_utf8_lossy(&native.stderr)
    );
    assert_eq!(engines.interpreter.status.code(), Some(2));
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        String::from_utf8_lossy(&native.stdout)
    );
}

#[test]
fn annotated_empty_map_supports_insertion_and_loops() {
    assert_same(
        "map-empty",
        "fn main():\n\
         \x20   var m: Map[Str, Int] = {}\n\
         \x20   m[\"a\"] = 1\n\
         \x20   m[\"b\"] = 2\n\
         \x20   print(m, len(m))\n\
         \x20   for k in keys(m):\n\
         \x20       print(\"{k}:{m[k]}\")\n\
         \x20   for v in values(m):\n\
         \x20       print(v)\n",
    );
}

#[test]
fn map_of_lists_and_struct_fields_match() {
    assert_same(
        "map-lists",
        "struct Bag:\n\
         \x20   items: Map[Str, List[Int]]\n\
         \x20   name: Str\n\n\
         fn main():\n\
         \x20   let b = Bag(items={\"a\": [1, 2], \"b\": [3]}, name=\"bag\")\n\
         \x20   print(b)\n\
         \x20   print(b.items[\"a\"])\n\
         \x20   print(keys(b.items))\n\
         \x20   print(values(b.items))\n\
         \x20   print(b == Bag(items={\"b\": [3], \"a\": [1, 2]}, name=\"bag\"))\n",
    );
}

#[test]
fn map_evaluation_order_matches() {
    assert_same(
        "map-order",
        "fn key() -> Str:\n\
         \x20   print(\"key\")\n\
         \x20   return \"a\"\n\n\
         fn value() -> Int:\n\
         \x20   print(\"value\")\n\
         \x20   return 9\n\n\
         fn main():\n\
         \x20   var m = {\"a\": 1}\n\
         \x20   m[key()] = value()\n\
         \x20   print(m)\n\
         \x20   m[key()] += 3\n\
         \x20   print(m)\n",
    );
}

#[test]
fn struct_equality_matches() {
    assert_same(
        "struct-equality",
        "struct Point:\n\
         \x20   x: Int\n\
         \x20   y: Int\n\n\
         struct Labeled:\n\
         \x20   point: Point\n\
         \x20   label: Str\n\n\
         fn main():\n\
         \x20   let a = Point(1, 2)\n\
         \x20   let b = Point(1, 2)\n\
         \x20   let c = Point(1, 3)\n\
         \x20   print(a == b, a != b)\n\
         \x20   print(a == c, a != c)\n\
         \x20   print(Labeled(a, \"x\") == Labeled(b, \"x\"))\n\
         \x20   print(Labeled(a, \"x\") == Labeled(b, \"y\"))\n",
    );
}

#[test]
fn map_function_and_global_boundaries_match() {
    assert_same(
        "map-boundaries",
        "var registry: Map[Str, Int] = {\"start\": 1}\n\n\
         fn add(m: Map[Str, Int], k: Str, v: Int):\n\
         \x20   m[k] = v\n\n\
         fn lookup(m: Map[Str, Int], k: Str) -> Int:\n\
         \x20   return m[k]\n\n\
         fn make() -> Map[Str, Int]:\n\
         \x20   return {\"made\": 2}\n\n\
         fn main():\n\
         \x20   add(registry, \"next\", 2)\n\
         \x20   print(registry)\n\
         \x20   print(lookup(registry, \"next\"))\n\
         \x20   let m = make()\n\
         \x20   print(m, lookup(m, \"made\"))\n",
    );
}

#[test]
fn map_nested_assignment_matches() {
    assert_same(
        "map-nested-assign",
        "struct Point:\n\
         \x20   x: Int\n\
         \x20   y: Int\n\n\
         fn main():\n\
         \x20   var grid = {\"row\": [1, 2]}\n\
         \x20   grid[\"row\"][0] = 9\n\
         \x20   grid[\"row\"][1] += 3\n\
         \x20   print(grid)\n\
         \x20   var points = {\"p\": Point(1, 2)}\n\
         \x20   points[\"p\"].x = 5\n\
         \x20   points[\"p\"].y += 4\n\
         \x20   print(points)\n",
    );
}

#[test]
fn cyclic_structural_equality_matches() {
    assert_same(
        "cyclic-equality",
        "struct Node:\n\
         \x20   next: Map[Str, Node]\n\n\
         struct Ring:\n\
         \x20   items: List[Ring]\n\n\
         fn main():\n\
         \x20   var m1: Map[Str, Node] = {}\n\
         \x20   var m2: Map[Str, Node] = {}\n\
         \x20   m1[\"self\"] = Node(next=m1)\n\
         \x20   m2[\"self\"] = Node(next=m2)\n\
         \x20   print(m1 == m2)\n\
         \x20   var a: List[Ring] = []\n\
         \x20   var b: List[Ring] = []\n\
         \x20   push(a, Ring(items=a))\n\
         \x20   push(b, Ring(items=b))\n\
         \x20   print(a == b)\n\
         \x20   print(m1)\n\
         \x20   print(a)\n",
    );
}

#[test]
fn untyped_empty_map_is_rejected_with_e0401() {
    let Some(engines) = run_engines(
        "empty-map-unsupported",
        "fn main():\n    let scores = {}\n    print(scores)\n",
    ) else {
        return;
    };
    assert_eq!(engines.build.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&engines.build.stderr);
    assert!(stderr.contains("error[E0401]"), "{stderr}");
    assert!(stderr.contains("Any"), "{stderr}");
}

#[test]
fn map_of_any_is_rejected_with_e0401() {
    let Some(engines) = run_engines(
        "map-any-unsupported",
        "fn main():\n    let scores: Map[Str, Any] = {\"a\": 1}\n    print(scores)\n",
    ) else {
        return;
    };
    assert_eq!(engines.build.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&engines.build.stderr);
    assert!(stderr.contains("error[E0401]"), "{stderr}");
    assert!(stderr.contains("Any"), "{stderr}");
}

#[cfg(unix)]
#[test]
fn generated_c_temp_file_is_owner_only() {
    use std::os::unix::fs::PermissionsExt;

    if !compiler_available() {
        eprintln!("skipping temp-file test: no C compiler available");
        return;
    }
    let directory = workspace("temp-permissions", "fn main():\n    print(1)\n");
    let source = directory.join("main.vtx");
    let build = vantyx_command()
        .arg("build")
        .arg(&source)
        .arg("-o")
        .arg(directory.join("program"))
        .env("VANTYX_CC", "/bin/false")
        .output()
        .expect("run failing native build");
    assert_eq!(build.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&build.stderr);
    let retained = stderr
        .lines()
        .find_map(|line| line.split("retained at ").nth(1))
        .expect("retained C path in stderr")
        .trim()
        .to_string();
    let metadata = fs::metadata(&retained).expect("retained C file exists");
    assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
    let _ = fs::remove_file(&retained);
}

#[test]
fn default_output_path_is_the_source_stem() {
    if !compiler_available() {
        eprintln!("skipping default-output test: no C compiler available");
        return;
    }
    let directory = workspace("default-output", "print(\"default\")\n");
    let source = directory.join("main.vtx");
    let build = vantyx_command()
        .arg("build")
        .arg(&source)
        .output()
        .expect("build with default output");
    assert!(
        build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&build.stderr)
    );
    let executable = directory.join("main");
    assert!(executable.is_file(), "expected {}", executable.display());
    let output = Command::new(&executable)
        .output()
        .expect("run default output");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "default\n");
}

#[test]
fn build_refuses_to_overwrite_a_source_file() {
    let directory = workspace(
        "build-output-source",
        "fn main():\n    print(\"do not destroy\")\n",
    );
    let source = directory.join("main.vtx");
    let before = fs::read(&source).expect("read source");
    let build = vantyx_command()
        .arg("build")
        .arg(&source)
        .arg("-o")
        .arg(&source)
        .output()
        .expect("build over source");
    assert_eq!(
        build.status.code(),
        Some(64),
        "stderr: {}",
        String::from_utf8_lossy(&build.stderr)
    );
    let stderr = String::from_utf8_lossy(&build.stderr);
    assert!(stderr.contains("is also a source file"), "{stderr}");
    assert!(
        stderr.contains("help: choose a different `-o` path"),
        "{stderr}"
    );
    assert_eq!(fs::read(&source).expect("source still exists"), before);

    let directory = workspace(
        "build-output-module",
        "import \"lib/helper.vtx\"\n\nfn main():\n    print(helper())\n",
    );
    fs::create_dir_all(directory.join("lib")).expect("create module dir");
    let helper = directory.join("lib/helper.vtx");
    fs::write(&helper, "fn helper() -> Int:\n    return 7\n").expect("write module");
    let before = fs::read(&helper).expect("read module");
    let build = vantyx_command()
        .arg("build")
        .arg(directory.join("main.vtx"))
        .arg("-o")
        .arg(&helper)
        .output()
        .expect("build over module");
    assert_eq!(
        build.status.code(),
        Some(64),
        "stderr: {}",
        String::from_utf8_lossy(&build.stderr)
    );
    let stderr = String::from_utf8_lossy(&build.stderr);
    assert!(stderr.contains("is also a source file"), "{stderr}");
    assert_eq!(fs::read(&helper).expect("module still exists"), before);

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        let directory = workspace("build-output-symlink", "fn main():\n    print(1)\n");
        let real = directory.join("real.vtx");
        fs::write(&real, "fn main():\n    print(1)\n").expect("write real source");
        let alias = directory.join("link.vtx");
        symlink(&real, &alias).expect("create symlink");
        let before = fs::read(&real).expect("read real source");
        let build = vantyx_command()
            .arg("build")
            .arg(&alias)
            .arg("-o")
            .arg(&real)
            .output()
            .expect("build over symlinked source");
        assert_eq!(
            build.status.code(),
            Some(64),
            "stderr: {}",
            String::from_utf8_lossy(&build.stderr)
        );
        let stderr = String::from_utf8_lossy(&build.stderr);
        assert!(stderr.contains("is also a source file"), "{stderr}");
        assert_eq!(fs::read(&real).expect("real source still exists"), before);
    }
}

#[test]
fn enums_and_match_statements_match() {
    assert_same(
        "enum-statements",
        r#"enum Token:
    Number(value: Int)
    Word(text: Str)
    End

fn describe(token: Token) -> Str:
    match token:
        Number(value):
            return "number {value}"
        Word(text):
            return "word {text}"
        End:
            return "end"

fn main():
    print(describe(Number(42)))
    print(describe(Word("hi")))
    print(describe(End()))
    print(Number(7))
    print(Word("hello"))
    print(End())
    print(type(Number(1)))
    print(Number(1) == Number(1))
    print(Number(1) == Number(2))
    print(Number(1) == Word("hi"))
"#,
    );
}

#[test]
fn match_expressions_match() {
    assert_same(
        "enum-match-expressions",
        r#"enum Color:
    Red
    Green
    Blue

fn score(color: Color) -> Int:
    return match color:
        Red: 1
        Green: 2
        Blue: 3

fn main():
    let colors: List[Color] = [Red(), Green(), Blue()]
    for color in colors:
        print(score(color))
        print(color)
"#,
    );
}

#[test]
fn scalar_literal_match_patterns_match() {
    assert_same(
        "scalar-literal-patterns",
        r#"fn classify(n: Int) -> Str:
    return match n:
        0: "zero"
        1: "one"
        -1: "minus one"
        _: "many"

fn truth(b: Bool) -> Int:
    return match b:
        true: 1
        false: 0

fn code(s: Str) -> Int:
    return match s:
        "alpha": 1
        "beta": 2
        _: 0

fn main():
    for n in [-2, -1, 0, 1, 2]:
        print(classify(n))
    print(truth(true))
    print(truth(false))
    print(code("alpha"))
    print(code("beta"))
    print(code("gamma"))
    let three: Str = match 3:
        3: "three"
        _: "other"
    print(three)
"#,
    );
}

#[test]
fn match_guards_match() {
    assert_same(
        "match-guards",
        r#"enum Shape:
    Circle(radius: Int)
    Rect(width: Int, height: Int)

var checks: Int = 0

fn positive(n: Int) -> Bool:
    checks = checks + 1
    return n > 0

fn classify(shape: Shape) -> Str:
    match shape:
        Circle(radius) if radius > 10:
            return "big circle"
        Circle(radius):
            return "circle {radius}"
        Rect(width, height) if width == height:
            return "square"
        Rect(width, height):
            return "rect"

fn sign(n: Int) -> Str:
    return match n:
        0: "zero"
        _ if positive(n): "positive"
        _: "negative"

fn score(shape: Shape) -> Int:
    return match shape:
        Circle(radius) if radius > 10: 100
        Circle(radius): radius
        Rect(width, height) if width == height: width * height
        Rect(width, height): width + height

fn greeting(name: Str, known: Bool) -> Str:
    return match name:
        "admin" if known: "admin known"
        "admin": "admin"
        _: "guest"

fn main():
    print(classify(Circle(20)))
    print(classify(Circle(5)))
    print(classify(Rect(3, 3)))
    print(classify(Rect(2, 5)))
    print(sign(-4))
    print(sign(0))
    print(sign(9))
    print(score(Circle(20)))
    print(score(Circle(5)))
    print(score(Rect(3, 3)))
    print(score(Rect(2, 5)))
    print(greeting("admin", true))
    print(greeting("admin", false))
    print(greeting("bob", true))
    print(checks)

main()
"#,
    );
}

#[test]
fn conditions_with_calls_match() {
    // Regression: `if`/`elif`/`while` conditions that lower to a C statement
    // expression (any call or short-circuit expression) were emitted without
    // the extra parentheses the `if` grammar requires, so the generated C did
    // not compile.
    assert_same(
        "conditions-with-calls",
        r#"var calls: Int = 0

fn ready() -> Bool:
    calls += 1
    return calls <= 2

fn label() -> Str:
    calls += 1
    return "ready"

fn main():
    if ready():
        print("if")
    if calls == 1:
        print("once")
    if false:
        print("no")
    elif ready():
        print("elif")
    print(calls)
    var i = 0
    while ready() and i < 10:
        i += 1
    print(i)
    print(calls)
    if label() == "ready":
        print("label")
    print(calls)

main()
"#,
    );
}

#[test]
fn short_circuit_operands_match() {
    // Regression: the native backend hoisted both operands of `and`/`or` into
    // temporaries, evaluating the right operand even when the left operand
    // decided the result. That silently changed observable side effects.
    assert_same(
        "short-circuit-operands",
        r#"var calls: Int = 0

fn yes() -> Bool:
    calls += 1
    return true

fn no() -> Bool:
    calls += 1
    return false

fn main():
    print(false and yes())
    print(calls)
    print(true or yes())
    print(calls)
    print(true and no())
    print(calls)
    print(false or no())
    print(calls)
    print((no() and yes()) or yes())
    print(calls)
    if false and yes():
        print("bad")
    if true or yes():
        print("good")
    print(calls)
    let verdict = match 1:
        1 if false and yes(): "bad"
        _: "ok"
    print(verdict)
    print(calls)

main()
"#,
    );
}

#[test]
fn dead_code_after_return_matches() {
    assert_same(
        "dead-code-after-return",
        r#"fn classify(n: Int) -> Int:
    if n > 0:
        return 1
    else:
        return 2
    print("dead")

fn main():
    print(classify(1))
    print(classify(-1))
"#,
    );
}

#[test]
fn effectful_binary_operands_keep_left_to_right_order() {
    assert_same(
        "effectful-binary-order",
        r#"var log: Str = ""

fn n(x: Int) -> Int:
    log = log + str(x)
    return x

fn main():
    print(n(1) * 10 + n(2))
    print(log)
    print(n(3) < n(4))
    print(log)

main()
"#,
    );
}

#[test]
fn enums_in_structs_and_structs_in_payloads_match() {
    assert_same(
        "enum-struct-payloads",
        r#"struct Coord:
    x: Int
    y: Int

enum Inner:
    A
    B

enum Payload:
    At(value: Coord)
    Items(values: List[Int])
    Lookup(entries: Map[Str, Int])
    Nested(inner: Inner)

struct Holder:
    token: Inner
    many: List[Inner]
    table: Map[Str, Inner]

fn main():
    print(At(Coord(1, 2)))
    print(Items([1, 2, 3]))
    print(Lookup({"a": 1}))
    print(Nested(B()))
    print(At(Coord(1, 2)) == At(Coord(1, 2)))
    print(Items([1, 2]) == Items([1, 2]))
    print(Lookup({"a": 1}) == Lookup({"a": 1}))
    let holder = Holder(A(), [A(), B()], {"x": B()})
    print(holder)
    print(holder.many[1])
    print(holder.table["x"])
"#,
    );
}

#[test]
fn mutually_recursive_structs_and_enums_match() {
    assert_same(
        "enum-mutual-recursion",
        r#"struct Holder:
    flag: Flag
    flags: List[Flag]

enum Flag:
    On
    Off(value: Holder)

fn main():
    let holder = Holder(On(), [On(), Off(Holder(On(), []))])
    print(holder)
    print(holder.flag)
    print(holder.flags[1])
    print(holder == Holder(On(), [On(), Off(Holder(On(), []))]))
"#,
    );
}

#[test]
fn recursive_enums_match() {
    assert_same(
        "enum-recursive",
        r#"enum Tree:
    Leaf(value: Int)
    Node(left: Tree, right: Tree)

fn total(tree: Tree) -> Int:
    match tree:
        Leaf(value):
            return value
        Node(left, right):
            return total(left) + total(right)

fn main():
    let tree = Node(Leaf(1), Node(Leaf(2), Leaf(3)))
    print(total(tree))
    print(tree)
    print(tree == Node(Leaf(1), Node(Leaf(2), Leaf(3))))
    print(tree == Node(Leaf(1), Node(Leaf(2), Leaf(4))))
"#,
    );
}

#[test]
fn deep_enum_display_and_equality_match() {
    assert_same(
        "enum-deep",
        r#"enum Chain:
    End
    Link(next: Chain)

fn make(n: Int) -> Chain:
    if n == 0:
        return End()
    return Link(make(n - 1))

fn main():
    print(make(5))
    print(make(70))
    print(make(70) == make(70))
    print(make(70) == make(69))
"#,
    );
}

#[test]
fn enum_collections_and_map_keys_match() {
    assert_same(
        "enum-collections",
        r#"enum Key:
    Alpha
    Beta
    Gamma

enum Mixed:
    Nothing
    One(value: Int)

fn main():
    let buckets: Map[Key, Str] = {Alpha(): "a", Beta(): "b", Gamma(): "c"}
    print(buckets[Alpha()])
    print(buckets[Beta()])
    print(buckets[Gamma()])
    let lookup: Map[Str, Mixed] = {"x": One(1), "y": Nothing()}
    print(lookup["x"])
    print(lookup["y"])
    let items: List[Mixed] = [Nothing(), One(2)]
    for item in items:
        print(item)
"#,
    );
}

#[test]
fn enum_wildcards_shadowing_and_nesting_match() {
    assert_same(
        "enum-wildcards",
        r#"enum Flag:
    On
    Off

fn choose(flag: Flag) -> Int:
    let outer = 100
    return match flag:
        On: 1
        _: outer

fn first(flag: Flag) -> Int:
    return match flag:
        _: 1
        On: 2

fn nested(flag: Flag):
    match flag:
        On:
            match Off():
                Off:
                    print("inner off")
                _:
                    print("inner other")
        Off:
            print("outer off")

fn main():
    print(choose(On()))
    print(choose(Off()))
    print(first(On()))
    nested(On())
    nested(Off())
"#,
    );
}

#[test]
fn enum_cycles_display_and_equality_match() {
    assert_same(
        "enum-cycles",
        r#"struct Node:
    children: List[Node]

enum Wrap:
    NodeValue(node: Node)
    Plain

fn main():
    let first = Node([])
    push(first.children, first)
    let second = Node([])
    push(second.children, second)
    print(NodeValue(first))
    print(NodeValue(second))
    print(NodeValue(first) == NodeValue(first))
    print(NodeValue(first) == NodeValue(second))
    print(NodeValue(first) == Plain())
"#,
    );
}

#[test]
fn any_enum_payload_is_rejected_with_e0401() {
    let Some(engines) = run_engines(
        "enum-any-payload",
        "enum Boxed:\n    Value(value: Any)\n\nfn main():\n    print(Value(1))\n",
    ) else {
        return;
    };
    assert_eq!(engines.build.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&engines.build.stderr);
    assert!(stderr.contains("error[E0401]"), "{stderr}");
    assert!(stderr.contains("variant payload"), "{stderr}");
}

#[test]
fn dynamic_enum_match_is_rejected_with_e0401() {
    let Some(engines) = run_engines(
        "enum-dynamic-match",
        "enum Boxed:\n    Value(number: Int)\n\n\
         fn unwrap(value: Any) -> Int:\n    match value:\n\
         \x20       Value(number):\n            return number\n\
         \x20       _:\n            return 0\n\n\
         fn main():\n    print(unwrap(Value(7)))\n",
    ) else {
        return;
    };
    assert_eq!(engines.build.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&engines.build.stderr);
    assert!(stderr.contains("error[E0401]"), "{stderr}");
    assert!(stderr.contains("parameter has type Any"), "{stderr}");
}

#[test]
fn or_patterns_match_alternatives_and_bind_payloads() {
    assert_same(
        "enum-or-pattern",
        "enum Shape:\n    Circle(radius: Int, tag: Str)\n    Square(side: Int, tag: Str)\n    Point\n\n\
         fn value(shape: Shape) -> Int:\n    return match shape:\n\
         \x20       Circle(size, _) | Square(size, _): size\n\
         \x20       Point(): 0\n\n\
         fn classify(shape: Shape) -> Str:\n    match shape:\n\
         \x20       Circle(size, tag) | Square(size, tag) if size > 5:\n            return tag\n\
         \x20       Circle(size, tag) | Square(size, tag):\n            return \"small \" + tag\n\
         \x20       Point():\n            return \"point\"\n\n\
         fn label(n: Int) -> Str:\n    return match n:\n\
         \x20       1 | 2: \"small\"\n\
         \x20       3 | 4 if n > 0: \"medium\"\n\
         \x20       _: \"other\"\n\n\
         fn flag(value: Bool) -> Str:\n    return match value:\n\
         \x20       true | false: \"covered\"\n\n\
         fn main():\n\
         \x20   print(value(Circle(7, \"circle\")))\n\
         \x20   print(value(Square(9, \"square\")))\n\
         \x20   print(value(Point()))\n\
         \x20   print(classify(Circle(6, \"big circle\")))\n\
         \x20   print(classify(Square(2, \"square\")))\n\
         \x20   print(classify(Point()))\n\
         \x20   print(label(2))\n\
         \x20   print(label(4))\n\
         \x20   print(label(8))\n\
         \x20   print(flag(false))\n",
    );
}

#[test]
fn or_patterns_bind_nested_payloads() {
    assert_same(
        "enum-or-nested-pattern",
        "enum Tree:\n    Leaf(value: Int)\n    Node(left: Tree, right: Tree)\n\n\
         fn tree_value(tree: Tree) -> Int:\n    return match tree:\n\
         \x20       Leaf(value) | Node(Leaf(value), _) | Node(_, Leaf(value)): value\n\
         \x20       Node(_, _): -1\n\n\
         fn main():\n\
         \x20   print(tree_value(Leaf(4)))\n\
         \x20   print(tree_value(Node(Leaf(5), Leaf(6))))\n\
         \x20   print(tree_value(Node(Leaf(7), Leaf(8))))\n\
         \x20   print(tree_value(Node(Node(Leaf(9), Leaf(9)), Node(Leaf(9), Leaf(9)))))\n",
    );
}

#[test]
fn range_patterns_match_half_open_and_inclusive_bounds() {
    assert_same(
        "enum-range-pattern",
        "fn classify(n: Int) -> Str:\n    return match n:\n\
         \x20       0..=9: \"digit\"\n\
         \x20       10..100: \"small\"\n\
         \x20       -10..0: \"negative\"\n\
         \x20       100..=100: \"hundred\"\n\
         \x20       _: \"other\"\n\n\
         enum Code:\n    Small(n: Int)\n    Big(n: Int)\n\n\
         fn label(code: Code) -> Str:\n    return match code:\n\
         \x20       Small(0..=9): \"small-digit\"\n\
         \x20       Small(n) if n < 0: \"small-negative\"\n\
         \x20       Small(_): \"small\"\n\
         \x20       Big(n) if n >= 1000: \"big\"\n\
         \x20       Big(_): \"medium\"\n\n\
         fn bucket(n: Int) -> Str:\n    return match n:\n\
         \x20       1..=3 | 5..=7: \"low\"\n\
         \x20       8..=9: \"high\"\n\
         \x20       _: \"other\"\n\n\
         fn main():\n\
         \x20   print(classify(0))\n\
         \x20   print(classify(9))\n\
         \x20   print(classify(10))\n\
         \x20   print(classify(99))\n\
         \x20   print(classify(-10))\n\
         \x20   print(classify(-1))\n\
         \x20   print(classify(100))\n\
         \x20   print(classify(101))\n\
         \x20   print(label(Small(5)))\n\
         \x20   print(label(Small(-3)))\n\
         \x20   print(label(Small(50)))\n\
         \x20   print(label(Big(1000)))\n\
         \x20   print(label(Big(4)))\n\
         \x20   print(bucket(2))\n\
         \x20   print(bucket(6))\n\
         \x20   print(bucket(8))\n\
         \x20   print(bucket(4))\n",
    );
}

#[test]
fn nested_patterns_match() {
    assert_same(
        "enum-nested-pattern",
        "enum Tree:\n    Leaf(value: Int)\n    Node(left: Tree, right: Tree)\n\n\
         fn sum(tree: Tree) -> Int:\n    match tree:\n\
         \x20       Leaf(value):\n            return value\n\
         \x20       Node(Leaf(left), Leaf(right)):\n            return left + right\n\
         \x20       Node(Leaf(left), _):\n            return left\n\
         \x20       Node(_, Leaf(right)):\n            return right\n\
         \x20       Node(_, _):\n            return 0\n\n\
         fn right_sum(tree: Tree) -> Int:\n    return match tree:\n\
         \x20       Leaf(value): value\n\
         \x20       Node(Leaf(value), right): value + right_sum(right)\n\
         \x20       Node(_, _): 0\n\n\
         fn classify(tree: Tree) -> Str:\n    return match tree:\n\
         \x20       Leaf(1): \"one\"\n\
         \x20       Leaf(value) if value > 5: \"big leaf\"\n\
         \x20       Leaf(_): \"leaf\"\n\
         \x20       Node(Leaf(value), _) if value > 3: \"left big\"\n\
         \x20       Node(_, _): \"node\"\n\n\
         enum Maybe:\n    Nothing\n    Just(value: Maybe)\n    Number(value: Int)\n\n\
         fn describe(value: Maybe) -> Str:\n    return match value:\n\
         \x20       Just(Nothing()): \"just nothing\"\n\
         \x20       Just(Just(_)): \"double\"\n\
         \x20       Just(Number(number)) if number > 0: \"positive\"\n\
         \x20       Just(Number(_)): \"number\"\n\
         \x20       Nothing(): \"nothing\"\n\
         \x20       Number(_): \"raw\"\n\n\
         fn main():\n\
         \x20   print(sum(Leaf(7)))\n\
         \x20   print(sum(Node(Leaf(2), Leaf(3))))\n\
         \x20   print(sum(Node(Leaf(4), Node(Leaf(9), Leaf(9)))))\n\
         \x20   print(sum(Node(Node(Leaf(9), Leaf(9)), Leaf(5))))\n\
         \x20   print(sum(Node(Node(Leaf(9), Leaf(9)), Node(Leaf(9), Leaf(9)))))\n\
         \x20   print(right_sum(Node(Leaf(1), Node(Leaf(2), Leaf(3)))))\n\
         \x20   print(right_sum(Node(Node(Leaf(9), Leaf(9)), Leaf(4))))\n\
         \x20   print(classify(Leaf(1)))\n\
         \x20   print(classify(Leaf(9)))\n\
         \x20   print(classify(Leaf(2)))\n\
         \x20   print(classify(Node(Leaf(4), Leaf(1))))\n\
         \x20   print(classify(Node(Leaf(1), Leaf(1))))\n\
         \x20   print(describe(Nothing()))\n\
         \x20   print(describe(Just(Nothing())))\n\
         \x20   print(describe(Just(Just(Nothing()))))\n\
         \x20   print(describe(Just(Number(7))))\n\
         \x20   print(describe(Just(Number(-1))))\n\
         \x20   print(describe(Number(3)))\n",
    );
}

#[test]
fn imported_functions_structs_and_enums_match() {
    let directory = workspace(
        "modules",
        "from \"lib/math.vtx\" import Point, double, sum\n\
         import \"lib/kind.vtx\"\n\n\
         fn main():\n\
         \x20   let p = Point(3, 4)\n\
         \x20   print(double(sum(p)))\n\
         \x20   print(describe(Number(7)))\n",
    );
    fs::create_dir_all(directory.join("lib")).expect("create module dir");
    fs::write(
        directory.join("lib/math.vtx"),
        "struct Point:\n\
         \x20   x: Int\n\
         \x20   y: Int\n\n\
         fn sum(p: Point) -> Int:\n\
         \x20   return p.x + p.y\n\n\
         fn double(x: Int) -> Int:\n\
         \x20   return x * 2\n",
    )
    .expect("write math module");
    fs::write(
        directory.join("lib/kind.vtx"),
        "import \"math.vtx\"\n\n\
         enum Kind:\n\
         \x20   Number(value: Int)\n\
         \x20   Empty\n\n\
         fn describe(kind: Kind) -> Str:\n\
         \x20   match kind:\n\
         \x20       Number(value):\n\
         \x20           return \"number {value}\"\n\
         \x20       Empty:\n\
         \x20           return \"empty\"\n",
    )
    .expect("write kind module");

    let Some(engines) = run_engines_in(directory, "modules") else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "native build failed:\n{}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(engines.interpreter.status.code(), native.status.code());
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        String::from_utf8_lossy(&native.stdout)
    );
    assert_eq!(String::from_utf8_lossy(&native.stdout), "14\nnumber 7\n");
}

#[test]
fn file_io_matches() {
    let source = "fn main():\n\
         \x20   write_file(\"note.txt\", \"discarded\")\n\
         \x20   write_file(\"note.txt\", \"héllo\")\n\
         \x20   append_file(\"note.txt\", \" 🌍\")\n\
         \x20   print(read_file(\"note.txt\"))\n\
         \x20   print(file_exists(\"note.txt\"))\n\
         \x20   print(file_exists(\"missing.txt\"))\n\
         \x20   print(file_exists(\".\"))\n";
    let Some(engines) = run_engines_with_cwd("file-io", source) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "native build failed:\n{}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(engines.interpreter.status.code(), native.status.code());
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        "héllo 🌍\ntrue\nfalse\ntrue\n"
    );
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        String::from_utf8_lossy(&native.stdout)
    );
    assert_eq!(
        fs::read_to_string(
            engines
                .executable
                .parent()
                .expect("directory")
                .join("note.txt")
        )
        .expect("read note"),
        "héllo 🌍"
    );
}

#[test]
fn file_io_evaluates_arguments_left_to_right() {
    let source = "fn path_for() -> Str:\n\
         \x20   print(\"path\")\n\
         \x20   return \"order.txt\"\n\n\
         fn contents_for() -> Str:\n\
         \x20   print(\"text\")\n\
         \x20   return \"x\"\n\n\
         fn main():\n\
         \x20   write_file(path_for(), contents_for())\n\
         \x20   print(read_file(\"order.txt\"))\n";
    let Some(engines) = run_engines_with_cwd("file-io-order", source) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "native build failed:\n{}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(engines.interpreter.status.code(), native.status.code());
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        "path\ntext\nx\n"
    );
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        String::from_utf8_lossy(&native.stdout)
    );
}

#[test]
fn atomic_file_io_matches() {
    let source = "fn main():\n\
         \x20   write_file_atomic(\"note.txt\", \"discarded\")\n\
         \x20   write_file_atomic(\"note.txt\", \"héllo\")\n\
         \x20   print(read_file(\"note.txt\"))\n\
         \x20   write_file_atomic(\"empty.txt\", \"\")\n\
         \x20   print(file_exists(\"empty.txt\"), file_size(\"empty.txt\"))\n";
    let Some(engines) = run_engines_with_cwd("atomic-file-io", source) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "native build failed:\n{}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let directory = engines
        .executable
        .parent()
        .expect("executable directory")
        .to_path_buf();
    let native = engines.native.expect("native output");
    assert_eq!(engines.interpreter.status.code(), native.status.code());
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        "héllo\ntrue 0\n"
    );
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        String::from_utf8_lossy(&native.stdout)
    );
    assert_eq!(
        fs::read_to_string(directory.join("note.txt")).expect("read note"),
        "héllo"
    );
    assert!(
        !has_atomic_temp(&directory),
        "atomic write left a temporary file"
    );
}

#[test]
fn atomic_file_io_errors_match() {
    for (label, call) in [
        (
            "atomic-file-io-missing",
            "write_file_atomic(\"missing/note.txt\", \"x\")",
        ),
        (
            "atomic-file-io-directory",
            "write_file_atomic(\"blocked\", \"x\")",
        ),
        ("atomic-file-io-empty", "write_file_atomic(\"\", \"x\")"),
    ] {
        let source = format!("fn main():\n    {call}\n");
        let directory = workspace(label, &source);
        fs::create_dir(directory.join("blocked")).expect("create blocked directory");
        let Some(engines) = run_engines_in_mode(directory.clone(), label, true) else {
            return;
        };
        assert!(
            engines.build.status.success(),
            "{label} native build failed:\n{}",
            String::from_utf8_lossy(&engines.build.stderr)
        );
        let interpreter_first = String::from_utf8_lossy(&engines.interpreter.stderr)
            .lines()
            .next()
            .unwrap_or_default()
            .to_string();
        let native = engines.native.expect("native output");
        assert_eq!(engines.interpreter.status.code(), Some(2), "{label}");
        assert_eq!(native.status.code(), Some(2), "{label}");
        assert_eq!(
            String::from_utf8_lossy(&engines.interpreter.stdout),
            String::from_utf8_lossy(&native.stdout),
            "{label}"
        );
        let native_first = String::from_utf8_lossy(&native.stderr)
            .lines()
            .next()
            .unwrap_or_default()
            .to_string();
        assert_eq!(interpreter_first, native_first, "{label}");
        assert!(
            interpreter_first.contains("error[R0015]"),
            "{label}: {interpreter_first}"
        );
        assert!(
            !has_atomic_temp(&directory),
            "{label} left a temporary file"
        );
    }
}

#[cfg(unix)]
#[test]
fn atomic_file_io_links_match() {
    use std::os::unix::fs::symlink;

    let source = "fn main():\n\
         \x20   write_file_atomic(\"link.txt\", \"via-link\")\n\
         \x20   print(read_file(\"link.txt\"), read_file(\"target.txt\"), is_symlink(\"link.txt\"))\n\
         \x20   write_file_atomic(\"alias.txt\", \"via-alias\")\n\
         \x20   print(read_file(\"alias.txt\"), read_file(\"original.txt\"))\n\
         \x20   write_file_atomic(\"readonly.txt\", \"replaced-readonly\")\n\
         \x20   print(read_file(\"readonly.txt\"))\n\
         \x20   write_file_atomic(\"dangling.txt\", \"dangling-now-file\")\n\
         \x20   print(read_file(\"dangling.txt\"), is_symlink(\"dangling.txt\"))\n";
    let directory = workspace("atomic-file-io-links", source);
    fs::write(directory.join("target.txt"), "target-old").expect("write target");
    fs::write(directory.join("original.txt"), "original").expect("write original");
    fs::write(directory.join("readonly.txt"), "readonly").expect("write readonly");
    let mut readonly_permissions = fs::metadata(directory.join("readonly.txt"))
        .expect("readonly metadata")
        .permissions();
    readonly_permissions.set_readonly(true);
    fs::set_permissions(directory.join("readonly.txt"), readonly_permissions)
        .expect("set readonly permissions");
    symlink("target.txt", directory.join("link.txt")).expect("create symlink");
    symlink("missing-target", directory.join("dangling.txt")).expect("create dangling symlink");
    fs::hard_link(directory.join("original.txt"), directory.join("alias.txt"))
        .expect("create hard link");
    let Some(engines) = run_engines_in_mode(directory.clone(), "atomic-file-io-links", true) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "native build failed:\n{}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(engines.interpreter.status.code(), Some(0));
    assert_eq!(native.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        "via-link target-old false\nvia-alias original\nreplaced-readonly\ndangling-now-file false\n"
    );
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        String::from_utf8_lossy(&native.stdout)
    );
    assert_eq!(
        fs::read_to_string(directory.join("target.txt")).expect("read target"),
        "target-old"
    );
    assert_eq!(
        fs::read_to_string(directory.join("original.txt")).expect("read original"),
        "original"
    );
    assert_eq!(
        fs::read_to_string(directory.join("alias.txt")).expect("read alias"),
        "via-alias"
    );
    assert!(
        !fs::symlink_metadata(directory.join("link.txt"))
            .expect("link metadata")
            .file_type()
            .is_symlink(),
        "atomic replacement should replace the symlink itself"
    );
    assert_eq!(
        fs::read_to_string(directory.join("readonly.txt")).expect("read readonly"),
        "replaced-readonly"
    );
    assert_eq!(
        fs::read_to_string(directory.join("dangling.txt")).expect("read dangling"),
        "dangling-now-file"
    );
    assert!(
        !fs::symlink_metadata(directory.join("dangling.txt"))
            .expect("dangling metadata")
            .file_type()
            .is_symlink(),
        "atomic replacement should replace a dangling symlink"
    );
}

#[test]
fn atomic_file_io_any_path_is_rejected_with_e0401() {
    let source = "fn save(path: Any):\n\
         \x20   write_file_atomic(path, \"x\")\n\n\
         fn main():\n\
         \x20   save(\"data.txt\")\n";
    let directory = workspace("atomic-file-io-any", source);
    let Some(engines) = run_engines_in_mode(directory, "atomic-file-io-any", true) else {
        return;
    };
    assert_eq!(engines.interpreter.status.code(), Some(0));
    assert_eq!(engines.build.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&engines.build.stderr);
    assert!(stderr.contains("error[E0401]"), "{stderr}");
    assert!(stderr.contains("Any"), "{stderr}");
}

#[test]
fn atomic_file_io_evaluates_arguments_left_to_right() {
    let source = "fn path_for() -> Str:\n\
         \x20   print(\"path\")\n\
         \x20   return \"order.txt\"\n\n\
         fn contents_for() -> Str:\n\
         \x20   print(\"text\")\n\
         \x20   return \"x\"\n\n\
         fn main():\n\
         \x20   write_file_atomic(path_for(), contents_for())\n\
         \x20   print(read_file(\"order.txt\"))\n";
    let Some(engines) = run_engines_with_cwd("atomic-file-io-order", source) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "native build failed:\n{}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(engines.interpreter.status.code(), native.status.code());
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        "path\ntext\nx\n"
    );
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        String::from_utf8_lossy(&native.stdout)
    );
}

#[test]
fn file_io_size_limit_matches() {
    let source = "fn main():\n    print(read_file(\"huge.bin\"))\n";
    let directory = workspace("file-io-size-limit", source);
    let file = fs::File::create(directory.join("huge.bin")).expect("create huge file");
    file.set_len(64 * 1024 * 1024 + 1)
        .expect("extend huge file");
    drop(file);
    let Some(engines) = run_engines_in_mode(directory, "file-io-size-limit", true) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "native build failed:\n{}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(engines.interpreter.status.code(), Some(2));
    assert_eq!(native.status.code(), Some(2));
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        String::from_utf8_lossy(&native.stdout)
    );
    for stderr in [&engines.interpreter.stderr, &native.stderr] {
        let stderr = String::from_utf8_lossy(stderr);
        assert!(stderr.contains("error[R0015]"), "{stderr}");
        assert!(stderr.contains("64 MiB"), "{stderr}");
    }
}

#[test]
fn file_io_any_paths_are_rejected_with_e0401() {
    for (label, source) in [
        (
            "file-io-any-read",
            "fn show(path: Any):\n\
             \x20   print(read_file(path))\n\n\
             fn main():\n\
             \x20   show(\"data.txt\")\n",
        ),
        (
            "file-io-any-write",
            "fn save(path: Any):\n\
             \x20   write_file(path, \"x\")\n\n\
             fn main():\n\
             \x20   save(\"data.txt\")\n",
        ),
    ] {
        let directory = workspace(label, source);
        fs::write(directory.join("data.txt"), "data").expect("write data");
        let Some(engines) = run_engines_in_mode(directory, label, true) else {
            return;
        };
        assert_eq!(engines.interpreter.status.code(), Some(0));
        assert_eq!(engines.build.status.code(), Some(1));
        let stderr = String::from_utf8_lossy(&engines.build.stderr);
        assert!(stderr.contains("error[E0401]"), "{stderr}");
        assert!(stderr.contains("Any"), "{stderr}");
    }
}

#[test]
fn file_io_read_errors_match() {
    for (label, bytes) in [
        ("file-io-invalid-utf8", vec![0xff, 0xfe]),
        ("file-io-overlong", vec![0xc0, 0xaf]),
        ("file-io-surrogate", vec![0xed, 0xa0, 0x80]),
        ("file-io-too-large", vec![0xf4, 0x90, 0x80, 0x80]),
        ("file-io-truncated", vec![0xe2, 0x82]),
        ("file-io-nul", b"a\0b".to_vec()),
    ] {
        let source = "fn main():\n    print(read_file(\"data.bin\"))\n";
        let directory = workspace(label, source);
        fs::write(directory.join("data.bin"), &bytes).expect("write data file");
        let Some(engines) = run_engines_in_mode(directory, label, true) else {
            return;
        };
        assert!(
            engines.build.status.success(),
            "native build failed:\n{}",
            String::from_utf8_lossy(&engines.build.stderr)
        );
        let native = engines.native.expect("native output");
        assert_eq!(engines.interpreter.status.code(), Some(2));
        assert_eq!(native.status.code(), Some(2));
        assert_eq!(
            String::from_utf8_lossy(&engines.interpreter.stdout),
            String::from_utf8_lossy(&native.stdout)
        );
        assert!(
            String::from_utf8_lossy(&native.stderr).contains("error[R0015]"),
            "{}",
            String::from_utf8_lossy(&native.stderr)
        );
    }
}

#[test]
fn file_io_write_and_missing_read_errors_match() {
    let source = "fn main():\n\
         \x20   write_file(\"blocked\", \"x\")\n";
    let directory = workspace("file-io-write-error", source);
    fs::create_dir(directory.join("blocked")).expect("create blocked directory");
    let Some(engines) = run_engines_in_mode(directory, "file-io-write-error", true) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "native build failed:\n{}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(engines.interpreter.status.code(), Some(2));
    assert_eq!(native.status.code(), Some(2));
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        String::from_utf8_lossy(&native.stdout)
    );
    assert!(
        String::from_utf8_lossy(&native.stderr).contains("error[R0015]"),
        "{}",
        String::from_utf8_lossy(&native.stderr)
    );

    let missing_source = "fn main():\n    print(read_file(\"missing.bin\"))\n";
    let directory = workspace("file-io-missing-read", missing_source);
    let Some(engines) = run_engines_in_mode(directory, "file-io-missing-read", true) else {
        return;
    };
    assert!(engines.build.status.success());
    let native = engines.native.expect("native output");
    assert_eq!(engines.interpreter.status.code(), Some(2));
    assert_eq!(native.status.code(), Some(2));
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        String::from_utf8_lossy(&native.stdout)
    );
}

#[test]
fn directory_builtins_match() {
    let source = "fn main():\n\
                  \x20   make_dir(\"work\")\n\
                  \x20   make_dir(\"work/a\")\n\
                  \x20   make_dir(\"work/b\")\n\
                  \x20   write_file(\"work/a/note.txt\", \"hello\")\n\
                  \x20   print(list_dir(\"work\"))\n\
                  \x20   print(list_dir(\"work/a\"))\n\
                  \x20   print(file_exists(\"work/a/note.txt\"))\n\
                  \x20   remove_file(\"work/a/note.txt\")\n\
                  \x20   remove_dir(\"work/a\")\n\
                  \x20   remove_dir(\"work/b\")\n\
                  \x20   remove_dir(\"work\")\n\
                  \x20   print(file_exists(\"work\"))\n";
    let directory = workspace("directory-builtins", source);
    let Some(engines) = run_engines_in_mode(directory, "directory-builtins", true) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    assert_eq!(engines.interpreter.status.code(), Some(0));
    let native = engines.native.expect("native output");
    assert_eq!(native.status.code(), Some(0));
    let expected = "[\"a\", \"b\"]\n[\"note.txt\"]\ntrue\nfalse\n";
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        expected
    );
    assert_eq!(String::from_utf8_lossy(&native.stdout), expected);
}

#[test]
fn directory_errors_match() {
    for (label, setup, source) in [
        (
            "directory-list-missing",
            None,
            "fn main():\n    print(list_dir(\"missing\"))\n",
        ),
        (
            "directory-make-existing",
            None,
            "fn main():\n    make_dir(\".\")\n",
        ),
        (
            "directory-remove-file-dir",
            Some(("sub", true)),
            "fn main():\n    remove_file(\"sub\")\n",
        ),
        (
            "directory-remove-nonempty",
            Some(("nonempty/child.txt", false)),
            "fn main():\n    remove_dir(\"nonempty\")\n",
        ),
        (
            "directory-list-file",
            Some(("plain.txt", false)),
            "fn main():\n    print(list_dir(\"plain.txt\"))\n",
        ),
    ] {
        let directory = workspace(label, source);
        if let Some((path, is_dir)) = setup {
            let path = directory.join(path);
            if is_dir {
                fs::create_dir_all(&path).expect("create setup directory");
            } else {
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent).expect("create setup parent");
                }
                fs::write(&path, "x").expect("write setup file");
            }
        }
        let Some(engines) = run_engines_in_mode(directory, label, true) else {
            return;
        };
        assert!(
            engines.build.status.success(),
            "{label} build failed: {}",
            String::from_utf8_lossy(&engines.build.stderr)
        );
        let native = engines.native.expect("native output");
        assert_eq!(
            engines.interpreter.status.code(),
            Some(2),
            "{label} interpreter stderr: {}",
            String::from_utf8_lossy(&engines.interpreter.stderr)
        );
        assert_eq!(
            native.status.code(),
            Some(2),
            "{label} native stderr: {}",
            String::from_utf8_lossy(&native.stderr)
        );
        assert!(
            String::from_utf8_lossy(&engines.interpreter.stderr).contains("error[R0015]"),
            "{label} interpreter stderr: {}",
            String::from_utf8_lossy(&engines.interpreter.stderr)
        );
        assert!(
            String::from_utf8_lossy(&native.stderr).contains("error[R0015]"),
            "{label} native stderr: {}",
            String::from_utf8_lossy(&native.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&engines.interpreter.stdout),
            String::from_utf8_lossy(&native.stdout),
            "{label}"
        );
    }
}

#[cfg(unix)]
#[test]
fn directory_listing_rejects_non_utf8_names_in_both_engines() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let source = "fn main():\n    print(list_dir(\".\"))\n";
    let directory = workspace("directory-invalid-name", source);
    fs::create_dir(directory.join(OsStr::from_bytes(b"bad-\xff"))).expect("create invalid name");
    let Some(engines) = run_engines_in_mode(directory, "directory-invalid-name", true) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(engines.interpreter.status.code(), Some(2));
    assert_eq!(native.status.code(), Some(2));
    for stderr in [&engines.interpreter.stderr, &native.stderr] {
        let stderr = String::from_utf8_lossy(stderr);
        assert!(stderr.contains("error[R0015]"), "{stderr}");
        assert!(stderr.contains("not valid UTF-8"), "{stderr}");
    }
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        String::from_utf8_lossy(&native.stdout)
    );
}

#[test]
fn recursive_directory_builtins_match() {
    let source = "fn main():\n\
                  \x20   make_dir_all(\"work/a/b/c\")\n\
                  \x20   make_dir_all(\"work/a/b\")\n\
                  \x20   make_dir_all(\"\")\n\
                  \x20   write_file(\"work/a/b/c/note.txt\", \"hello\")\n\
                  \x20   print(list_dir(\"work/a/b/c\"))\n\
                  \x20   print(list_dir(\"work/a/b\"))\n\
                  \x20   remove_dir_all(\"work/a/b/\")\n\
                  \x20   print(file_exists(\"work/a/b\"))\n\
                  \x20   remove_dir_all(\"work\")\n\
                  \x20   print(file_exists(\"work\"))\n";
    let directory = workspace("recursive-directory-builtins", source);
    let Some(engines) = run_engines_in_mode(directory, "recursive-directory-builtins", true) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(engines.interpreter.status.code(), Some(0));
    assert_eq!(native.status.code(), Some(0));
    let expected = "[\"note.txt\"]\n[\"c\"]\nfalse\nfalse\n";
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        expected
    );
    assert_eq!(String::from_utf8_lossy(&native.stdout), expected);
}

#[test]
fn recursive_directory_errors_match() {
    for (label, setup, source) in [
        (
            "recursive-make-through-file",
            Some(("plain.txt", false)),
            "fn main():\n    make_dir_all(\"plain.txt/sub\")\n",
        ),
        (
            "recursive-make-final-file",
            Some(("plain.txt", false)),
            "fn main():\n    make_dir_all(\"plain.txt\")\n",
        ),
        (
            "recursive-remove-file",
            Some(("plain.txt", false)),
            "fn main():\n    remove_dir_all(\"plain.txt\")\n",
        ),
        (
            "recursive-remove-missing",
            None,
            "fn main():\n    remove_dir_all(\"missing\")\n",
        ),
        (
            "recursive-remove-empty",
            None,
            "fn main():\n    remove_dir_all(\"\")\n",
        ),
    ] {
        let directory = workspace(label, source);
        if let Some((path, is_dir)) = setup {
            let path = directory.join(path);
            if is_dir {
                fs::create_dir_all(&path).expect("create setup directory");
            } else {
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent).expect("create setup parent");
                }
                fs::write(&path, "x").expect("write setup file");
            }
        }
        let Some(engines) = run_engines_in_mode(directory, label, true) else {
            return;
        };
        assert!(
            engines.build.status.success(),
            "{label} build failed: {}",
            String::from_utf8_lossy(&engines.build.stderr)
        );
        let native = engines.native.expect("native output");
        assert_eq!(
            engines.interpreter.status.code(),
            Some(2),
            "{label} interpreter stderr: {}",
            String::from_utf8_lossy(&engines.interpreter.stderr)
        );
        assert_eq!(
            native.status.code(),
            Some(2),
            "{label} native stderr: {}",
            String::from_utf8_lossy(&native.stderr)
        );
        assert!(
            String::from_utf8_lossy(&engines.interpreter.stderr).contains("error[R0015]"),
            "{label} interpreter stderr: {}",
            String::from_utf8_lossy(&engines.interpreter.stderr)
        );
        assert!(
            String::from_utf8_lossy(&native.stderr).contains("error[R0015]"),
            "{label} native stderr: {}",
            String::from_utf8_lossy(&native.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&engines.interpreter.stdout),
            String::from_utf8_lossy(&native.stdout),
            "{label}"
        );
    }
}

#[test]
fn recursive_directory_any_paths_are_rejected_with_e0401() {
    for (label, source) in [
        (
            "recursive-make-any",
            "fn run(path: Any):\n\
             \x20   make_dir_all(path)\n\n\
             fn main():\n\
             \x20   run(\"made\")\n",
        ),
        (
            "recursive-remove-any",
            "fn run(path: Any):\n\
             \x20   remove_dir_all(path)\n\n\
             fn main():\n\
             \x20   make_dir_all(\"made\")\n\
             \x20   run(\"made\")\n",
        ),
    ] {
        let directory = workspace(label, source);
        let Some(engines) = run_engines_in_mode(directory, label, true) else {
            return;
        };
        assert_eq!(engines.interpreter.status.code(), Some(0));
        assert_eq!(engines.build.status.code(), Some(1));
        let stderr = String::from_utf8_lossy(&engines.build.stderr);
        assert!(stderr.contains("error[E0401]"), "{stderr}");
        assert!(stderr.contains("Any"), "{stderr}");
    }
}

#[cfg(unix)]
#[test]
fn recursive_directory_removal_does_not_follow_symlinks() {
    use std::os::unix::fs::symlink;

    fn setup(label: &str) -> PathBuf {
        let directory = workspace(
            label,
            "fn main():\n\
             \x20   make_dir_all(\"make-link\")\n\
             \x20   remove_dir_all(\"tree\")\n\
             \x20   print(file_exists(\"tree\"))\n\
             \x20   print(file_exists(\"target/inner/data.txt\"))\n\
             \x20   remove_dir_all(\"root-link/\")\n\
             \x20   print(file_exists(\"root-link\"))\n\
             \x20   print(file_exists(\"target/inner/data.txt\"))\n",
        );
        let target = directory.join("target");
        fs::create_dir_all(target.join("inner")).expect("create symlink target");
        fs::write(target.join("inner/data.txt"), "keep").expect("write target data");
        fs::create_dir_all(directory.join("tree/sub")).expect("create tree");
        symlink(&target, directory.join("tree/sub/link")).expect("create inner symlink");
        symlink(&target, directory.join("root-link")).expect("create root symlink");
        symlink(&target, directory.join("make-link")).expect("create make symlink");
        directory
    }

    if !compiler_available() {
        eprintln!("skipping native test `recursive-directory-symlinks`: no C compiler");
        return;
    }

    let interpreter_directory = setup("recursive-symlinks-interpreter");
    let interpreter = vantyx_command()
        .arg("run")
        .arg(interpreter_directory.join("main.vtx"))
        .current_dir(&interpreter_directory)
        .output()
        .expect("run interpreter");

    let native_directory = setup("recursive-symlinks-native");
    let executable = native_directory.join("program");
    let build = vantyx_command()
        .arg("build")
        .arg(native_directory.join("main.vtx"))
        .arg("-o")
        .arg(&executable)
        .output()
        .expect("run native build");
    assert!(
        build.status.success(),
        "native build failed:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let native = Command::new(&executable)
        .current_dir(&native_directory)
        .output()
        .expect("run native executable");

    let expected = "false\ntrue\nfalse\ntrue\n";
    assert_eq!(interpreter.status.code(), Some(0));
    assert_eq!(native.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&interpreter.stdout), expected);
    assert_eq!(String::from_utf8_lossy(&native.stdout), expected);
    for directory in [&interpreter_directory, &native_directory] {
        assert!(!directory.join("tree").exists());
        assert!(directory.join("root-link").symlink_metadata().is_err());
        assert_eq!(
            fs::read_to_string(directory.join("target/inner/data.txt")).expect("read target data"),
            "keep"
        );
    }
}

#[cfg(unix)]
#[test]
fn recursive_removal_refuses_destructive_roots_in_both_engines() {
    for (label, path) in [
        ("recursive-root-dot", "."),
        ("recursive-root-dot-slash", "./"),
        ("recursive-root-dot-dot", ".."),
        ("recursive-root-tree-dot", "tree/."),
        ("recursive-root-tree-dot-dot", "tree/.."),
        ("recursive-root-filesystem", "/"),
        ("recursive-root-filesystem-double", "//"),
    ] {
        let source = format!("fn main():\n    remove_dir_all(\"{path}\")\n");
        let directory = workspace(label, &source);
        fs::write(directory.join("sentinel.txt"), "keep").expect("write sentinel");
        fs::create_dir_all(directory.join("tree/inner")).expect("create tree");
        fs::write(directory.join("tree/inner/data.txt"), "keep").expect("write tree data");

        let Some(engines) = run_engines_in_mode(directory.clone(), label, true) else {
            return;
        };
        assert!(
            engines.build.status.success(),
            "{label}: build failed: {}",
            String::from_utf8_lossy(&engines.build.stderr)
        );
        let native = engines
            .native
            .expect("native output after successful build");
        assert_eq!(engines.interpreter.status.code(), Some(2), "{label}");
        assert_eq!(native.status.code(), Some(2), "{label}");
        for (engine, stderr) in [
            ("interpreter", &engines.interpreter.stderr),
            ("native", &native.stderr),
        ] {
            let stderr = String::from_utf8_lossy(stderr);
            assert!(
                stderr.contains("error[R0015]"),
                "{label}/{engine}: {stderr}"
            );
            assert!(
                stderr.contains("refusing to remove"),
                "{label}/{engine}: {stderr}"
            );
        }
        assert!(
            directory.join("sentinel.txt").exists(),
            "{label}: sentinel was deleted"
        );
        assert!(
            directory.join("tree/inner/data.txt").exists(),
            "{label}: tree was deleted"
        );
        assert!(
            directory.join("main.vtx").exists(),
            "{label}: source was deleted"
        );
        assert!(
            engines.executable.exists(),
            "{label}: native executable was deleted"
        );
    }
}

#[cfg(unix)]
#[test]
fn recursive_removal_allows_a_leading_dot_prefix_in_both_engines() {
    let source = "fn main():\n\
                  \x20   make_dir_all(\"tree/inner\")\n\
                  \x20   write_file(\"tree/inner/data.txt\", \"keep\")\n\
                  \x20   remove_dir_all(\"./tree\")\n\
                  \x20   print(file_exists(\"tree\"))\n\
                  \x20   print(file_exists(\"main.vtx\"))\n";
    let directory = workspace("recursive-root-leading-dot", source);

    let Some(engines) = run_engines_in_mode(directory.clone(), "recursive-root-leading-dot", true)
    else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines
        .native
        .expect("native output after successful build");
    assert_eq!(engines.interpreter.status.code(), Some(0));
    assert_eq!(native.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        "false\ntrue\n"
    );
    assert_eq!(String::from_utf8_lossy(&native.stdout), "false\ntrue\n");
    assert!(!directory.join("tree").exists());
    assert!(directory.join("main.vtx").exists());
}

#[test]
fn file_metadata_builtins_match() {
    let source = "fn main():\n\
                  \x20   write_file(\"data.txt\", \"hello\")\n\
                  \x20   make_dir(\"folder\")\n\
                  \x20   print(file_size(\"data.txt\"))\n\
                  \x20   print(is_file(\"data.txt\"))\n\
                  \x20   print(is_file(\"folder\"))\n\
                  \x20   print(is_dir(\"folder\"))\n\
                  \x20   print(is_dir(\"data.txt\"))\n\
                  \x20   print(is_symlink(\"data.txt\"))\n\
                  \x20   print(is_file(\"missing\"))\n\
                  \x20   print(is_dir(\"missing\"))\n\
                  \x20   print(is_symlink(\"missing\"))\n\
                  \x20   remove_file(\"data.txt\")\n\
                  \x20   remove_dir(\"folder\")\n";
    let directory = workspace("file-metadata-builtins", source);
    let Some(engines) = run_engines_in_mode(directory, "file-metadata-builtins", true) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(engines.interpreter.status.code(), Some(0));
    assert_eq!(native.status.code(), Some(0));
    let expected = "5\ntrue\nfalse\ntrue\nfalse\nfalse\nfalse\nfalse\nfalse\n";
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        expected
    );
    assert_eq!(String::from_utf8_lossy(&native.stdout), expected);
}

#[test]
fn file_metadata_errors_match() {
    for (label, setup, source) in [
        (
            "metadata-error-directory",
            true,
            "fn main():\n    print(file_size(\"folder\"))\n",
        ),
        (
            "metadata-error-missing",
            false,
            "fn main():\n    print(file_size(\"missing\"))\n",
        ),
        (
            "metadata-error-empty",
            false,
            "fn main():\n    print(file_size(\"\"))\n",
        ),
    ] {
        let directory = workspace(label, source);
        if setup {
            fs::create_dir(directory.join("folder")).expect("create folder");
        }
        let Some(engines) = run_engines_in_mode(directory, label, true) else {
            return;
        };
        assert!(
            engines.build.status.success(),
            "{label} build failed: {}",
            String::from_utf8_lossy(&engines.build.stderr)
        );
        let native = engines.native.expect("native output");
        assert_eq!(
            engines.interpreter.status.code(),
            Some(2),
            "{label} interpreter stderr: {}",
            String::from_utf8_lossy(&engines.interpreter.stderr)
        );
        assert_eq!(
            native.status.code(),
            Some(2),
            "{label} native stderr: {}",
            String::from_utf8_lossy(&native.stderr)
        );
        for stderr in [&engines.interpreter.stderr, &native.stderr] {
            assert!(
                String::from_utf8_lossy(stderr).contains("error[R0015]"),
                "{label}: {}",
                String::from_utf8_lossy(stderr)
            );
        }
    }
}

#[test]
fn file_metadata_any_paths_are_rejected_with_e0401() {
    for (label, builtin) in [
        ("metadata-any-file-size", "file_size"),
        ("metadata-any-is-file", "is_file"),
        ("metadata-any-is-dir", "is_dir"),
        ("metadata-any-is-symlink", "is_symlink"),
    ] {
        let source = format!(
            "fn run(path: Any):\n\
             \x20   print({builtin}(path))\n\n\
             fn main():\n\
             \x20   run(\"data.txt\")\n"
        );
        let directory = workspace(label, &source);
        fs::write(directory.join("data.txt"), "x").expect("write metadata input");
        let Some(engines) = run_engines_in_mode(directory, label, true) else {
            return;
        };
        assert_eq!(engines.interpreter.status.code(), Some(0));
        assert_eq!(engines.build.status.code(), Some(1));
        let stderr = String::from_utf8_lossy(&engines.build.stderr);
        assert!(stderr.contains("error[E0401]"), "{stderr}");
        assert!(stderr.contains("Any"), "{stderr}");
    }
}

#[cfg(unix)]
#[test]
fn file_metadata_symlink_rules_match() {
    use std::os::unix::fs::symlink;

    fn setup(label: &str) -> PathBuf {
        let directory = workspace(
            label,
            "fn main():\n\
             \x20   print(file_size(\"link.txt\"))\n\
             \x20   print(is_file(\"link.txt\"))\n\
             \x20   print(is_symlink(\"link.txt\"))\n\
             \x20   print(is_dir(\"link-dir\"))\n\
             \x20   print(is_symlink(\"link-dir\"))\n\
             \x20   print(is_file(\"dangling\"))\n\
             \x20   print(is_dir(\"dangling\"))\n\
             \x20   print(is_symlink(\"dangling\"))\n",
        );
        fs::write(directory.join("target.txt"), "hello").expect("write target");
        fs::create_dir(directory.join("target-dir")).expect("create target dir");
        symlink("target.txt", directory.join("link.txt")).expect("create file link");
        symlink("target-dir", directory.join("link-dir")).expect("create dir link");
        symlink("absent", directory.join("dangling")).expect("create dangling link");
        directory
    }

    if !compiler_available() {
        eprintln!("skipping native test `file-metadata-symlinks`: no C compiler");
        return;
    }

    let interpreter_directory = setup("metadata-symlinks-interpreter");
    let interpreter = vantyx_command()
        .arg("run")
        .arg(interpreter_directory.join("main.vtx"))
        .current_dir(&interpreter_directory)
        .output()
        .expect("run interpreter");

    let native_directory = setup("metadata-symlinks-native");
    let executable = native_directory.join("program");
    let build = vantyx_command()
        .arg("build")
        .arg(native_directory.join("main.vtx"))
        .arg("-o")
        .arg(&executable)
        .output()
        .expect("run native build");
    assert!(
        build.status.success(),
        "native build failed:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let native = Command::new(&executable)
        .current_dir(&native_directory)
        .output()
        .expect("run native executable");

    let expected = "5\ntrue\ntrue\ntrue\ntrue\nfalse\nfalse\ntrue\n";
    assert_eq!(interpreter.status.code(), Some(0));
    assert_eq!(native.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&interpreter.stdout), expected);
    assert_eq!(String::from_utf8_lossy(&native.stdout), expected);
}

#[test]
fn text_builtins_match() {
    let source = "fn main():\n\
                  \x20   print(split(\"a,b,,c,\", \",\"))\n\
                  \x20   print(split(\"aéb\", \"\"))\n\
                  \x20   print(join([\"a\", \"b\", \"c\"], \"-\"))\n\
                  \x20   let empty: List[Str] = []\n\
                  \x20   print(join(empty, \",\"))\n\
                  \x20   print(trim(\" \\t\\n\u{a0}héllo\u{3000} \"))\n\
                  \x20   print(len(trim(\"\u{200b}x\u{200b}\")))\n\
                  \x20   print(len(trim(\"\u{1c}z\u{1f}\")))\n\
                  \x20   print(trim_start(\" \\t\u{a0}héllo\u{3000} \"))\n\
                  \x20   print(len(trim_end(\" \\t\u{a0}héllo\u{3000} \")))\n\
                  \x20   print(trim_start(\"  abc  \"))\n\
                  \x20   print(trim_end(\"  abc  \"))\n\
                  \x20   print(len(trim_start(\"\u{200b}x \")))\n\
                  \x20   print(len(trim_end(\" \u{200b}x\")))\n\
                  \x20   print(len(trim_start(\" \\t\u{a0}\")))\n\
                  \x20   print(len(trim_end(\" \\t\u{a0}\")))\n\
                  \x20   print(len(trim_start(\"\")))\n\
                  \x20   print(len(trim_end(\"\")))\n\
                  \x20   print(starts_with(\"hello\", \"he\"))\n\
                  \x20   print(starts_with(\"hello\", \"lo\"))\n\
                  \x20   print(ends_with(\"hello\", \"lo\"))\n\
                  \x20   print(ends_with(\"hello\", \"he\"))\n\
                  \x20   print(replace(\"one two two\", \"two\", \"2\"))\n\
                  \x20   print(replace(\"aaa\", \"aa\", \"b\"))\n\
                  \x20   print(replace(\"abc\", \"x\", \"\"))\n\
                  \x20   print(split(\"\", \"\"))\n\
                  \x20   print(split(\"\", \",\"))\n\
                  \x20   print(starts_with(\"\", \"\"))\n\
                  \x20   print(ends_with(\"\", \"\"))\n";
    let directory = workspace("text-builtins", source);
    let Some(engines) = run_engines_in_mode(directory, "text-builtins", true) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(engines.interpreter.status.code(), Some(0));
    assert_eq!(native.status.code(), Some(0));
    let expected = "[\"a\", \"b\", \"\", \"c\", \"\"]\n\
                    [\"a\", \"é\", \"b\"]\n\
                    a-b-c\n\
                    \n\
                    héllo\n\
                    3\n\
                    3\n\
                    héllo\u{3000} \n\
                    8\n\
                    abc  \n\
                    \x20\x20abc\n\
                    3\n\
                    3\n\
                    0\n\
                    0\n\
                    0\n\
                    0\n\
                    true\n\
                    false\n\
                    true\n\
                    false\n\
                    one 2 2\n\
                    ba\n\
                    abc\n\
                    []\n\
                    [\"\"]\n\
                    true\n\
                    true\n";
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        expected
    );
    assert_eq!(String::from_utf8_lossy(&native.stdout), expected);
}

#[test]
fn trim_start_and_trim_end_boundaries_match() {
    let source = "fn main():\n\
                  \x20   print(len(trim_start(\" \\t\u{a0}\")))\n\
                  \x20   print(len(trim_end(\" \\t\u{a0}\")))\n\
                  \x20   print(len(trim_start(\"\")))\n\
                  \x20   print(len(trim_end(\"\")))\n\
                  \x20   print(len(trim_start(\"\u{200b} x \")))\n\
                  \x20   print(len(trim_end(\" x \u{200b}\")))\n\
                  \x20   print(len(trim_start(\" \u{200b}x\")))\n\
                  \x20   print(len(trim_end(\"x\u{200b} \")))\n\
                  \x20   print(trim_start(\"  abc  \"))\n\
                  \x20   print(trim_end(\"  abc  \"))\n";
    let directory = workspace("trim-boundaries", source);
    let Some(engines) = run_engines_in_mode(directory, "trim-boundaries", true) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(engines.interpreter.status.code(), Some(0));
    assert_eq!(native.status.code(), Some(0));
    let expected = "0\n0\n0\n0\n4\n4\n2\n2\nabc  \n\x20\x20abc\n";
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        expected
    );
    assert_eq!(String::from_utf8_lossy(&native.stdout), expected);
}

#[test]
fn text_repeat_boundaries_match() {
    let source = "fn main():\n\
                  \x20   print(repeat(\"ab\", 3))\n\
                  \x20   print(repeat(\"é\", 2))\n\
                  \x20   print(len(repeat(\"é\", 2)))\n\
                  \x20   print(len(repeat(\"ab\", 0)))\n\
                  \x20   print(len(repeat(\"ab\", -5)))\n\
                  \x20   print(len(repeat(\"\", 100)))\n\
                  \x20   print(repeat(\"a\", 1))\n\
                  \x20   print(len(repeat(\"a\", 1)))\n";
    let directory = workspace("text-repeat", source);
    let Some(engines) = run_engines_in_mode(directory, "text-repeat", true) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(engines.interpreter.status.code(), Some(0));
    assert_eq!(native.status.code(), Some(0));
    let expected = "ababab\néé\n2\n0\n0\n0\na\n1\n";
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        expected
    );
    assert_eq!(String::from_utf8_lossy(&native.stdout), expected);
}

#[test]
fn text_repeat_overflow_matches() {
    let source = "fn main():\n    print(repeat(\"abc\", 9223372036854775807))\n";
    let directory = workspace("text-repeat-overflow", source);
    let Some(engines) = run_engines_in_mode(directory, "text-repeat-overflow", true) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(engines.interpreter.status.code(), Some(2));
    assert_eq!(native.status.code(), Some(2));
    for stderr in [&engines.interpreter.stderr, &native.stderr] {
        let stderr = String::from_utf8_lossy(stderr);
        assert!(stderr.contains("error[R0016]"), "{stderr}");
        assert!(stderr.contains("`repeat` result is too large"), "{stderr}");
    }
    assert!(engines.interpreter.stdout.is_empty());
    assert!(native.stdout.is_empty());
}

#[test]
fn text_ord_chr_match() {
    assert_same(
        "text-ord-chr",
        "fn mark(text: Str) -> Str:\n\
         \x20   print(\"mark\")\n\
         \x20   return text\n\
         \n\
         fn main():\n\
         \x20   print(ord(\"A\"))\n\
         \x20   print(ord(\"é\"))\n\
         \x20   print(ord(\"€\"))\n\
         \x20   print(ord(\"😀\"))\n\
         \x20   print(chr(65))\n\
         \x20   print(chr(233))\n\
         \x20   print(chr(8364))\n\
         \x20   print(chr(128512))\n\
         \x20   print(chr(ord(\"é\")))\n\
         \x20   print(len(chr(128512)))\n\
         \x20   print(ord(mark(\"z\")))\n",
    );
}

#[test]
fn text_ord_chr_domain_errors_match() {
    for (name, source, message) in [
        (
            "text-ord-empty",
            "fn main():\n    print(ord(\"\"))\n",
            "`ord` requires exactly one Unicode scalar value, found 0",
        ),
        (
            "text-ord-multiple",
            "fn main():\n    print(ord(\"éé\"))\n",
            "`ord` requires exactly one Unicode scalar value, found 2",
        ),
        (
            "text-chr-negative",
            "fn main():\n    print(chr(-1))\n",
            "`chr` requires a non-NUL Unicode scalar value, found -1",
        ),
        (
            "text-chr-nul",
            "fn main():\n    print(chr(0))\n",
            "`chr` requires a non-NUL Unicode scalar value, found 0",
        ),
        (
            "text-chr-surrogate",
            "fn main():\n    print(chr(55296))\n",
            "`chr` requires a non-NUL Unicode scalar value, found 55296",
        ),
        (
            "text-chr-too-large",
            "fn main():\n    print(chr(1114112))\n",
            "`chr` requires a non-NUL Unicode scalar value, found 1114112",
        ),
    ] {
        let Some(engines) = run_engines(name, source) else {
            return;
        };
        assert!(
            engines.build.status.success(),
            "{name}: build failed: {}",
            String::from_utf8_lossy(&engines.build.stderr)
        );
        let native = engines.native.expect("native output");
        assert_eq!(engines.interpreter.status.code(), Some(2), "{name}");
        assert_eq!(native.status.code(), Some(2), "{name}");
        assert_eq!(
            first_error_line(&engines.interpreter),
            first_error_line(&native),
            "{name}"
        );
        for stderr in [&engines.interpreter.stderr, &native.stderr] {
            let stderr = String::from_utf8_lossy(stderr);
            assert!(stderr.contains("error[R0016]"), "{name}: {stderr}");
            assert!(stderr.contains(message), "{name}: {stderr}");
        }
    }
}

#[test]
fn any_ord_chr_arguments_are_rejected_with_e0401() {
    for (name, source) in [
        (
            "ord-any-unsupported",
            "fn main():\n\
             \x20   let text: Any = \"a\"\n\
             \x20   print(ord(text))\n",
        ),
        (
            "chr-any-unsupported",
            "fn main():\n\
             \x20   let code: Any = 65\n\
             \x20   print(chr(code))\n",
        ),
    ] {
        let Some(engines) = run_engines(name, source) else {
            return;
        };
        assert_eq!(engines.build.status.code(), Some(1), "{name}");
        let stderr = String::from_utf8_lossy(&engines.build.stderr);
        assert!(stderr.contains("error[E0401]"), "{name}: {stderr}");
        assert!(stderr.contains("Any"), "{name}: {stderr}");
    }
}

#[test]
fn dynamic_repeat_is_rejected_with_e0401() {
    let Some(engines) = run_engines(
        "repeat-any-unsupported",
        "fn main():\n    let text: Any = \"ab\"\n    print(repeat(text, 2))\n",
    ) else {
        return;
    };
    assert_eq!(engines.build.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&engines.build.stderr);
    assert!(stderr.contains("error[E0401]"), "{stderr}");
    assert!(stderr.contains("Any"), "{stderr}");
}

#[test]
fn text_lines_boundaries_match() {
    let source = "fn main():\n\
                  \x20   print(lines(\"\"))\n\
                  \x20   print(lines(\"\\n\"))\n\
                  \x20   print(lines(\"a\\n\"))\n\
                  \x20   print(lines(\"a\\n\\n\"))\n\
                  \x20   print(lines(\"a\\r\\nb\"))\n\
                  \x20   print(lines(\"a\\r\"))\n\
                  \x20   print(lines(\"\\r\\n\"))\n\
                  \x20   print(lines(\"\\r\"))\n\
                  \x20   print(lines(\"a\\n\\r\\nb\"))\n\
                  \x20   print(lines(\"a\\r\\nb\\r\\n\"))\n\
                  \x20   print(lines(\"a\\n\\r\"))\n\
                  \x20   print(lines(\"héllo\\n世界\"))\n";
    let directory = workspace("text-lines", source);
    let Some(engines) = run_engines_in_mode(directory, "text-lines", true) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(engines.interpreter.status.code(), Some(0));
    assert_eq!(native.status.code(), Some(0));
    let expected = "[]\n\
                    [\"\"]\n\
                    [\"a\"]\n\
                    [\"a\", \"\"]\n\
                    [\"a\", \"b\"]\n\
                    [\"a\\r\"]\n\
                    [\"\"]\n\
                    [\"\\r\"]\n\
                    [\"a\", \"\", \"b\"]\n\
                    [\"a\", \"b\"]\n\
                    [\"a\", \"\\r\"]\n\
                    [\"héllo\", \"世界\"]\n";
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        expected
    );
    assert_eq!(String::from_utf8_lossy(&native.stdout), expected);
}

#[test]
fn dynamic_lines_is_rejected_with_e0401() {
    let Some(engines) = run_engines(
        "lines-any-unsupported",
        "fn main():\n    let text: Any = \"a\\nb\"\n    print(lines(text))\n",
    ) else {
        return;
    };
    assert_eq!(engines.build.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&engines.build.stderr);
    assert!(stderr.contains("error[E0401]"), "{stderr}");
    assert!(stderr.contains("Any"), "{stderr}");
}

#[test]
fn text_index_of_boundaries_match() {
    let source = "fn main():\n\
                  \x20   print(index_of(\"banana\", \"na\"))\n\
                  \x20   print(index_of(\"banana\", \"x\"))\n\
                  \x20   print(index_of(\"\", \"\"))\n\
                  \x20   print(index_of(\"abc\", \"\"))\n\
                  \x20   print(index_of(\"\", \"a\"))\n\
                  \x20   print(index_of(\"héllo\", \"llo\"))\n\
                  \x20   print(index_of(\"héllo\", \"é\"))\n\
                  \x20   print(index_of(\"世界x\", \"x\"))\n\
                  \x20   print(index_of(\"aaa\", \"aa\"))\n\
                  \x20   print(index_of(\"abc\", \"abcd\"))\n\
                  \x20   print(index_of(\"abc\", \"c\"))\n\
                  \x20   print(index_of(\"a\\nb\", \"b\"))\n";
    let directory = workspace("text-index-of", source);
    let Some(engines) = run_engines_in_mode(directory, "text-index-of", true) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(engines.interpreter.status.code(), Some(0));
    assert_eq!(native.status.code(), Some(0));
    let expected = "2\n-1\n0\n0\n-1\n2\n1\n2\n0\n-1\n2\n2\n";
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        expected
    );
    assert_eq!(String::from_utf8_lossy(&native.stdout), expected);
}

#[test]
fn dynamic_index_of_is_rejected_with_e0401() {
    let Some(engines) = run_engines(
        "index-of-any-unsupported",
        "fn main():\n    let text: Any = \"abc\"\n    print(index_of(text, \"b\"))\n",
    ) else {
        return;
    };
    assert_eq!(engines.build.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&engines.build.stderr);
    assert!(stderr.contains("error[E0401]"), "{stderr}");
    assert!(stderr.contains("Any"), "{stderr}");
}

#[test]
fn text_replace_empty_pattern_matches() {
    let source = "fn main():\n    print(replace(\"abc\", \"\", \"x\"))\n";
    let directory = workspace("text-empty-pattern", source);
    let Some(engines) = run_engines_in_mode(directory, "text-empty-pattern", true) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(engines.interpreter.status.code(), Some(2));
    assert_eq!(native.status.code(), Some(2));
    for stderr in [&engines.interpreter.stderr, &native.stderr] {
        let stderr = String::from_utf8_lossy(stderr);
        assert!(stderr.contains("error[R0016]"), "{stderr}");
        assert!(stderr.contains("non-empty pattern"), "{stderr}");
    }
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        String::from_utf8_lossy(&native.stdout)
    );
}

#[test]
fn text_builtins_evaluate_arguments_left_to_right() {
    let source = "fn note(label: Str) -> Str:\n\
                  \x20   print(label)\n\
                  \x20   return label\n\
                  \n\
                  fn number(label: Int) -> Int:\n\
                  \x20   print(label)\n\
                  \x20   return label\n\
                  \n\
                  fn main():\n\
                  \x20   print(split(note(\"a-b\"), note(\"-\")))\n\
                  \x20   print(join([note(\"x\"), note(\"y\")], note(\":\")))\n\
                  \x20   print(replace(note(\"a-b\"), note(\"a\"), note(\"c\")))\n\
                  \x20   print(contains(note(\"banana\"), note(\"ana\")))\n\
                  \x20   print(starts_with(note(\"hello\"), note(\"he\")))\n\
                  \x20   print(ends_with(note(\"hello\"), note(\"lo\")))\n\
                  \x20   print(repeat(note(\"xy\"), number(2)))\n";
    let directory = workspace("text-argument-order", source);
    let Some(engines) = run_engines_in_mode(directory, "text-argument-order", true) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(engines.interpreter.status.code(), Some(0));
    assert_eq!(native.status.code(), Some(0));
    let expected = "a-b\n-\n[\"a\", \"b\"]\nx\ny\n:\nx:y\na-b\na\nc\nc-b\nbanana\nana\ntrue\nhello\nhe\ntrue\nhello\nlo\ntrue\nxy\n2\nxyxy\n";
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        expected
    );
    assert_eq!(String::from_utf8_lossy(&native.stdout), expected);
}

fn gcc_available() -> bool {
    Command::new("gcc")
        .arg("--version")
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

#[test]
fn string_contains_argument_order_is_compiler_independent() {
    if !compiler_available() || !gcc_available() {
        eprintln!(
            "skipping native test `string_contains_argument_order_is_compiler_independent`: clang and gcc are required"
        );
        return;
    }
    let source = "fn note(label: Str) -> Str:\n\
                  \x20   print(label)\n\
                  \x20   return label\n\
                  \n\
                  fn main():\n\
                  \x20   print(contains(note(\"banana\"), note(\"ana\")))\n\
                  \x20   print(contains(note(\"banana\"), note(\"zzz\")))\n";
    let directory = workspace("contains-order-compilers", source);
    let source_path = directory.join("main.vtx");

    let interpreter = vantyx_command()
        .arg("run")
        .arg(&source_path)
        .output()
        .expect("run interpreter");
    assert_eq!(interpreter.status.code(), Some(0));
    let expected = "banana\nana\ntrue\nbanana\nzzz\nfalse\n";
    assert_eq!(
        String::from_utf8_lossy(&interpreter.stdout),
        expected,
        "interpreter output"
    );

    for compiler in ["clang", "gcc"] {
        let executable = directory.join(format!("program-{compiler}"));
        let build = vantyx_command()
            .arg("build")
            .arg(&source_path)
            .arg("-o")
            .arg(&executable)
            .env("VANTYX_CC", compiler)
            .output()
            .expect("run native build");
        assert!(
            build.status.success(),
            "{compiler} build failed: {}",
            String::from_utf8_lossy(&build.stderr)
        );
        let native = Command::new(&executable).output().expect("run native");
        assert_eq!(
            native.status.code(),
            Some(0),
            "{compiler} program failed: {}",
            String::from_utf8_lossy(&native.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&native.stdout),
            expected,
            "{compiler} stdout differs"
        );
    }
}

#[test]
fn path_builtins_match() {
    let source = "fn main():\n\
                  \x20   print(path_join(\"a\", \"b\"))\n\
                  \x20   print(path_join(\"a/\", \"b\"))\n\
                  \x20   print(path_join(\"a\", \"/b\"))\n\
                  \x20   print(path_join(\"\", \"b\"))\n\
                  \x20   print(path_join(\"a\", \"\"))\n\
                  \x20   print(path_join(\"a//\", \"b\"))\n\
                  \x20   print(path_join(\"/\", \"a\"))\n\
                  \x20   print(path_join(\"\", \"\"))\n\
                  \x20   print(path_join(\"naïve\", \"文件.txt\"))\n\
                  \x20   print(path_parent(\"a/b/c\"))\n\
                  \x20   print(path_parent(\"a\"))\n\
                  \x20   print(path_parent(\"/a\"))\n\
                  \x20   print(path_parent(\"/\"))\n\
                  \x20   print(path_parent(\"a//b\"))\n\
                  \x20   print(path_parent(\"a/b/\"))\n\
                  \x20   print(path_parent(\"\"))\n\
                  \x20   print(path_parent(\"a/\"))\n\
                  \x20   print(path_parent(\"//\"))\n\
                  \x20   print(path_name(\"a/b/\"))\n\
                  \x20   print(path_name(\"/\"))\n\
                  \x20   print(path_name(\"\"))\n\
                  \x20   print(path_name(\"a//b//\"))\n\
                  \x20   print(path_name(\"naïve/文件.txt\"))\n\
                  \x20   print(path_stem(\"a/b.tar.gz\"))\n\
                  \x20   print(path_stem(\".bashrc\"))\n\
                  \x20   print(path_stem(\"a.\"))\n\
                  \x20   print(path_stem(\"archive\"))\n\
                  \x20   print(path_stem(\"..\"))\n\
                  \x20   print(path_stem(\".hidden.txt\"))\n\
                  \x20   print(path_stem(\"a..b\"))\n\
                  \x20   print(path_stem(\"a/b..\"))\n\
                  \x20   print(path_stem(\"a/...\"))\n\
                  \x20   print(path_stem(\"a.b.\"))\n\
                  \x20   print(path_stem(\"a.b..\"))\n\
                  \x20   print(path_extension(\"a/b.tar.gz\"))\n\
                  \x20   print(path_extension(\".bashrc\"))\n\
                  \x20   print(path_extension(\"a.\"))\n\
                  \x20   print(path_extension(\"archive\"))\n\
                  \x20   print(path_extension(\"archive.tar\"))\n\
                  \x20   print(path_extension(\".hidden.txt\"))\n\
                  \x20   print(path_extension(\"a..b\"))\n\
                  \x20   print(path_extension(\"a/b..\"))\n\
                  \x20   print(path_extension(\"a/...\"))\n\
                  \x20   print(path_extension(\"a.b.\"))\n\
                  \x20   print(path_extension(\"a.b..\"))\n\
                  \x20   print(path_is_absolute(\"/a\"))\n\
                  \x20   print(path_is_absolute(\"a\"))\n\
                  \x20   print(path_is_absolute(\"\"))\n\
                  \x20   print(path_is_absolute(\"//\"))\n\
                  \x20   print(path_is_absolute(\"./a\"))\n";
    let directory = workspace("path-builtins", source);
    let Some(engines) = run_engines_in_mode(directory, "path-builtins", false) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(engines.interpreter.status.code(), Some(0));
    assert_eq!(native.status.code(), Some(0));
    let expected = "a/b\na/b\n/b\nb\na\na//b\n/a\n\nnaïve/文件.txt\n\
                    a/b\n.\n/\n/\na\na\n.\n.\n/\nb\n\n\nb\n文件.txt\n\
                    b.tar\n.bashrc\na.\narchive\n..\n.hidden\na.\n\
                    b..\n...\na.b.\na.b..\n\
                    gz\n\n\n\ntar\ntxt\nb\n\n\n\n\n\
                    true\nfalse\nfalse\ntrue\nfalse\n";
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        expected
    );
    assert_eq!(String::from_utf8_lossy(&native.stdout), expected);
}

#[test]
fn path_trailing_dot_names_keep_the_whole_stem() {
    let source = "fn main():\n\
                  \x20   print(path_stem(\"a/b..\"))\n\
                  \x20   print(path_stem(\"a/...\"))\n\
                  \x20   print(path_stem(\"a.b.\"))\n\
                  \x20   print(path_stem(\"a.b..\"))\n\
                  \x20   print(path_stem(\"..a.\"))\n\
                  \x20   print(path_stem(\".a.\"))\n\
                  \x20   print(path_extension(\"a/b..\"))\n\
                  \x20   print(path_extension(\"a/...\"))\n\
                  \x20   print(path_extension(\"a.b.\"))\n\
                  \x20   print(path_extension(\"a.b..\"))\n\
                  \x20   print(path_extension(\"..a.\"))\n\
                  \x20   print(path_extension(\".a.\"))\n";
    let directory = workspace("path-trailing-dots", source);
    let Some(engines) = run_engines_in_mode(directory, "path-trailing-dots", false) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(engines.interpreter.status.code(), Some(0));
    assert_eq!(native.status.code(), Some(0));
    let mut expected = String::from("b..\n...\na.b.\na.b..\n..a.\n.a.\n");
    for _ in 0..6 {
        expected.push('\n');
    }
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        expected
    );
    assert_eq!(String::from_utf8_lossy(&native.stdout), expected);
}

#[test]
fn path_builtins_evaluate_arguments_left_to_right() {
    let source = "fn note(label: Str) -> Str:\n\
                  \x20   print(label)\n\
                  \x20   return label\n\
                  \n\
                  fn main():\n\
                  \x20   print(path_join(note(\"a\"), note(\"b\")))\n\
                  \x20   print(path_parent(note(\"a/b\")))\n";
    let directory = workspace("path-argument-order", source);
    let Some(engines) = run_engines_in_mode(directory, "path-argument-order", false) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(engines.interpreter.status.code(), Some(0));
    assert_eq!(native.status.code(), Some(0));
    let expected = "a\nb\na/b\na/b\na\n";
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        expected
    );
    assert_eq!(String::from_utf8_lossy(&native.stdout), expected);
}

#[test]
fn path_builtins_any_paths_are_rejected_with_e0401() {
    for (label, source) in [
        (
            "path-any-join",
            "fn join_it(base: Any, child: Any) -> Str:\n\
             \x20   return path_join(base, child)\n\n\
             fn main():\n\
             \x20   print(join_it(\"a\", \"b\"))\n",
        ),
        (
            "path-any-parent",
            "fn parent_it(path: Any) -> Str:\n\
             \x20   return path_parent(path)\n\n\
             fn main():\n\
             \x20   print(parent_it(\"a/b\"))\n",
        ),
        (
            "path-any-name",
            "fn name_it(path: Any) -> Str:\n\
             \x20   return path_name(path)\n\n\
             fn main():\n\
             \x20   print(name_it(\"a/b\"))\n",
        ),
        (
            "path-any-stem",
            "fn stem_it(path: Any) -> Str:\n\
             \x20   return path_stem(path)\n\n\
             fn main():\n\
             \x20   print(stem_it(\"a/b.txt\"))\n",
        ),
        (
            "path-any-extension",
            "fn extension_it(path: Any) -> Str:\n\
             \x20   return path_extension(path)\n\n\
             fn main():\n\
             \x20   print(extension_it(\"a/b.txt\"))\n",
        ),
        (
            "path-any-absolute",
            "fn absolute_it(path: Any) -> Bool:\n\
             \x20   return path_is_absolute(path)\n\n\
             fn main():\n\
             \x20   print(absolute_it(\"/a\"))\n",
        ),
    ] {
        let directory = workspace(label, source);
        let Some(engines) = run_engines_in_mode(directory, label, false) else {
            return;
        };
        assert_eq!(engines.interpreter.status.code(), Some(0));
        assert_eq!(engines.build.status.code(), Some(1));
        let stderr = String::from_utf8_lossy(&engines.build.stderr);
        assert!(stderr.contains("error[E0401]"), "{stderr}");
        assert!(stderr.contains("Any"), "{stderr}");
    }
}

#[test]
fn rename_and_copy_match() {
    let source = "fn main():\n\
                  \x20   write_file(\"source.txt\", \"hello\")\n\
                  \x20   rename(\"source.txt\", \"renamed.txt\")\n\
                  \x20   print(file_exists(\"source.txt\"))\n\
                  \x20   print(read_file(\"renamed.txt\"))\n\
                  \x20   copy_file(\"renamed.txt\", \"copy.txt\")\n\
                  \x20   print(read_file(\"copy.txt\"))\n\
                  \x20   write_file(\"copy.txt\", \"stale\")\n\
                  \x20   copy_file(\"renamed.txt\", \"copy.txt\")\n\
                  \x20   print(read_file(\"copy.txt\"))\n\
                  \x20   make_dir(\"folder\")\n\
                  \x20   copy_file(\"renamed.txt\", \"folder/inner.txt\")\n\
                  \x20   print(list_dir(\"folder\"))\n\
                  \x20   rename(\"folder\", \"moved\")\n\
                  \x20   print(file_exists(\"folder\"))\n\
                  \x20   print(list_dir(\"moved\"))\n\
                  \x20   remove_file(\"moved/inner.txt\")\n\
                  \x20   remove_dir(\"moved\")\n\
                  \x20   remove_file(\"renamed.txt\")\n\
                  \x20   remove_file(\"copy.txt\")\n\
                  \x20   print(file_exists(\"moved\"))\n";
    let directory = workspace("rename-copy", source);
    let Some(engines) = run_engines_in_mode(directory, "rename-copy", true) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(engines.interpreter.status.code(), Some(0));
    assert_eq!(native.status.code(), Some(0));
    let expected = "false\nhello\nhello\nhello\n[\"inner.txt\"]\nfalse\n[\"inner.txt\"]\nfalse\n";
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        expected
    );
    assert_eq!(String::from_utf8_lossy(&native.stdout), expected);
    let directory = engines
        .executable
        .parent()
        .expect("executable directory")
        .to_path_buf();
    for name in ["source.txt", "renamed.txt", "copy.txt", "moved"] {
        assert!(!directory.join(name).exists(), "{name} was not cleaned up");
    }
}

#[test]
fn copy_file_preserves_bytes_match() {
    let source = "fn main():\n\
                  \x20   copy_file(\"blob.bin\", \"blob-copy.bin\")\n\
                  \x20   print(file_exists(\"blob-copy.bin\"))\n";
    let directory = workspace("rename-copy-bytes", source);
    let bytes: Vec<u8> = vec![0, 0xff, 0xfe, 1, 2, 3, 0, 0x80, 0x7f];
    fs::write(directory.join("blob.bin"), &bytes).expect("write binary source");
    let output_directory = directory.clone();
    let Some(engines) = run_engines_in_mode(directory, "rename-copy-bytes", true) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(engines.interpreter.status.code(), Some(0));
    assert_eq!(native.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        "true\n"
    );
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        String::from_utf8_lossy(&native.stdout)
    );
    assert_eq!(
        fs::read(output_directory.join("blob-copy.bin")).expect("read copied bytes"),
        bytes
    );
}

#[test]
fn copy_file_rejects_self_copies_in_both_engines() {
    let mut targets = vec![("same", "source.txt".to_string())];
    #[cfg(unix)]
    targets.push(("symlink", "link.txt".to_string()));
    #[cfg(unix)]
    targets.push(("hardlink", "hard.txt".to_string()));

    for (label, target) in targets {
        let name = format!("copy-self-{label}");
        let source = format!("fn main():\n    copy_file(\"source.txt\", \"{target}\")\n");
        let directory = workspace(&name, &source);
        fs::write(directory.join("source.txt"), "keep me").expect("write source");
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            match label {
                "symlink" => {
                    symlink("source.txt", directory.join("link.txt")).expect("create symlink")
                }
                "hardlink" => {
                    fs::hard_link(directory.join("source.txt"), directory.join("hard.txt"))
                        .expect("create hard link")
                }
                _ => {}
            }
        }

        let Some(engines) = run_engines_in_mode(directory.clone(), &name, true) else {
            return;
        };
        assert!(
            engines.build.status.success(),
            "{label} build failed: {}",
            String::from_utf8_lossy(&engines.build.stderr)
        );
        let native = engines
            .native
            .expect("native output after successful build");
        assert_eq!(
            engines.interpreter.status.code(),
            Some(2),
            "{label} interpreter stderr: {}",
            String::from_utf8_lossy(&engines.interpreter.stderr)
        );
        assert_eq!(native.status.code(), Some(2), "{label} native exit code");
        assert!(
            String::from_utf8_lossy(&engines.interpreter.stderr)
                .contains("source and target are the same file"),
            "{label} interpreter stderr: {}",
            String::from_utf8_lossy(&engines.interpreter.stderr)
        );
        assert!(
            String::from_utf8_lossy(&native.stderr).contains("source and target are the same file"),
            "{label} native stderr: {}",
            String::from_utf8_lossy(&native.stderr)
        );
        assert_eq!(
            fs::read_to_string(directory.join("source.txt")).expect("read preserved source"),
            "keep me",
            "{label} changed the source"
        );
    }
}

#[test]
fn rename_and_copy_errors_match() {
    for (label, setup, source) in [
        (
            "rename-missing",
            None,
            "fn main():\n    rename(\"missing\", \"x\")\n",
        ),
        (
            "copy-missing",
            None,
            "fn main():\n    copy_file(\"missing\", \"x\")\n",
        ),
        (
            "copy-directory",
            Some(("dir", true)),
            "fn main():\n    copy_file(\"dir\", \"x\")\n",
        ),
        (
            "copy-missing-parent",
            Some(("file.txt", false)),
            "fn main():\n    copy_file(\"file.txt\", \"missing/x\")\n",
        ),
        (
            "rename-over-directory",
            Some(("file.txt", false)),
            "fn main():\n    make_dir(\"dir\")\n    rename(\"file.txt\", \"dir\")\n",
        ),
    ] {
        let directory = workspace(label, source);
        if let Some((path, is_dir)) = setup {
            let path = directory.join(path);
            if is_dir {
                fs::create_dir_all(&path).expect("create setup directory");
            } else {
                fs::write(&path, "x").expect("write setup file");
            }
        }
        let Some(engines) = run_engines_in_mode(directory, label, true) else {
            return;
        };
        assert!(
            engines.build.status.success(),
            "{label} build failed: {}",
            String::from_utf8_lossy(&engines.build.stderr)
        );
        let native = engines.native.expect("native output");
        assert_eq!(
            engines.interpreter.status.code(),
            Some(2),
            "{label} interpreter stderr: {}",
            String::from_utf8_lossy(&engines.interpreter.stderr)
        );
        assert_eq!(
            native.status.code(),
            Some(2),
            "{label} native stderr: {}",
            String::from_utf8_lossy(&native.stderr)
        );
        assert!(
            String::from_utf8_lossy(&engines.interpreter.stderr).contains("error[R0015]"),
            "{label} interpreter stderr: {}",
            String::from_utf8_lossy(&engines.interpreter.stderr)
        );
        assert!(
            String::from_utf8_lossy(&native.stderr).contains("error[R0015]"),
            "{label} native stderr: {}",
            String::from_utf8_lossy(&native.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&engines.interpreter.stdout),
            String::from_utf8_lossy(&native.stdout),
            "{label}"
        );
    }
}

#[test]
fn rename_and_copy_evaluate_arguments_left_to_right() {
    let source = "fn note(label: Str) -> Str:\n\
                  \x20   print(label)\n\
                  \x20   return label\n\
                  \n\
                  fn main():\n\
                  \x20   write_file(\"src.txt\", \"x\")\n\
                  \x20   rename(note(\"src.txt\"), note(\"dst.txt\"))\n\
                  \x20   copy_file(note(\"dst.txt\"), note(\"copy.txt\"))\n\
                  \x20   print(read_file(\"copy.txt\"))\n";
    let directory = workspace("rename-copy-order", source);
    let Some(engines) = run_engines_in_mode(directory, "rename-copy-order", true) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(engines.interpreter.status.code(), Some(0));
    assert_eq!(native.status.code(), Some(0));
    let expected = "src.txt\ndst.txt\ndst.txt\ncopy.txt\nx\n";
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        expected
    );
    assert_eq!(String::from_utf8_lossy(&native.stdout), expected);
}

#[test]
fn rename_and_copy_any_paths_are_rejected_with_e0401() {
    let source = "fn move_it(src: Any, dst: Any):\n\
                  \x20   rename(src, dst)\n\n\
                  fn copy_it(src: Any, dst: Any):\n\
                  \x20   copy_file(src, dst)\n\n\
                  fn main():\n\
                  \x20   write_file(\"data.txt\", \"data\")\n\
                  \x20   move_it(\"data.txt\", \"moved.txt\")\n\
                  \x20   print(read_file(\"moved.txt\"))\n\
                  \x20   copy_it(\"moved.txt\", \"copy.txt\")\n\
                  \x20   print(read_file(\"copy.txt\"))\n";
    let directory = workspace("rename-copy-any", source);
    let Some(engines) = run_engines_in_mode(directory, "rename-copy-any", true) else {
        return;
    };
    assert_eq!(engines.interpreter.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        "data\ndata\n"
    );
    assert_eq!(engines.build.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&engines.build.stderr);
    assert!(stderr.contains("error[E0401]"), "{stderr}");
    assert!(stderr.contains("Any"), "{stderr}");
}

#[cfg(unix)]
#[test]
fn glob_matches_interpreter_in_both_engines() {
    use std::os::unix::fs::symlink;

    let source = "fn main():\n\
                  \x20   print(glob(\"tree/*.txt\"))\n\
                  \x20   print(glob(\"tree/**/*.txt\"))\n\
                  \x20   print(glob(\"tree/**\"))\n\
                  \x20   print(glob(\"tree/.*\"))\n\
                  \x20   print(glob(\"tree/**/.*\"))\n\
                  \x20   print(glob(\"tree/dir/[bs]*\"))\n\
                  \x20   print(glob(\"tree/missing/*\"))\n\
                  \x20   print(glob(\"tree/dangling\"))\n\
                  \x20   print(glob(\"tree/./dir/*\"))\n\
                  \x20   print(glob(\"tree/dir/**\"))\n\
                  \x20   print(glob(\"tree/link/*\"))\n\
                  \x20   print(glob(\"tree/link/**\"))\n";
    let directory = workspace("glob-round-trip", source);
    let tree = directory.join("tree");
    fs::create_dir_all(tree.join("dir/sub/deep")).expect("create glob dirs");
    fs::create_dir_all(tree.join(".hidden")).expect("create glob hidden dir");
    fs::write(tree.join("a.txt"), "a").expect("write glob a");
    fs::write(tree.join("b.vtx"), "b").expect("write glob b");
    fs::write(tree.join("dir/b.txt"), "c").expect("write glob c");
    fs::write(tree.join("dir/.dot"), "d").expect("write glob dot");
    fs::write(tree.join("dir/sub/c.vtx"), "e").expect("write glob e");
    fs::write(tree.join("dir/sub/deep/d.txt"), "f").expect("write glob f");
    fs::write(tree.join(".hidden/h.txt"), "g").expect("write glob g");
    symlink("dir", tree.join("link")).expect("create glob link");
    symlink("missing", tree.join("dangling")).expect("create glob dangling link");
    let Some(engines) = run_engines_in_mode(directory, "glob-round-trip", true) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(
        engines.interpreter.status.code(),
        Some(0),
        "interpreter stderr: {}",
        String::from_utf8_lossy(&engines.interpreter.stderr)
    );
    assert_eq!(native.status.code(), Some(0));
    let expected = "[\"tree/a.txt\"]\n\
                    [\"tree/a.txt\", \"tree/dir/b.txt\", \"tree/dir/sub/deep/d.txt\"]\n\
                    [\"tree/a.txt\", \"tree/b.vtx\", \"tree/dangling\", \"tree/dir\", \"tree/dir/b.txt\", \"tree/dir/sub\", \"tree/dir/sub/c.vtx\", \"tree/dir/sub/deep\", \"tree/dir/sub/deep/d.txt\", \"tree/link\"]\n\
                    [\"tree/.hidden\"]\n\
                    [\"tree/.hidden\", \"tree/dir/.dot\"]\n\
                    [\"tree/dir/b.txt\", \"tree/dir/sub\"]\n\
                    []\n\
                    [\"tree/dangling\"]\n\
                    [\"tree/./dir/b.txt\", \"tree/./dir/sub\"]\n\
                    [\"tree/dir/b.txt\", \"tree/dir/sub\", \"tree/dir/sub/c.vtx\", \"tree/dir/sub/deep\", \"tree/dir/sub/deep/d.txt\"]\n\
                    [\"tree/link/b.txt\", \"tree/link/sub\"]\n\
                    [\"tree/link/b.txt\", \"tree/link/sub\", \"tree/link/sub/c.vtx\", \"tree/link/sub/deep\", \"tree/link/sub/deep/d.txt\"]\n";
    assert_eq!(String::from_utf8_lossy(&native.stdout), expected);
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        expected
    );
}

#[cfg(unix)]
#[test]
fn glob_malformed_patterns_fail_in_both_engines() {
    for (label, pattern) in [
        ("glob-native-unclosed", "["),
        ("glob-native-descending", "[z-a]"),
    ] {
        let source = format!("fn main():\n    print(glob(\"{pattern}\"))\n");
        let directory = workspace(label, &source);
        let Some(engines) = run_engines_in_mode(directory, label, true) else {
            return;
        };
        assert!(
            engines.build.status.success(),
            "{label} build failed: {}",
            String::from_utf8_lossy(&engines.build.stderr)
        );
        let native = engines.native.expect("native output");
        assert_eq!(engines.interpreter.status.code(), Some(2), "{label}");
        assert_eq!(native.status.code(), Some(2), "{label}");
        for stderr in [&engines.interpreter.stderr, &native.stderr] {
            let stderr = String::from_utf8_lossy(stderr);
            assert!(stderr.contains("error[R0016]"), "{label}: {stderr}");
        }
    }
}

#[test]
fn glob_depth_limit_matches_in_both_engines() {
    let source = "fn main():\n    print(glob(\"**\"))\n";
    let directory = workspace("glob-depth", source);
    let mut path = directory.join("deep");
    for index in 0..130 {
        path.push(format!("d{index}"));
    }
    fs::create_dir_all(&path).expect("create deep glob tree");
    let Some(engines) = run_engines_in_mode(directory, "glob-depth", true) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(engines.interpreter.status.code(), Some(2));
    assert_eq!(native.status.code(), Some(2));
    for stderr in [&engines.interpreter.stderr, &native.stderr] {
        let stderr = String::from_utf8_lossy(stderr);
        assert!(stderr.contains("error[R0015]"), "{stderr}");
        assert!(stderr.contains("maximum depth"), "{stderr}");
    }
}

#[cfg(unix)]
#[test]
fn glob_rejects_non_utf8_names_in_both_engines() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let source = "fn main():\n    print(glob(\"*\"))\n";
    let directory = workspace("glob-invalid-name", source);
    fs::create_dir(directory.join(OsStr::from_bytes(b"bad-\xff"))).expect("create invalid name");
    let Some(engines) = run_engines_in_mode(directory, "glob-invalid-name", true) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(engines.interpreter.status.code(), Some(2));
    assert_eq!(native.status.code(), Some(2));
    for stderr in [&engines.interpreter.stderr, &native.stderr] {
        let stderr = String::from_utf8_lossy(stderr);
        assert!(stderr.contains("error[R0015]"), "{stderr}");
        assert!(stderr.contains("UTF-8"), "{stderr}");
    }
}

#[cfg(unix)]
#[test]
fn glob_result_cap_matches_in_both_engines() {
    let source = "fn main():\n    print(glob(\"files/*\"))\n";
    let directory = workspace("glob-result-cap", source);
    let files = directory.join("files");
    fs::create_dir(&files).expect("create glob cap directory");
    let mut created = 0usize;
    // Stay below per-inode hard-link limits (for example ext4's 65,000) by
    // spreading the links across several anchors.
    for anchor_index in 0..4 {
        let anchor = files.join(format!("anchor{anchor_index}.txt"));
        fs::write(&anchor, "x").expect("write glob cap anchor");
        for _ in 0..25_001 {
            fs::hard_link(&anchor, files.join(format!("f{created:06}")))
                .expect("create glob cap link");
            created += 1;
        }
    }
    assert!(created > 100_000);
    let engines = run_engines_in_mode(directory, "glob-result-cap", true);
    let _ = fs::remove_dir_all(&files);
    let Some(engines) = engines else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(engines.interpreter.status.code(), Some(2));
    assert_eq!(native.status.code(), Some(2));
    for stderr in [&engines.interpreter.stderr, &native.stderr] {
        let stderr = String::from_utf8_lossy(stderr);
        assert!(stderr.contains("error[R0015]"), "{stderr}");
        assert!(stderr.contains("candidate paths"), "{stderr}");
    }
}

#[test]
fn glob_absolute_patterns_match_in_both_engines() {
    let source = "fn main():\n    print(\"placeholder\")\n";
    let directory = workspace("glob-absolute", source);
    fs::create_dir_all(directory.join("tree")).expect("create glob tree");
    fs::write(directory.join("tree/a.txt"), "a").expect("write glob file");
    let root = directory
        .canonicalize()
        .expect("canonicalize glob workspace")
        .to_str()
        .expect("utf-8 path")
        .to_string();
    let source = format!(
        "fn main():\n\
         \x20   print(glob(\"{root}/tree/*.txt\"))\n\
         \x20   print(glob(\"{root}//tree//*.txt\"))\n"
    );
    fs::write(directory.join("main.vtx"), &source).expect("write absolute glob source");
    let Some(engines) = run_engines_in_mode(directory, "glob-absolute", true) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(engines.interpreter.status.code(), Some(0));
    assert_eq!(native.status.code(), Some(0));
    let expected = format!("[\"{root}/tree/a.txt\"]\n").repeat(2);
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        expected
    );
    assert_eq!(String::from_utf8_lossy(&native.stdout), expected);
}

#[test]
fn glob_component_cap_matches_in_both_engines() {
    let source = format!("fn main():\n    print(glob(\"{}\"))\n", "a/".repeat(1025));
    let directory = workspace("glob-components", &source);
    let Some(engines) = run_engines_in_mode(directory, "glob-components", true) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(engines.interpreter.status.code(), Some(2));
    assert_eq!(native.status.code(), Some(2));
    for stderr in [&engines.interpreter.stderr, &native.stderr] {
        let stderr = String::from_utf8_lossy(stderr);
        assert!(stderr.contains("error[R0016]"), "{stderr}");
    }
}

#[test]
fn recursive_copy_matches_in_both_engines() {
    let source = "fn main():\n\
                  \x20   make_dir_all(\"tree/sub/empty\")\n\
                  \x20   make_dir_all(\"tree/.hidden\")\n\
                  \x20   write_file(\"tree/a.txt\", \"alpha\")\n\
                  \x20   write_file(\"tree/sub/b.txt\", \"beta\")\n\
                  \x20   write_file(\"tree/.hidden/dot\", \"dot\")\n\
                  \x20   copy_dir_all(\"tree\", \"copy\")\n\
                  \x20   print(read_file(\"copy/a.txt\"))\n\
                  \x20   print(read_file(\"copy/sub/b.txt\"))\n\
                  \x20   print(read_file(\"copy/.hidden/dot\"))\n\
                  \x20   print(is_dir(\"copy/sub/empty\"))\n\
                  \x20   print(glob(\"copy/**/*.txt\"))\n\
                  \x20   copy_dir_all(\"tree\", \"copy-two\")\n\
                  \x20   print(file_exists(\"copy-two/a.txt\"))\n\
                  \x20   remove_dir_all(\"copy\")\n\
                  \x20   remove_dir_all(\"copy-two\")\n\
                  \x20   remove_dir_all(\"tree\")\n";
    let directory = workspace("copy-roundtrip", source);
    let Some(engines) = run_engines_in_mode(directory, "copy-roundtrip", true) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(
        engines.interpreter.status.code(),
        Some(0),
        "interpreter stderr: {}",
        String::from_utf8_lossy(&engines.interpreter.stderr)
    );
    assert_eq!(
        native.status.code(),
        Some(0),
        "native stderr: {}",
        String::from_utf8_lossy(&native.stderr)
    );
    let expected = "alpha\n\
                    beta\n\
                    dot\n\
                    true\n\
                    [\"copy/a.txt\", \"copy/sub/b.txt\"]\n\
                    true\n";
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        expected
    );
    assert_eq!(String::from_utf8_lossy(&native.stdout), expected);
}

#[test]
fn recursive_copy_errors_match_in_both_engines() {
    let cases: [(&str, &str, &str, bool); 8] = [
        (
            "copy-missing-source",
            "copy_dir_all(\"missing\", \"copy\")",
            "cannot copy directory",
            false,
        ),
        (
            "copy-file-source",
            "copy_dir_all(\"file.txt\", \"copy\")",
            "not a directory",
            false,
        ),
        (
            "copy-existing-target",
            "copy_dir_all(\"tree\", \"existing\")",
            "already exists",
            true,
        ),
        (
            "copy-missing-parent",
            "copy_dir_all(\"tree\", \"missing/copy\")",
            "target parent",
            true,
        ),
        (
            "copy-inside-source",
            "copy_dir_all(\"tree\", \"tree/inside\")",
            "inside the source",
            true,
        ),
        (
            "copy-empty-target",
            "copy_dir_all(\"tree\", \"\")",
            "must name a new directory",
            true,
        ),
        (
            "copy-dot-target",
            "copy_dir_all(\"tree\", \".\")",
            "must name a new directory",
            true,
        ),
        (
            "copy-empty-source",
            "copy_dir_all(\"\", \"copy\")",
            "source path is empty",
            false,
        ),
    ];
    for (label, call, needle, needs_tree) in cases {
        let source = format!("fn main():\n    {call}\n");
        let directory = workspace(label, &source);
        if needs_tree {
            fs::create_dir(directory.join("tree")).expect("create copy tree");
        }
        if label == "copy-file-source" {
            fs::write(directory.join("file.txt"), "x").expect("write copy file");
        }
        if label == "copy-existing-target" {
            fs::create_dir(directory.join("existing")).expect("create copy target");
        }
        let Some(engines) = run_engines_in_mode(directory, label, true) else {
            return;
        };
        assert!(
            engines.build.status.success(),
            "{label} build failed: {}",
            String::from_utf8_lossy(&engines.build.stderr)
        );
        let native = engines.native.expect("native output");
        assert_eq!(
            engines.interpreter.status.code(),
            Some(2),
            "{label} interpreter stderr: {}",
            String::from_utf8_lossy(&engines.interpreter.stderr)
        );
        assert_eq!(
            native.status.code(),
            Some(2),
            "{label} native stderr: {}",
            String::from_utf8_lossy(&native.stderr)
        );
        for stderr in [&engines.interpreter.stderr, &native.stderr] {
            let stderr = String::from_utf8_lossy(stderr);
            assert!(stderr.contains("error[R0015]"), "{label}: {stderr}");
            assert!(
                stderr.contains(needle),
                "{label}: expected {needle:?} in {stderr}"
            );
        }
    }
}

#[test]
fn recursive_copy_any_paths_are_rejected_with_e0401() {
    let source = "fn run(source: Any):\n\
                  \x20   copy_dir_all(source, \"copy\")\n\
                  \x20   print(is_dir(\"copy\"))\n\
                  \n\
                  fn main():\n\
                  \x20   make_dir(\"tree\")\n\
                  \x20   write_file(\"tree/a.txt\", \"a\")\n\
                  \x20   run(\"tree\")\n";
    let directory = workspace("copy-any", source);
    let Some(engines) = run_engines_in_mode(directory, "copy-any", true) else {
        return;
    };
    assert_eq!(
        engines.interpreter.status.code(),
        Some(0),
        "interpreter stderr: {}",
        String::from_utf8_lossy(&engines.interpreter.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&engines.interpreter.stdout),
        "true\n"
    );
    assert_eq!(engines.build.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&engines.build.stderr);
    assert!(stderr.contains("error[E0401]"), "{stderr}");
    assert!(stderr.contains("Any"), "{stderr}");
}

#[test]
fn recursive_copy_depth_limit_matches_in_both_engines() {
    if !compiler_available() {
        eprintln!("skipping native test `copy-depth`: no C compiler available");
        return;
    }
    let source = "fn main():\n    copy_dir_all(\"deep\", \"copy\")\n";
    let directory = workspace("copy-depth", source);
    let mut deep = directory.join("deep");
    for index in 0..130 {
        deep.push(format!("d{index}"));
    }
    fs::create_dir_all(&deep).expect("create deep copy tree");

    let interpreter = vantyx_command()
        .arg("run")
        .arg(directory.join("main.vtx"))
        .current_dir(&directory)
        .output()
        .expect("run copy-depth interpreter");
    assert_eq!(interpreter.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&interpreter.stderr);
    assert!(stderr.contains("error[R0015]"), "{stderr}");
    assert!(stderr.contains("maximum depth"), "{stderr}");
    let _ = fs::remove_dir_all(directory.join("copy"));

    let executable = directory.join("program");
    let build = vantyx_command()
        .arg("build")
        .arg(directory.join("main.vtx"))
        .arg("-o")
        .arg(&executable)
        .output()
        .expect("build copy-depth native");
    assert!(
        build.status.success(),
        "native build failed:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let native = Command::new(&executable)
        .current_dir(&directory)
        .output()
        .expect("run copy-depth native");
    assert_eq!(native.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&native.stderr);
    assert!(stderr.contains("error[R0015]"), "{stderr}");
    assert!(stderr.contains("maximum depth"), "{stderr}");
    assert_eq!(
        first_error_line(&interpreter),
        first_error_line(&native),
        "recursive copy depth error headline differs"
    );
    let _ = fs::remove_dir_all(directory.join("copy"));
}

#[cfg(unix)]
#[test]
fn recursive_copy_symlink_rules_match_in_both_engines() {
    fn setup_root(directory: &Path) {
        use std::os::unix::fs::symlink;
        let real = directory.join("real");
        fs::create_dir_all(real.join("sub")).expect("create root target");
        fs::write(real.join("sub/data.txt"), "data").expect("write root data");
        symlink(&real, directory.join("root-link")).expect("create root link");
    }

    fn setup_inner(directory: &Path) {
        use std::os::unix::fs::symlink;
        let real = directory.join("real");
        fs::create_dir_all(real.join("sub")).expect("create inner target");
        fs::write(real.join("sub/data.txt"), "data").expect("write inner data");
        fs::create_dir(directory.join("tree")).expect("create inner tree");
        symlink(real.join("sub"), directory.join("tree/link")).expect("create inner link");
    }

    fn setup_dangling(directory: &Path) {
        use std::os::unix::fs::symlink;
        symlink("missing", directory.join("dangling")).expect("create dangling link");
    }

    fn run_case(label: &str, source: &str, setup: fn(&Path), expected_code: i32, needle: &str) {
        if !compiler_available() {
            return;
        }
        let interpreter_directory = workspace(&format!("{label}-interpreter"), source);
        setup(&interpreter_directory);
        let interpreter = vantyx_command()
            .arg("run")
            .arg(interpreter_directory.join("main.vtx"))
            .current_dir(&interpreter_directory)
            .output()
            .expect("run copy link interpreter");
        assert_eq!(
            interpreter.status.code(),
            Some(expected_code),
            "{label} interpreter stderr: {}",
            String::from_utf8_lossy(&interpreter.stderr)
        );

        let native_directory = workspace(&format!("{label}-native"), source);
        setup(&native_directory);
        let executable = native_directory.join("program");
        let build = vantyx_command()
            .arg("build")
            .arg(native_directory.join("main.vtx"))
            .arg("-o")
            .arg(&executable)
            .output()
            .expect("build copy link native");
        assert!(
            build.status.success(),
            "{label} native build failed:\n{}",
            String::from_utf8_lossy(&build.stderr)
        );
        let native = Command::new(&executable)
            .current_dir(&native_directory)
            .output()
            .expect("run copy link native");
        assert_eq!(
            native.status.code(),
            Some(expected_code),
            "{label} native stderr: {}",
            String::from_utf8_lossy(&native.stderr)
        );

        if expected_code != 0 {
            for stderr in [&interpreter.stderr, &native.stderr] {
                let stderr = String::from_utf8_lossy(stderr);
                assert!(stderr.contains("error[R0015]"), "{label}: {stderr}");
                assert!(
                    stderr.contains(needle),
                    "{label}: expected {needle:?} in {stderr}"
                );
            }
            assert_eq!(
                first_error_line(&interpreter),
                first_error_line(&native),
                "{label}: error headline differs"
            );
        } else {
            assert_eq!(
                String::from_utf8_lossy(&interpreter.stdout),
                String::from_utf8_lossy(&native.stdout),
                "{label}"
            );
            assert_eq!(String::from_utf8_lossy(&native.stdout), "data\n");
        }
    }

    run_case(
        "copy-link-root",
        "fn main():\n\
         \x20   copy_dir_all(\"root-link\", \"copy\")\n\
         \x20   print(read_file(\"copy/sub/data.txt\"))\n",
        setup_root,
        0,
        "",
    );
    run_case(
        "copy-link-inner",
        "fn main():\n    copy_dir_all(\"tree\", \"copy\")\n",
        setup_inner,
        2,
        "symbolic link",
    );
    run_case(
        "copy-link-inner-source-slash",
        "fn main():\n    copy_dir_all(\"tree/\", \"copy\")\n",
        setup_inner,
        2,
        "symbolic link",
    );
    run_case(
        "copy-link-inner-target-slash",
        "fn main():\n    copy_dir_all(\"tree\", \"copy/\")\n",
        setup_inner,
        2,
        "symbolic link",
    );
    run_case(
        "copy-link-dangling",
        "fn main():\n    copy_dir_all(\"dangling\", \"copy\")\n",
        setup_dangling,
        2,
        "cannot copy directory",
    );
}

#[cfg(unix)]
#[test]
fn recursive_copy_special_files_match_in_both_engines() {
    use std::os::unix::net::UnixListener;

    if !compiler_available() {
        return;
    }
    let source = "fn main():\n    copy_dir_all(\"tree\", \"copy\")\n";
    let needle = "not a regular file or directory";

    // Unix domain socket paths are limited to roughly 100 bytes, so keep the
    // workspace names short even when the repository lives under a long path.
    let interpreter_directory = workspace("sock-i", source);
    fs::create_dir(interpreter_directory.join("tree")).expect("create special tree");
    let interpreter_socket = UnixListener::bind(interpreter_directory.join("tree/sock"))
        .expect("bind interpreter socket");
    let interpreter = vantyx_command()
        .arg("run")
        .arg(interpreter_directory.join("main.vtx"))
        .current_dir(&interpreter_directory)
        .output()
        .expect("run special interpreter");
    drop(interpreter_socket);
    assert_eq!(
        interpreter.status.code(),
        Some(2),
        "interpreter stderr: {}",
        String::from_utf8_lossy(&interpreter.stderr)
    );

    let native_directory = workspace("sock-n", source);
    fs::create_dir(native_directory.join("tree")).expect("create native special tree");
    let native_socket =
        UnixListener::bind(native_directory.join("tree/sock")).expect("bind native socket");
    let executable = native_directory.join("program");
    let build = vantyx_command()
        .arg("build")
        .arg(native_directory.join("main.vtx"))
        .arg("-o")
        .arg(&executable)
        .output()
        .expect("build special native");
    assert!(
        build.status.success(),
        "native build failed:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let native = Command::new(&executable)
        .current_dir(&native_directory)
        .output()
        .expect("run special native");
    drop(native_socket);
    assert_eq!(
        native.status.code(),
        Some(2),
        "native stderr: {}",
        String::from_utf8_lossy(&native.stderr)
    );

    for stderr in [&interpreter.stderr, &native.stderr] {
        let stderr = String::from_utf8_lossy(stderr);
        assert!(stderr.contains("error[R0015]"), "{stderr}");
        assert!(stderr.contains(needle), "expected {needle:?} in {stderr}");
    }
    assert_eq!(
        first_error_line(&interpreter),
        first_error_line(&native),
        "recursive copy special-file error headline differs"
    );
}

#[cfg(unix)]
#[test]
fn recursive_copy_inner_permission_errors_match_in_both_engines() {
    use std::os::unix::fs::PermissionsExt;

    if !compiler_available() {
        return;
    }
    let source = "fn main():\n    copy_dir_all(\"tree\", \"copy\")\n";

    fn setup_locked_dir(directory: &Path) {
        let locked = directory.join("tree/locked");
        fs::create_dir_all(&locked).expect("create locked directory");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).expect("lock directory");
    }

    fn setup_locked_file(directory: &Path) {
        fs::create_dir_all(directory.join("tree")).expect("create locked tree");
        let locked = directory.join("tree/locked.txt");
        fs::write(&locked, "secret").expect("write locked file");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).expect("lock file");
    }

    fn locked_path(directory: &Path, kind: &str) -> PathBuf {
        if kind == "dir" {
            directory.join("tree/locked")
        } else {
            directory.join("tree/locked.txt")
        }
    }

    for (label, setup) in [
        ("dir", setup_locked_dir as fn(&Path)),
        ("file", setup_locked_file as fn(&Path)),
    ] {
        let interpreter_directory = workspace(&format!("copy-perm-{label}-interpreter"), source);
        setup(&interpreter_directory);
        let probe = locked_path(&interpreter_directory, label);
        let enforced = if label == "dir" {
            fs::read_dir(&probe).is_err()
        } else {
            fs::read(&probe).is_err()
        };
        if !enforced {
            // A privileged test process ignores the permission bits, so the
            // copy succeeds in both engines and there is no error to compare.
            eprintln!("skipping permission case `{label}`: permissions are not enforced");
            let _ = fs::set_permissions(&probe, fs::Permissions::from_mode(0o755));
            continue;
        }
        let interpreter = vantyx_command()
            .arg("run")
            .arg(interpreter_directory.join("main.vtx"))
            .current_dir(&interpreter_directory)
            .output()
            .expect("run permission interpreter");
        assert_eq!(
            interpreter.status.code(),
            Some(2),
            "{label} interpreter stderr: {}",
            String::from_utf8_lossy(&interpreter.stderr)
        );

        let native_directory = workspace(&format!("copy-perm-{label}-native"), source);
        setup(&native_directory);
        let executable = native_directory.join("program");
        let build = vantyx_command()
            .arg("build")
            .arg(native_directory.join("main.vtx"))
            .arg("-o")
            .arg(&executable)
            .output()
            .expect("build permission native");
        assert!(
            build.status.success(),
            "{label} native build failed:\n{}",
            String::from_utf8_lossy(&build.stderr)
        );
        let native = Command::new(&executable)
            .current_dir(&native_directory)
            .output()
            .expect("run permission native");
        assert_eq!(
            native.status.code(),
            Some(2),
            "{label} native stderr: {}",
            String::from_utf8_lossy(&native.stderr)
        );
        assert_eq!(
            first_error_line(&interpreter),
            first_error_line(&native),
            "{label}: permission error headline differs"
        );
        assert!(
            first_error_line(&interpreter).contains("Permission denied"),
            "{label}: expected a permission error: {}",
            first_error_line(&interpreter)
        );

        for directory in [&interpreter_directory, &native_directory] {
            let locked = locked_path(directory, label);
            let _ = fs::set_permissions(&locked, fs::Permissions::from_mode(0o755));
        }
    }
}

#[cfg(unix)]
#[test]
fn recursive_copy_non_utf8_names_match_in_both_engines() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    if !compiler_available() {
        return;
    }
    let source = "fn main():\n    copy_dir_all(\"tree\", \"copy\")\n    print(is_dir(\"copy\"))\n";
    let name = OsStr::from_bytes(b"bad-\xff");

    let interpreter_directory = workspace("copy-non-utf8-interpreter", source);
    fs::create_dir(interpreter_directory.join("tree")).expect("create non-utf8 tree");
    fs::write(interpreter_directory.join("tree").join(name), "raw").expect("write non-utf8 file");
    let interpreter = vantyx_command()
        .arg("run")
        .arg(interpreter_directory.join("main.vtx"))
        .current_dir(&interpreter_directory)
        .output()
        .expect("run non-utf8 interpreter");
    assert_eq!(
        interpreter.status.code(),
        Some(0),
        "interpreter stderr: {}",
        String::from_utf8_lossy(&interpreter.stderr)
    );
    assert_eq!(
        fs::read(interpreter_directory.join("copy").join(name)).expect("read interpreter copy"),
        b"raw"
    );

    let native_directory = workspace("copy-non-utf8-native", source);
    fs::create_dir(native_directory.join("tree")).expect("create native non-utf8 tree");
    fs::write(native_directory.join("tree").join(name), "raw").expect("write native non-utf8 file");
    let executable = native_directory.join("program");
    let build = vantyx_command()
        .arg("build")
        .arg(native_directory.join("main.vtx"))
        .arg("-o")
        .arg(&executable)
        .output()
        .expect("build non-utf8 native");
    assert!(
        build.status.success(),
        "native build failed:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let native = Command::new(&executable)
        .current_dir(&native_directory)
        .output()
        .expect("run non-utf8 native");
    assert_eq!(
        native.status.code(),
        Some(0),
        "native stderr: {}",
        String::from_utf8_lossy(&native.stderr)
    );
    assert_eq!(
        fs::read(native_directory.join("copy").join(name)).expect("read native copy"),
        b"raw"
    );
}

#[test]
fn try_propagation_matches() {
    assert_same(
        "try-propagation",
        "enum Outcome:\n    Ok(value: Int)\n    Err(message: Str)\n\n\
         fn parse(n: Int) -> Outcome:\n\
         \x20   if n < 0:\n        return Err(\"negative\")\n\
         \x20   return Ok(n * 2)\n\n\
         fn compute(n: Int) -> Outcome:\n\
         \x20   let value = parse(n)?\n\
         \x20   return Ok(value + 1)\n\n\
         fn accumulate(items: List[Int]) -> Outcome:\n\
         \x20   var total = 0\n\
         \x20   for n in items:\n\
         \x20       let value = parse(n)?\n\
         \x20       total += value\n\
         \x20   return Ok(total)\n\n\
         fn assign(n: Int) -> Outcome:\n\
         \x20   var value = 0\n\
         \x20   value = parse(n)?\n\
         \x20   return Ok(value)\n\n\
         fn discard(n: Int) -> Outcome:\n\
         \x20   parse(n)?\n\
         \x20   return Ok(0)\n\n\
         fn main():\n\
         \x20   print(compute(3))\n\
         \x20   print(compute(-1))\n\
         \x20   print(accumulate([1, 2, 3]))\n\
         \x20   print(accumulate([1, -2, 3]))\n\
         \x20   print(assign(4))\n\
         \x20   print(discard(-5))\n",
    );
}

#[test]
fn try_nested_error_payload_matches() {
    assert_same(
        "try-nested-error",
        "enum Outcome:\n    Ok(value: Int)\n    Err(code: Int)\n\n\
         fn parse(n: Int) -> Outcome:\n\
         \x20   if n < 0:\n        return Err(100 + n)\n\
         \x20   return Ok(n * 3)\n\n\
         fn nested(n: Int) -> Outcome:\n\
         \x20   let value = parse(n)?\n\
         \x20   return parse(value)\n\n\
         fn main():\n\
         \x20   print(nested(2))\n\
         \x20   print(nested(-1))\n",
    );
}

#[test]
fn native_try_requires_a_result_enum() {
    let Some(engines) = run_engines(
        "try-shape-rejected",
        "enum Three:\n    A(x: Int)\n    B(x: Int)\n    C(x: Int)\n\n\
         fn use_three(n: Int) -> Three:\n\
         \x20   let value = A(n)?\n\
         \x20   return A(value)\n\n\
         fn main():\n    print(1)\n",
    ) else {
        return;
    };
    assert_eq!(engines.build.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&engines.build.stderr);
    assert!(stderr.contains("error[E0319]"), "{stderr}");
    assert!(stderr.contains("exactly two variants"), "{stderr}");
}

fn first_error_line(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr)
        .lines()
        .find(|line| line.starts_with("error["))
        .unwrap_or_default()
        .to_string()
}

fn assert_error_headlines_match(name: &str, source: &str) {
    let Some(engines) = run_engines(name, source) else {
        return;
    };
    assert!(
        engines.build.status.success(),
        "build failed for `{name}`: {}",
        String::from_utf8_lossy(&engines.build.stderr)
    );
    let native = engines.native.expect("native output");
    assert_eq!(
        engines.interpreter.status.code(),
        Some(2),
        "interpreter did not fail for `{name}`: {}",
        String::from_utf8_lossy(&engines.interpreter.stderr)
    );
    assert_eq!(
        native.status.code(),
        Some(2),
        "native did not fail for `{name}`: {}",
        String::from_utf8_lossy(&native.stderr)
    );
    assert_eq!(
        first_error_line(&engines.interpreter),
        first_error_line(&native),
        "error headline differs for `{name}`"
    );
}

#[test]
fn runtime_error_headlines_match_interpreter() {
    // Scalar conversion errors include the offending value in both engines.
    assert_error_headlines_match(
        "error-headline-int-float",
        "fn main():\n    print(int(2.5))\n",
    );
    assert_error_headlines_match(
        "error-headline-int-float-huge",
        "fn main():\n    print(int(1e20))\n",
    );
    assert_error_headlines_match(
        "error-headline-int-float-boundary",
        "fn main():\n    print(int(9223372036854775808.0))\n",
    );
    assert_error_headlines_match(
        "error-headline-int-float-infinity",
        "fn main():\n    print(int(1.0 / 0.0))\n",
    );
    assert_error_headlines_match(
        "error-headline-int-float-nan",
        "fn main():\n    print(int(0.0 / 0.0))\n",
    );
    // A missing map key renders a top-level string without quotes.
    assert_error_headlines_match(
        "error-headline-map-key",
        "fn main():\n    var m: Map[Str, Int] = {}\n    print(m[\"missing\"])\n",
    );
    // A `range` loop reports the requested element count, not a native limit.
    assert_error_headlines_match(
        "error-headline-range-limit",
        "fn main():\n    for i in range(0, 10000001):\n        print(i)\n",
    );
    // `range(...)` as a value uses the same checks and messages.
    assert_error_headlines_match(
        "error-headline-range-value-step",
        "fn main():\n    print(range(0, 3, 0))\n",
    );
    assert_error_headlines_match(
        "error-headline-range-value-limit",
        "fn main():\n    print(range(0, 10000001))\n",
    );
    // Filesystem failures carry Rust's `(os error N)` suffix in both engines.
    assert_error_headlines_match(
        "error-headline-remove-missing",
        "fn main():\n    remove_file(\"missing\")\n",
    );
    assert_error_headlines_match(
        "error-headline-make-dir-existing",
        "fn main():\n    make_dir(\".\")\n",
    );
    assert_error_headlines_match(
        "error-headline-rename-missing",
        "fn main():\n    rename(\"missing\", \"target\")\n",
    );
    assert_error_headlines_match(
        "error-headline-copy-missing",
        "fn main():\n    copy_file(\"missing\", \"target\")\n",
    );
    assert_error_headlines_match(
        "error-headline-file-size-missing",
        "fn main():\n    print(file_size(\"missing\"))\n",
    );
    assert_error_headlines_match(
        "error-headline-list-dir-missing",
        "fn main():\n    print(list_dir(\"missing\"))\n",
    );
    assert_error_headlines_match(
        "error-headline-read-directory",
        "fn main():\n    print(read_file(\".\"))\n",
    );
    assert_error_headlines_match(
        "error-headline-write-directory",
        "fn main():\n    write_file(\".\", \"x\")\n",
    );
    // Malformed glob patterns use the shared parser wording.
    assert_error_headlines_match(
        "error-headline-glob-unclosed",
        "fn main():\n    print(glob(\"[\"))\n",
    );
    assert_error_headlines_match(
        "error-headline-glob-unclosed-long",
        "fn main():\n    print(glob(\"[a\"))\n",
    );
    assert_error_headlines_match(
        "error-headline-glob-descending",
        "fn main():\n    print(glob(\"[z-a]\"))\n",
    );
}

#[cfg(target_os = "linux")]
#[test]
fn print_write_failure_headlines_match_interpreter() {
    if !compiler_available() {
        eprintln!("skipping print write-failure test: no C compiler available");
        return;
    }
    let directory = workspace("print-write-failure", "fn main():\n    print(\"hello\")\n");
    let source_path = directory.join("main.vtx");
    let executable = directory.join("program");
    let build = vantyx_command()
        .arg("build")
        .arg(&source_path)
        .arg("-o")
        .arg(&executable)
        .output()
        .expect("run native build");
    assert!(
        build.status.success(),
        "native build failed:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );

    let Ok(full) = fs::OpenOptions::new().write(true).open("/dev/full") else {
        eprintln!("skipping print write-failure test: /dev/full is unavailable");
        return;
    };
    let interpreter = vantyx_command()
        .arg("run")
        .arg(&source_path)
        .stdout(Stdio::from(full.try_clone().expect("clone /dev/full")))
        .stderr(Stdio::piped())
        .output()
        .expect("run interpreter");
    let native = Command::new(&executable)
        .stdout(Stdio::from(full))
        .stderr(Stdio::piped())
        .output()
        .expect("run native executable");

    assert_eq!(
        interpreter.status.code(),
        Some(2),
        "interpreter did not fail: {}",
        String::from_utf8_lossy(&interpreter.stderr)
    );
    assert_eq!(
        native.status.code(),
        Some(2),
        "native did not fail: {}",
        String::from_utf8_lossy(&native.stderr)
    );
    let interpreter_head = first_error_line(&interpreter);
    let native_head = first_error_line(&native);
    assert_eq!(
        interpreter_head,
        native_head,
        "print write-failure headline differs\ninterpreter stderr:\n{}\nnative stderr:\n{}",
        String::from_utf8_lossy(&interpreter.stderr),
        String::from_utf8_lossy(&native.stderr)
    );
    assert!(
        interpreter_head.starts_with("error[R0013]: failed to write output: "),
        "{interpreter_head}"
    );
    assert!(
        interpreter_head.contains("(os error 28)"),
        "{interpreter_head}"
    );
}

#[cfg(unix)]
#[test]
fn print_broken_pipe_headlines_match_interpreter() {
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;

    if !compiler_available() {
        eprintln!("skipping broken-pipe test: no C compiler available");
        return;
    }
    let directory = workspace("print-broken-pipe", "fn main():\n    print(\"hello\")\n");
    let source_path = directory.join("main.vtx");
    let executable = directory.join("program");
    let build = vantyx_command()
        .arg("build")
        .arg(&source_path)
        .arg("-o")
        .arg(&executable)
        .output()
        .expect("run native build");
    assert!(
        build.status.success(),
        "native build failed:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );

    let closed_stdout = || {
        let (writer, reader) = UnixStream::pair().expect("create pipe");
        drop(reader);
        Stdio::from(OwnedFd::from(writer))
    };
    let interpreter = vantyx_command()
        .arg("run")
        .arg(&source_path)
        .stdout(closed_stdout())
        .stderr(Stdio::piped())
        .output()
        .expect("run interpreter");
    let native = Command::new(&executable)
        .stdout(closed_stdout())
        .stderr(Stdio::piped())
        .output()
        .expect("run native executable");

    assert_eq!(
        interpreter.status.code(),
        Some(2),
        "interpreter did not fail: {}",
        String::from_utf8_lossy(&interpreter.stderr)
    );
    assert_eq!(
        native.status.code(),
        Some(2),
        "native did not fail: {}",
        String::from_utf8_lossy(&native.stderr)
    );
    let interpreter_head = first_error_line(&interpreter);
    let native_head = first_error_line(&native);
    assert_eq!(
        interpreter_head,
        native_head,
        "broken-pipe headline differs\ninterpreter stderr:\n{}\nnative stderr:\n{}",
        String::from_utf8_lossy(&interpreter.stderr),
        String::from_utf8_lossy(&native.stderr)
    );
    assert!(
        interpreter_head.starts_with("error[R0013]: failed to write output: "),
        "{interpreter_head}"
    );
    assert!(
        interpreter_head.contains("(os error 32)"),
        "{interpreter_head}"
    );
}

#[cfg(unix)]
fn output_with_closed_stdout(program: &Path, args: &[&str], directory: &Path) -> Output {
    Command::new("sh")
        .arg("-c")
        .arg("exec 1>&-; exec \"$0\" \"$@\"")
        .arg(program)
        .args(args)
        .current_dir(directory)
        .output()
        .expect("run with closed stdout")
}

#[cfg(unix)]
#[test]
fn closed_stdout_matches_interpreter_and_does_not_reuse_descriptors() {
    if !compiler_available() {
        eprintln!("skipping closed-stdout test: no C compiler available");
        return;
    }
    let directory = workspace(
        "closed-stdout",
        "fn main():\n\
         \x20   print(\"discarded\")\n\
         \x20   write_file(\"marker.txt\", \"kept\")\n\
         \x20   print(\"also discarded\")\n\
         \x20   assert(false)\n",
    );
    let source_path = directory.join("main.vtx");
    let executable = directory.join("program");
    let build = vantyx_command()
        .arg("build")
        .arg(&source_path)
        .arg("-o")
        .arg(&executable)
        .output()
        .expect("run native build");
    assert!(
        build.status.success(),
        "native build failed:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );

    let interpreter = output_with_closed_stdout(
        Path::new(env!("CARGO_BIN_EXE_vantyx")),
        &["run", source_path.to_str().expect("utf-8 source path")],
        &directory,
    );
    let native = output_with_closed_stdout(&executable, &[], &directory);

    assert_eq!(
        interpreter.status.code(),
        Some(2),
        "interpreter did not reach assert: {}",
        String::from_utf8_lossy(&interpreter.stderr)
    );
    assert_eq!(
        native.status.code(),
        Some(2),
        "native did not reach assert: {}",
        String::from_utf8_lossy(&native.stderr)
    );
    assert_eq!(
        first_error_line(&interpreter),
        first_error_line(&native),
        "closed-stdout headline differs\ninterpreter stderr:\n{}\nnative stderr:\n{}",
        String::from_utf8_lossy(&interpreter.stderr),
        String::from_utf8_lossy(&native.stderr)
    );
    assert_eq!(
        first_error_line(&interpreter),
        "error[R0006]: assertion failed"
    );
    assert_eq!(
        fs::read_to_string(directory.join("marker.txt")).expect("read marker"),
        "kept"
    );
    assert!(interpreter.stdout.is_empty());
    assert!(native.stdout.is_empty());
}

#[cfg(unix)]
#[test]
fn file_error_headlines_match_interpreter() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let directory = workspace(
        "error-headline-read-nul",
        "fn main():\n    print(read_file(\"nul.bin\"))\n",
    );
    fs::write(directory.join("nul.bin"), b"a\0b").expect("write nul fixture");
    let engines = run_engines_in_mode(directory, "error-headline-read-nul", true)
        .expect("clang is available");
    assert_eq!(
        first_error_line(&engines.interpreter),
        first_error_line(engines.native.as_ref().expect("native"))
    );
    assert_eq!(
        first_error_line(&engines.interpreter),
        "error[R0015]: file `nul.bin` contains a NUL byte"
    );

    let directory = workspace(
        "error-headline-read-utf8",
        "fn main():\n    print(read_file(\"bad.bin\"))\n",
    );
    fs::write(directory.join("bad.bin"), b"\xff\xfe").expect("write utf8 fixture");
    let engines = run_engines_in_mode(directory, "error-headline-read-utf8", true)
        .expect("clang is available");
    assert_eq!(
        first_error_line(&engines.interpreter),
        first_error_line(engines.native.as_ref().expect("native"))
    );
    assert_eq!(
        first_error_line(&engines.interpreter),
        "error[R0015]: file `bad.bin` contents are not valid UTF-8"
    );

    let directory = workspace(
        "error-headline-read-large",
        "fn main():\n    print(read_file(\"big.bin\"))\n",
    );
    let big = fs::File::create(directory.join("big.bin")).expect("create sparse file");
    big.set_len(64 * 1024 * 1024 + 1).expect("size sparse file");
    let engines = run_engines_in_mode(directory, "error-headline-read-large", true)
        .expect("clang is available");
    assert_eq!(
        first_error_line(&engines.interpreter),
        first_error_line(engines.native.as_ref().expect("native"))
    );
    assert_eq!(
        first_error_line(&engines.interpreter),
        "error[R0015]: file `big.bin` exceeds the 64 MiB read limit"
    );

    let directory = workspace(
        "error-headline-list-dir-utf8",
        "fn main():\n    print(list_dir(\".\"))\n",
    );
    fs::create_dir(directory.join(OsStr::from_bytes(b"bad-\xff"))).expect("create invalid name");
    let engines = run_engines_in_mode(directory, "error-headline-list-dir-utf8", true)
        .expect("clang is available");
    assert_eq!(
        first_error_line(&engines.interpreter),
        first_error_line(engines.native.as_ref().expect("native"))
    );
    assert_eq!(
        first_error_line(&engines.interpreter),
        "error[R0015]: directory `.` contains a name that is not valid UTF-8"
    );
}

#[test]
fn tuple_programs_match() {
    assert_same(
        "tuple-program",
        "struct Point:\n\
         \x20   x: Int\n\
         \x20   y: Int\n\
         \n\
         enum Shape:\n\
         \x20   Circle(radius: Int)\n\
         \x20   Rect(w: Int, h: Int)\n\
         \n\
         fn make() -> (Int, (Str, Bool)):\n\
         \x20   print(\"make\")\n\
         \x20   return (7, (\"seven\", true))\n\
         \n\
         fn sum_pair(pair: (Int, Int)) -> Int:\n\
         \x20   let (a, b) = pair\n\
         \x20   return a + b\n\
         \n\
         fn main():\n\
         \x20   let nested = (1, (\"a\", false))\n\
         \x20   print(nested)\n\
         \x20   let (n, (s, b)) = nested\n\
         \x20   print(n)\n\
         \x20   print(s)\n\
         \x20   print(b)\n\
         \x20   print(make())\n\
         \x20   let m = make()\n\
         \x20   print(m.1.0)\n\
         \x20   print(sum_pair((3, 4)))\n\
         \x20   let xs: List[(Int, Str)] = [(2, \"b\"), (1, \"a\")]\n\
         \x20   print(xs)\n\
         \x20   print(xs[0] == (2, \"b\"))\n\
         \x20   print(xs == [(2, \"b\"), (1, \"a\")])\n\
         \x20   let counts: Map[(Int, Str), Int] = {(1, \"a\"): 2}\n\
         \x20   print(counts)\n\
         \x20   print(counts[(1, \"a\")])\n\
         \x20   let p = Point(3, 4)\n\
         \x20   print(p)\n\
         \x20   let shape = Rect(5, 6)\n\
         \x20   print(shape)\n\
         \x20   print((p.x, shape))\n\
         \x20   let t = (1,)\n\
         \x20   print(t)\n\
         \x20   print(t == (1,))\n\
         \x20   let u = t\n\
         \x20   print(u == t)\n\
         \x20   let table: Map[Int, (Int, Str)] = {1: (8, \"m\")}\n\
         \x20   print(table[1].0)\n\
         \x20   print(table[1].1)\n\
         \x20   print(type(nested))\n\
         \x20   print(str(nested))\n\
         \x20   match nested:\n\
         \x20       _:\n\
         \x20           print(\"wildcard\", nested.1.1)\n\
         \x20   let tup = (print(\"a\"), print(\"b\"))\n\
         \x20   print(tup)\n",
    );
}

#[test]
fn tuple_let_globals_and_collection_ops_match() {
    assert_same(
        "tuple-ops",
        "struct Point:\n\
         \x20   x: Int\n\
         \x20   y: Int\n\
         \n\
         let global_pair: (Int, Str) = (9, \"g\")\n\
         \n\
         fn main():\n\
         \x20   print(global_pair)\n\
         \x20   print(global_pair.0)\n\
         \x20   let xs: List[(Int, Str)] = [(1, \"a\"), (2, \"b\")]\n\
         \x20   print(contains(xs, (2, \"b\")))\n\
         \x20   print(index_of(xs, (2, \"b\")))\n\
         \x20   print(index_of(xs, (3, \"c\")))\n\
         \x20   for item in xs:\n\
         \x20       print(item.0)\n\
         \x20   print(reverse(xs))\n\
         \x20   print(slice(xs, 0, 1))\n\
         \x20   swap(xs, 0, 1)\n\
         \x20   print(xs)\n\
         \x20   let (a, _) = (5, \"ignored\")\n\
         \x20   print(a)\n\
         \x20   var (v, w) = (1, 2)\n\
         \x20   v = 10\n\
         \x20   print(v)\n\
         \x20   print(w)\n\
         \x20   let one = (print(\"side\"),)\n\
         \x20   print(one)\n\
         \x20   let lists = ([1, 2], {\"k\": 3})\n\
         \x20   print(lists)\n\
         \x20   print(lists == ([1, 2], {\"k\": 3}))\n\
         \x20   print(lists.0[1])\n\
         \x20   let p = (Point(1, 2),)\n\
         \x20   print(p)\n\
         \x20   print(p == (Point(1, 2),))\n\
         \x20   let unit_pair = (print(\"u\"), 1)\n\
         \x20   print(unit_pair)\n\
         \x20   let (x,) = (42,)\n\
         \x20   print(x)\n\
         \n\
         main()\n",
    );
}

#[test]
fn tuple_nested_in_structs_enums_and_keys_match() {
    assert_same(
        "tuple-nested",
        "struct PairBox:\n\
         \x20   pair: (Int, Str)\n\
         \x20   items: List[(Int, Int)]\n\
         \n\
         enum Wrapped:\n\
         \x20   One(value: (Int, Str))\n\
         \x20   None\n\
         \n\
         fn main():\n\
         \x20   let box = PairBox((3, \"x\"), [(1, 2)])\n\
         \x20   print(box)\n\
         \x20   print(box.pair.1)\n\
         \x20   print(box == PairBox((3, \"x\"), [(1, 2)]))\n\
         \x20   let w = One((4, \"y\"))\n\
         \x20   print(w)\n\
         \x20   print(w == One((4, \"y\")))\n\
         \x20   match w:\n\
         \x20       One(payload):\n\
         \x20           print(payload.0, payload.1)\n\
         \x20       None:\n\
         \x20           print(\"none\")\n\
         \x20   let table: Map[(Int, Int), Str] = {(1, 2): \"a\"}\n\
         \x20   print(table[(1, 2)])\n\
         \x20   print(\"pair={box.pair} wrapped={w}\")\n\
         \x20   let nan_pair = (float(\"nan\"),)\n\
         \x20   print(nan_pair == nan_pair)\n\
         \x20   print(nan_pair != nan_pair)\n\
         \x20   let nested_keys: Map[(Int, (Str, Bool)), Int] = {}\n\
         \x20   nested_keys[(1, (\"a\", true))] = 7\n\
         \x20   print(nested_keys)\n\
         \x20   print(nested_keys[(1, (\"a\", true))])\n",
    );
}

#[test]
fn enum_and_tuple_nan_equality_match() {
    assert_same(
        "enum-nan-equality",
        "enum Box:\n\
         \x20   Value(value: Float)\n\
         \x20   Empty\n\
         \n\
         fn main():\n\
         \x20   let e = Value(float(\"nan\"))\n\
         \x20   print(e == e)\n\
         \x20   print(e != e)\n\
         \x20   print(e == Value(float(\"nan\")))\n\
         \x20   let t = (e,)\n\
         \x20   print(t == t)\n\
         \x20   print(Value(1.5) == Value(1.5))\n",
    );
}

#[test]
fn tuple_evaluation_order_matches() {
    assert_same(
        "tuple-order",
        "fn make(label: Str, value: Int) -> Int:\n\
         \x20   print(label)\n\
         \x20   return value\n\
         \n\
         fn main():\n\
         \x20   let pair = (make(\"first\", 1), make(\"second\", 2))\n\
         \x20   print(pair)\n\
         \x20   let (a, b) = (make(\"third\", 3), make(\"fourth\", 4))\n\
         \x20   print(a + b)\n",
    );
}

#[test]
fn tuple_runtime_error_matches() {
    let Some(engines) = run_engines(
        "tuple-runtime-error",
        "fn main():\n\
         \x20   let xs: List[Int] = [1]\n\
         \x20   let pair = (xs[3], 2)\n\
         \x20   print(pair)\n",
    ) else {
        return;
    };
    assert!(engines.build.status.success());
    let native = engines
        .native
        .expect("native output after successful build");
    assert_eq!(native.status.code(), Some(2));
    assert_eq!(
        first_error_line(&engines.interpreter),
        first_error_line(&native)
    );
}

#[test]
fn tuple_patterns_match() {
    assert_same(
        "tuple-patterns",
        "enum Shape:\n\
         \x20   Circle(radius: Int)\n\
         \x20   Rect(w: Int, h: Int)\n\
         \n\
         fn pair() -> (Int, Str):\n\
         \x20   return (2, \"two\")\n\
         \n\
         fn main():\n\
         \x20   match (1, \"a\"):\n\
         \x20       (1, text):\n\
         \x20           print(\"one\", text)\n\
         \x20       (n, _):\n\
         \x20           print(\"other\", n)\n\
         \x20   match (2, (3, true)):\n\
         \x20       (a, (b, flag)):\n\
         \x20           print(a, b, flag)\n\
         \x20   match (Circle(5), \"c\"):\n\
         \x20       (Circle(radius), label):\n\
         \x20           print(\"circle\", radius, label)\n\
         \x20       (Rect(w, h), label):\n\
         \x20           print(\"rect\", w, h, label)\n\
         \x20   match (5, \"r\"):\n\
         \x20       (0..3, text):\n\
         \x20           print(\"low\", text)\n\
         \x20       (3..=5, text):\n\
         \x20           print(\"high\", text)\n\
         \x20       _:\n\
         \x20           print(\"out\")\n\
         \x20   match pair():\n\
         \x20       (1, _):\n\
         \x20           print(\"one\")\n\
         \x20       (2, text):\n\
         \x20           print(\"call\", text)\n\
         \x20       _:\n\
         \x20           print(\"other\")\n\
         \x20   let result = match pair():\n\
         \x20       (a, b): a + len(b)\n\
         \x20   print(result)\n\
         \x20   match (true, \"x\"):\n\
         \x20       (true, text):\n\
         \x20           print(\"yes\", text)\n\
         \x20       (false, _):\n\
         \x20           print(\"no\")\n",
    );
}

#[test]
fn tuple_pattern_guards_and_or_patterns_match() {
    assert_same(
        "tuple-pattern-guards",
        "fn main():\n\
         \x20   match (3, \"x\"):\n\
         \x20       (n, text) if n > 2:\n\
         \x20           print(\"guard\", n, text)\n\
         \x20       _:\n\
         \x20           print(\"no guard\")\n\
         \x20   match (1, (true, \"z\")):\n\
         \x20       (n, (flag, text)) if flag and n == 1:\n\
         \x20           print(\"nested guard\", text)\n\
         \x20       _:\n\
         \x20           print(\"nested no\")\n\
         \x20   match (1, (true, \"z\")):\n\
         \x20       (1, (flag, text)) if flag:\n\
         \x20           print(\"refutable guard\", text)\n\
         \x20       _:\n\
         \x20           print(\"refutable no\")\n\
         \x20   match (1, 2):\n\
         \x20       (1, b) | (2, b):\n\
         \x20           print(\"or\", b)\n\
         \x20       _:\n\
         \x20           print(\"or other\")\n\
         \x20   let value = match (4, 5):\n\
         \x20       (a, b) if a < b: a + b\n\
         \x20       (a, b): a - b\n\
         \x20   print(value)\n",
    );
}

#[test]
fn tuple_pattern_bindings_keep_value_semantics() {
    assert_same(
        "tuple-pattern-bindings",
        "struct Point:\n\
         \x20   x: Int\n\
         \x20   y: Int\n\
         \n\
         fn main():\n\
         \x20   let pair = (Point(1, 2), (3, \"z\"))\n\
         \x20   match pair:\n\
         \x20       (point, (n, text)):\n\
         \x20           print(point.x, n, text)\n\
         \x20   let table: Map[(Int, Str), Int] = {(1, \"a\"): 2}\n\
         \x20   match (table, 1):\n\
         \x20       (m, key):\n\
         \x20           print(m[(1, \"a\")], key)\n\
         \x20   match ((\"nested\", true), 4):\n\
         \x20       (inner, _):\n\
         \x20           print(inner.0, inner.1)\n",
    );
}

#[test]
fn tuple_pattern_guard_runtime_error_matches() {
    let Some(engines) = run_engines(
        "tuple-pattern-guard-error",
        "fn main():\n\
         \x20   let xs: List[Int] = [1]\n\
         \x20   match (1, 2):\n\
         \x20       (a, b) if xs[3] == a:\n\
         \x20           print(\"matched\", b)\n\
         \x20       _:\n\
         \x20           print(\"fallback\")\n",
    ) else {
        return;
    };
    assert!(engines.build.status.success());
    let native = engines
        .native
        .expect("native output after successful build");
    assert_eq!(native.status.code(), Some(2));
    assert_eq!(
        first_error_line(&engines.interpreter),
        first_error_line(&native)
    );
}

#[test]
fn tuple_with_any_elements_is_rejected_with_e0401() {
    let Some(engines) = run_engines(
        "tuple-any-unsupported",
        "fn main():\n    let pair: (Any, Int) = (1, 2)\n    print(pair)\n",
    ) else {
        return;
    };
    assert_eq!(engines.build.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&engines.build.stderr);
    assert!(stderr.contains("error[E0401]"), "{stderr}");
    assert!(stderr.contains("Any"), "{stderr}");
}

#[test]
fn top_level_tuple_destructuring_matches() {
    assert_same(
        "tuple-global-destructure",
        "struct Point:\n\
         \x20   x: Int\n\
         \x20   y: Int\n\
         \n\
         enum Shape:\n\
         \x20   Circle(radius: Int)\n\
         \x20   Rect(w: Int, h: Int)\n\
         \n\
         fn pair() -> (Int, Str):\n\
         \x20   return (7, \"seven\")\n\
         \n\
         fn side() -> (Int, Int):\n\
         \x20   print(\"init\")\n\
         \x20   return (10, 20)\n\
         \n\
         fn total() -> Int:\n\
         \x20   return a + f\n\
         \n\
         let (a, b) = (1, \"one\")\n\
         let (c, (d, e)) = (2, (true, \"two\"))\n\
         var (f, _) = (4, 99)\n\
         let (single,) = (8,)\n\
         let (p, s) = (Point(3, 4), Circle(5))\n\
         let (g, h) = pair()\n\
         let table: Map[(Int, Str), Int] = {(1, \"a\"): 9}\n\
         let (k, v) = ((1, \"a\"), table)\n\
         let (m, n) = side()\n\
         let (_, unit_ignored) = (print(\"side\"), 1)\n\
         let (ann_a, ann_b): (Int, Str) = (11, \"eleven\")\n\
         \n\
         print(a, b)\n\
         print(c, d, e)\n\
         print(f)\n\
         f = f + 1\n\
         print(f)\n\
         print(single)\n\
         print(p.x, p.y)\n\
         print(s)\n\
         print(g, h)\n\
         print(k, v[(1, \"a\")])\n\
         print(m, n)\n\
         print(unit_ignored)\n\
         print(ann_a, ann_b)\n\
         print(total())\n\
         print(b == \"one\")\n",
    );
}

#[test]
fn top_level_tuple_destructuring_errors_match() {
    let Some(engines) = run_engines(
        "tuple-global-destructure-error",
        "fn fail() -> (Int, Int):\n\
         \x20   let xs: List[Int] = [1]\n\
         \x20   return (xs[3], 2)\n\
         \n\
         let (q, r) = fail()\n\
         print(q, r)\n",
    ) else {
        return;
    };
    assert!(engines.build.status.success());
    let native = engines
        .native
        .expect("native output after successful build");
    assert_eq!(native.status.code(), Some(2));
    assert_eq!(
        first_error_line(&engines.interpreter),
        first_error_line(&native)
    );
}

#[test]
fn top_level_tuple_destructuring_keeps_global_init_order() {
    let Some(engines) = run_engines(
        "tuple-global-destructure-order",
        "fn read_later() -> Int:\n\
         \x20   return later\n\
         \n\
         let (early, _) = (read_later(), 1)\n\
         let later = 5\n\
         print(early)\n",
    ) else {
        return;
    };
    assert!(engines.build.status.success());
    let native = engines
        .native
        .expect("native output after successful build");
    assert_eq!(native.status.code(), Some(2));
    assert_eq!(
        first_error_line(&engines.interpreter),
        first_error_line(&native)
    );
}

#[test]
fn top_level_tuple_unit_binding_is_rejected_with_e0401() {
    let Some(engines) = run_engines(
        "tuple-global-destructure-unit",
        "let (u, x) = (print(\"side\"), 1)\nprint(x)\n",
    ) else {
        return;
    };
    assert_eq!(engines.build.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&engines.build.stderr);
    assert!(stderr.contains("error[E0401]"), "{stderr}");
    assert!(stderr.contains("Unit"), "{stderr}");
}

#[test]
fn for_loops_reclaim_fresh_iterables_in_generated_c() {
    let source = "fn main():\n\
         \x20   for x in [1, 2, 3]:\n\
         \x20       print(x)\n\
         \x20   let xs = [1, 2, 3]\n\
         \x20   for x in xs:\n\
         \x20       print(x)\n\
         \x20   for part in split(\"a,b\", \",\"):\n\
         \x20       print(part)\n\
         \x20   for name in list_dir(\".\"):\n\
         \x20       print(name)\n\
         \x20   for c in \"a\" + \"b\":\n\
         \x20       print(c)\n\
         \x20   for c in \"ab\":\n\
         \x20       print(c)\n\
         \x20   let m = {\"a\": 1}\n\
         \x20   for k in m:\n\
         \x20       print(k)\n\
         \x20   for k in {\"b\": 2}:\n\
         \x20       print(k)\n";
    let compiled = vantyx::compile(source);
    assert!(
        !compiled.has_errors(),
        "codegen fixture failed to compile:\n{}",
        compiled.render("main.vtx", source)
    );
    let program = compiled.program.expect("parsed program");
    let model = compiled.model.expect("checked model");
    let ir = vantyx::ir::build(&program, &model).expect("IR build");
    let c = vantyx::codegen_c::emit(&ir, "main.vtx", source);

    // One definition plus five calls: the list literal, the `split` result,
    // the `list_dir` result, and the two map key snapshots. The binding `xs`
    // is borrowed.
    assert_eq!(c.matches("vantyx_list_destroy(").count(), 6);
    // One definition plus the fresh map literal. The binding `m` is borrowed;
    // only its compiler-owned key snapshot is destroyed.
    assert_eq!(c.matches("vantyx_map_destroy(").count(), 2);
    // Only the concatenation is provably fresh; the `"ab"` literal is borrowed.
    assert_eq!(c.matches("free((void*)vantyx_text_").count(), 1);
}

#[test]
fn for_loops_with_fresh_iterables_match() {
    assert_same(
        "for-fresh-iterables",
        "fn early() -> Int:\n\
         \x20   for x in [7, 8]:\n\
         \x20       return x\n\
         \x20   return 0\n\
         \n\
         fn main():\n\
         \x20   var total = 0\n\
         \x20   for x in [1, 2, 3]:\n\
         \x20       total = total + x\n\
         \x20   for c in \"a\" + \"b\":\n\
         \x20       total = total + ord(c)\n\
         \x20   for part in split(\"a,b,c\", \",\"):\n\
         \x20       total = total + len(part)\n\
         \x20   let m = {\"a\": 1, \"b\": 2}\n\
         \x20   for k in m:\n\
         \x20       total = total + m[k]\n\
         \x20   for k in keys(m):\n\
         \x20       total = total + 1\n\
         \x20   for k in {\"c\": 3, \"d\": 4}:\n\
         \x20       total = total + 1\n\
         \x20   print(total)\n\
         \x20   print(early())\n\
         \x20   for x in [1, 2, 3]:\n\
         \x20       if x == 2:\n\
         \x20           continue\n\
         \x20       if x == 3:\n\
         \x20           break\n\
         \x20       print(x)\n\
         \x20   let counts = {\"a\": 1, \"b\": 2, \"c\": 3}\n\
         \x20   for k in counts:\n\
         \x20       if k == \"a\":\n\
         \x20           remove(counts, \"b\")\n\
         \x20       print(k)\n\
         \x20   let kept: List[Str] = []\n\
         \x20   for k in {\"x\" + \"y\": 1}:\n\
         \x20       push(kept, k)\n\
         \x20   print(kept)\n\
         \x20   let kept_list: List[Str] = []\n\
         \x20   for s in [\"a\" + \"b\"]:\n\
         \x20       push(kept_list, s)\n\
         \x20   print(kept_list)\n",
    );
}

#[test]
fn for_loop_tuple_destructuring_matches() {
    assert_same(
        "for-tuples",
        "struct Pair:\n\
         \x20   left: Int\n\
         \x20   right: Str\n\
         \n\
         fn pairs() -> List[(Int, Str)]:\n\
         \x20   print(\"source\")\n\
         \x20   return [(1, \"a\"), (2, \"b\")]\n\
         \n\
         fn side() -> Unit:\n\
         \x20   print(\"side\")\n\
         \n\
         fn main():\n\
         \x20   var total = 0\n\
         \x20   var text = \"\"\n\
         \x20   for (n, s) in pairs():\n\
         \x20       total = total + n\n\
         \x20       text = text + s\n\
         \x20   print(total, text)\n\
         \x20   for (a, (b, c)) in [(1, (2, \"x\")), (3, (4, \"y\"))]:\n\
         \x20       print(a, b, c)\n\
         \x20   for (single,) in [(9,), (10,)]:\n\
         \x20       print(single)\n\
         \x20   for (_, v) in [(1, 2), (3, 4)]:\n\
         \x20       print(v)\n\
         \x20   for _ in range(2):\n\
         \x20       print(\"tick\")\n\
         \x20   let table: Map[(Int, Str), Bool] = {(1, \"a\"): true, (2, \"b\"): false}\n\
         \x20   for (k, tag) in table:\n\
         \x20       print(k, tag)\n\
         \x20   let outer = 100\n\
         \x20   for (outer, inner) in [(5, 6)]:\n\
         \x20       print(outer, inner)\n\
         \x20   print(outer)\n\
         \x20   for (p, n) in [(Pair(7, \"p\"), 8)]:\n\
         \x20       print(p.left, p.right, n)\n\
         \x20   for (n, s) in [(1, \"skip\"), (2, \"keep\"), (3, \"stop\")]:\n\
         \x20       if n == 1:\n\
         \x20           continue\n\
         \x20       if n == 3:\n\
         \x20           break\n\
         \x20       print(n, s)\n\
         \x20   for (u, x) in [(side(), 7)]:\n\
         \x20       print(u, x)\n",
    );
}

#[test]
fn for_loop_tuple_destructuring_runtime_errors_match() {
    let Some(engines) = run_engines(
        "for-tuples-runtime-error",
        "fn main():\n\
         \x20   let xs: List[Int] = [1]\n\
         \x20   for (a, b) in [(1, 2), (3, 4)]:\n\
         \x20       print(xs[a + 1], b)\n",
    ) else {
        return;
    };
    assert!(engines.build.status.success());
    let native = engines
        .native
        .expect("native output after successful build");
    assert_eq!(native.status.code(), Some(2));
    assert_eq!(
        first_error_line(&engines.interpreter),
        first_error_line(&native)
    );
}

#[test]
fn for_loop_over_dynamic_tuple_elements_is_rejected_with_e0401() {
    let Some(engines) = run_engines(
        "for-tuples-any-elements",
        "fn main():\n\
         \x20   let rows: List[(Any, Int)] = [(1, 2)]\n\
         \x20   for (a, b) in rows:\n\
         \x20       print(a, b)\n",
    ) else {
        return;
    };
    assert_eq!(engines.build.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&engines.build.stderr);
    assert!(stderr.contains("error[E0401]"), "{stderr}");
    assert!(stderr.contains("Any"), "{stderr}");
}

#[test]
fn parameter_tuple_destructuring_matches() {
    assert_same(
        "parameter-tuples",
        "struct Point:\n\
         \x20   x: Int\n\
         \x20   y: Int\n\
         \n\
         fn add((a, b): (Int, Int)) -> Int:\n\
         \x20   return a + b\n\
         \n\
         fn nested((a, (b, c)): (Int, (Str, Bool))) -> Str:\n\
         \x20   if c:\n\
         \x20       return b + str(a)\n\
         \x20   return b\n\
         \n\
         fn one((x,): (Int,)) -> Int:\n\
         \x20   return x\n\
         \n\
         fn ignore(_: Int, (_, value): (Int, Str)) -> Str:\n\
         \x20   return value\n\
         \n\
         fn pair_point((p, n): (Point, Int)) -> Int:\n\
         \x20   return p.x + p.y + n\n\
         \n\
         fn recursive((n, acc): (Int, Int)) -> Int:\n\
         \x20   if n == 0:\n\
         \x20       return acc\n\
         \x20   return recursive((n - 1, acc + n))\n\
         \n\
         fn main():\n\
         \x20   print(add((2, 3)))\n\
         \x20   print(nested((1, (\"x\", true))))\n\
         \x20   print(nested((2, (\"y\", false))))\n\
         \x20   print(one((9,)))\n\
         \x20   print(ignore(0, (1, \"ok\")))\n\
         \x20   print(pair_point((Point(1, 2), 3)))\n\
         \x20   print(recursive((5, 0)))\n",
    );
}

#[test]
fn parameter_tuple_unit_element_and_evaluation_order_match() {
    assert_same(
        "parameter-tuples-unit-order",
        "fn side() -> Unit:\n\
         \x20   print(\"side\")\n\
         \n\
         fn mark(name: Str, value: Int) -> Int:\n\
         \x20   print(name)\n\
         \x20   return value\n\
         \n\
         fn take((u, n): (Unit, Int)) -> Int:\n\
         \x20   return n\n\
         \n\
         fn sum((a, b): (Int, Int)) -> Int:\n\
         \x20   return a + b\n\
         \n\
         fn main():\n\
         \x20   print(take((side(), 7)))\n\
         \x20   print(sum((mark(\"a\", 1), mark(\"b\", 2))))\n",
    );
}

#[test]
fn parameter_tuple_body_runtime_errors_match() {
    let Some(engines) = run_engines(
        "parameter-tuples-runtime-error",
        "fn at((a, b): (Int, Int)) -> Int:\n\
         \x20   let xs: List[Int] = [1]\n\
         \x20   return xs[a + b]\n\
         \n\
         fn main():\n\
         \x20   print(at((0, 1)))\n",
    ) else {
        return;
    };
    assert!(engines.build.status.success());
    let native = engines
        .native
        .expect("native output after successful build");
    assert_eq!(native.status.code(), Some(2));
    assert_eq!(
        first_error_line(&engines.interpreter),
        first_error_line(&native)
    );
}

#[test]
fn parameter_tuple_with_any_type_is_rejected_with_e0401() {
    let Some(engines) = run_engines(
        "parameter-tuples-any",
        "fn pair((a, b)):\n\
         \x20   print(a, b)\n\
         \n\
         fn main():\n\
         \x20   pair((1, 2))\n",
    ) else {
        return;
    };
    assert_eq!(engines.build.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&engines.build.stderr);
    assert!(stderr.contains("error[E0401]"), "{stderr}");
    assert!(stderr.contains("Any"), "{stderr}");
}
