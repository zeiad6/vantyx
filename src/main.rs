//! Command-line interface for Vantyx.

mod ai_cli;
mod repl;

use repl::{Editor, ReadOutcome};
use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use vantyx::ast::Program;
use vantyx::checker::SemanticModel;
use vantyx::diagnostic::Severity;
use vantyx::span::SourceRegistry;
use vantyx::{compile, compile_with_options, render_runtime_error_all};

const USAGE: &str = "\
Vantyx 0.1.0 - a safe, gradually typed language

Usage:
  vantyx run <file.vtx>      Compile and execute a program
  vantyx check <file.vtx>    Compile without executing
  vantyx lint <file.vtx>     Compile and report non-fatal lints
  vantyx fmt <file.vtx>      Format a source file to standard output
  vantyx fmt --write <file>  Format source files in place
  vantyx fmt --check <file>  Check formatting without writing
  vantyx init [dir]          Create vantyx.toml and src/main.vtx
  vantyx new <dir>           Create a new project directory
  vantyx build <file.vtx>    Compile to a native executable with a C compiler
  vantyx build <file> -o <out> Choose the executable path
  vantyx test [path]         Run `.vtx` tests in separate processes
  vantyx clean [dir]         Remove a project's `target/` build directory
  vantyx project add <dep> --path <dir>  Declare a local dependency
  vantyx project sync [--check] [dir]    Write or verify `vantyx.lock`
  vantyx repl                  Start an interactive session
  vantyx lsp                   Start the stdio language server
  vantyx ai <command>          AI host tools (see `vantyx ai --help`)
  vantyx version               Print the version
  vantyx help                  Show this help

Use `-` as the file name to read from standard input. `run`, `check`, `lint`,
`build`, `test`, and `clean` also accept a project directory containing
`vantyx.toml`.
Exit codes: 0 success, 1 compile/format/project error, failed test, or
unformatted --check, 2 runtime error, 64 usage error.
";

const FMT_USAGE: &str = "\
Usage:
  vantyx fmt <file.vtx>            Format one file to standard output
  vantyx fmt -                    Format standard input to standard output
  vantyx fmt --write <file...>    Rewrite files in place
  vantyx fmt --check <file...>    Exit 1 if any file would change

Options:
  -w, --write   Rewrite source files atomically (Unix)
  -c, --check   Report files that are not formatted; do not write
  -h, --help    Show this help

Formatting is deterministic and idempotent. It validates syntax before
producing output and never rewrites comments or string literals.
";

const PROJECT_USAGE: &str = "\
Usage:
  vantyx init [dir] [--name <name>]  Create vantyx.toml and src/main.vtx
  vantyx new <dir>                   Create a new project directory

The manifest is a strict local file with a [project] section and optional
local path dependencies in [dependencies] (see `vantyx project`).
Vantyx never downloads code and never touches a network.
`run`, `check`, `lint`, and `build` accept a project directory.
";

const LSP_USAGE: &str = "\
Usage:
  vantyx lsp    Start a Language Server Protocol server over stdin/stdout

The server implements diagnostics, formatting, document symbols, completion,
hover, and go-to-definition for one open document. It does not implement
references, rename, semantic tokens, incremental sync, or workspace folders.
It writes protocol messages to stdout and diagnostics for its own failures to
stderr.
";

const TEST_USAGE: &str = "\
Usage:
  vantyx test [path] [--filter <text>] [--list] [--timeout <seconds>]

Runs `.vtx` files under `tests/` (or the given directory or file) as separate
programs. A test passes when it exits 0; use `assert` for checks. Tests run in
byte-sorted path order with the project directory as the working directory.
`--timeout` defaults to 60 seconds per test; 0 disables it. `--list` prints the
selected tests without running them.
";

const CLEAN_USAGE: &str = "\
Usage:
  vantyx clean [dir]    Remove the project's `target/` build directory

The directory must contain `vantyx.toml`. `clean` refuses a `target` path that
is a symbolic link or a regular file; it removes only a real directory.
";

const PROJECT_DEPS_USAGE: &str = "\
Usage:
  vantyx project add <name> --path <relative-path> [dir]
  vantyx project sync [--check] [dir]

`add` declares a local path dependency in `vantyx.toml`; `sync` resolves every
declared dependency and writes `vantyx.lock`. A dependency is a directory
inside the project that itself contains a `vantyx.toml` whose name matches.
There is no registry: Vantyx never downloads code, and version requirements
are deliberately unsupported. `--check` verifies the lock without writing it
and exits 1 on any drift.
";

fn main() {
    std::process::exit(run_cli());
}

fn run_cli() -> i32 {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.as_slice() {
        [] => {
            eprint!("{USAGE}");
            64
        }
        [command] if command == "help" || command == "--help" || command == "-h" => {
            print!("{USAGE}");
            0
        }
        [command] if command == "version" || command == "--version" || command == "-V" => {
            println!("vantyx {}", env!("CARGO_PKG_VERSION"));
            0
        }
        [command, file] if command == "run" => run_file(file),
        [command, file] if command == "check" => check_file(file),
        [command, file] if command == "lint" => lint_file(file),
        [command, rest @ ..] if command == "fmt" => fmt_files(rest),
        [command, rest @ ..] if command == "init" => init_project_command(rest),
        [command, rest @ ..] if command == "new" => new_project_command(rest),
        [command, rest @ ..] if command == "test" => test_command(rest),
        [command, rest @ ..] if command == "clean" => clean_command(rest),
        [command, rest @ ..] if command == "project" => project_command(rest),
        [command, file] if command == "build" => build_file(file, None),
        [command, file, flag, output] if command == "build" && flag == "-o" => {
            build_file(file, Some(output))
        }
        [command] if command == "repl" => start_repl(),
        [command] if command == "lsp" => vantyx::lsp::run_stdio(),
        [command, flag] if command == "lsp" && (flag == "--help" || flag == "-h") => {
            print!("{LSP_USAGE}");
            0
        }
        [command, rest @ ..] if command == "ai" => ai_cli::run(rest),
        _ => {
            eprintln!("error: unknown command or wrong number of arguments");
            eprintln!();
            eprint!("{USAGE}");
            64
        }
    }
}

fn read_source(path: &str) -> Result<String, i32> {
    let mut source = String::new();
    if path == "-" {
        if let Err(error) = io::stdin().read_to_string(&mut source) {
            eprintln!("error: cannot read standard input: {error}");
            return Err(1);
        }
    } else if let Err(error) = fs::read_to_string(path) {
        eprintln!("error: cannot read `{path}`: {error}");
        return Err(1);
    }
    Ok(vantyx::strip_utf8_bom(&source).to_string())
}

/// A successfully checked entry file and every source it imported.
struct Compiled {
    program: Program,
    model: SemanticModel,
    sources: SourceRegistry,
    /// Canonical on-disk paths of the entry and every loaded module.
    source_paths: Vec<PathBuf>,
}

/// Loads an entry file (and its modules), or compiles stdin as one source.
fn compile_entry(path: &str) -> Result<Compiled, i32> {
    if path == "-" {
        let source = read_source(path)?;
        let result = compile(&source);
        if !result.diagnostics.is_empty() {
            eprint!("{}", result.render("<stdin>", &source));
        }
        if result.has_errors() {
            return Err(1);
        }
        let (Some(program), Some(model)) = (result.program, result.model) else {
            eprintln!("error: internal compiler error: missing program after successful check");
            return Err(1);
        };
        let mut sources = SourceRegistry::new();
        sources.add("<stdin>", source);
        return Ok(Compiled {
            program,
            model,
            sources,
            source_paths: Vec::new(),
        });
    }

    let entry = resolve_project_entry(path)?;
    let loaded = match vantyx::module::load_file(&entry) {
        Ok(loaded) => loaded,
        Err(error) => {
            eprintln!("error: {error}");
            return Err(1);
        }
    };
    if !loaded.diagnostics.is_empty() {
        eprint!("{}", loaded.render());
    }
    if loaded.has_errors() {
        return Err(1);
    }
    let (Some(program), Some(model)) = (loaded.program, loaded.model) else {
        eprintln!("error: internal compiler error: missing program after successful check");
        return Err(1);
    };
    let root = fs::canonicalize(&entry)
        .ok()
        .and_then(|entry| entry.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));
    let mut source_paths = Vec::new();
    for file in loaded.sources.iter() {
        if file.name == "<stdin>" {
            continue;
        }
        if let Ok(source) = fs::canonicalize(root.join(&file.name)) {
            source_paths.push(source);
        }
    }
    Ok(Compiled {
        program,
        model,
        sources: loaded.sources,
        source_paths,
    })
}

/// A `Send` writer that locks stdout per operation. The interpreter runs on a
/// dedicated thread, so it cannot hold a `StdoutLock` created by the caller.
struct StdoutWriter;

impl Write for StdoutWriter {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        io::stdout().lock().write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        io::stdout().lock().flush()
    }
}

fn run_file(path: &str) -> i32 {
    let compiled = match compile_entry(path) {
        Ok(compiled) => compiled,
        Err(code) => return code,
    };

    let mut out = StdoutWriter;
    match vantyx::interp::run(&compiled.program, &compiled.model, &mut out) {
        Ok(()) => {
            if let Err(error) = out.flush() {
                eprintln!("error: failed to flush output: {error}");
                return 1;
            }
            0
        }
        Err(error) => {
            eprint!("{}", render_runtime_error_all(&error, &compiled.sources));
            2
        }
    }
}

fn check_file(path: &str) -> i32 {
    match compile_entry(path) {
        Ok(_) => 0,
        Err(code) => code,
    }
}

fn lint_file(path: &str) -> i32 {
    let compiled = match compile_entry(path) {
        Ok(compiled) => compiled,
        Err(code) => return code,
    };
    let diagnostics = vantyx::lint::lint(&compiled.program);
    if !diagnostics.is_empty() {
        eprint!("{}", diagnostics.render_all(&compiled.sources));
    }
    0
}

/// Collected `vantyx test` options after parsing the command line.
struct TestOptions<'a> {
    path: Option<&'a str>,
    filter: Option<&'a str>,
    list: bool,
    timeout_seconds: u64,
}

/// Parses the `vantyx test` command line, preserving the original option
/// ordering, `--` handling, and usage-error precedence.
fn parse_test_options(args: &[String]) -> Result<TestOptions<'_>, i32> {
    let mut path: Option<&str> = None;
    let mut filter: Option<&str> = None;
    let mut list = false;
    let mut timeout_seconds = vantyx::test_runner::DEFAULT_TIMEOUT_SECONDS;
    let mut options = true;
    let mut index = 0;
    while index < args.len() {
        let argument = args[index].as_str();
        if options {
            match argument {
                "--" => {
                    options = false;
                    index += 1;
                    continue;
                }
                "-h" | "--help" => {
                    print!("{TEST_USAGE}");
                    return Err(0);
                }
                "--list" => {
                    list = true;
                    index += 1;
                    continue;
                }
                "--filter" => {
                    index += 1;
                    let Some(value) = args.get(index) else {
                        eprintln!("error: `--filter` requires a value");
                        return Err(64);
                    };
                    filter = Some(value);
                    index += 1;
                    continue;
                }
                "--timeout" => {
                    index += 1;
                    let Some(value) = args.get(index) else {
                        eprintln!("error: `--timeout` requires a value");
                        return Err(64);
                    };
                    match value.parse::<u64>() {
                        Ok(seconds) => timeout_seconds = seconds,
                        Err(_) => {
                            eprintln!(
                                "error: `--timeout` requires a non-negative integer number of seconds"
                            );
                            return Err(64);
                        }
                    }
                    index += 1;
                    continue;
                }
                _ => {}
            }
            if argument.starts_with('-') {
                eprintln!("error: unknown test option `{argument}`");
                eprintln!();
                eprint!("{TEST_USAGE}");
                return Err(64);
            }
        }
        if path.replace(argument).is_some() {
            eprintln!("error: `test` accepts at most one path");
            return Err(64);
        }
        index += 1;
    }
    Ok(TestOptions {
        path,
        filter,
        list,
        timeout_seconds,
    })
}

/// Resolves the tests root, the working directory, and whether the root is a
/// project's `tests/` directory from the optional path argument.
fn resolve_test_root(path: Option<&str>, current: &Path) -> Result<(PathBuf, PathBuf, bool), i32> {
    match path {
        None => {
            if !current.join(vantyx::project::MANIFEST_NAME).is_file() {
                eprintln!(
                    "error: no `{}` in `{}`",
                    vantyx::project::MANIFEST_NAME,
                    current.display()
                );
                eprintln!(
                    "help: pass a project directory, a tests directory, or a `.vtx` test file"
                );
                return Err(1);
            }
            Ok((
                current.join(vantyx::test_runner::TESTS_DIRECTORY),
                current.to_path_buf(),
                true,
            ))
        }
        Some(path) => {
            let candidate = PathBuf::from(path);
            let metadata = match fs::metadata(&candidate) {
                Ok(metadata) => metadata,
                Err(error) => {
                    eprintln!("error: cannot read `{}`: {error}", candidate.display());
                    return Err(1);
                }
            };
            if metadata.is_dir() {
                if candidate.join(vantyx::project::MANIFEST_NAME).is_file() {
                    Ok((
                        candidate.join(vantyx::test_runner::TESTS_DIRECTORY),
                        candidate,
                        true,
                    ))
                } else {
                    Ok((candidate.clone(), candidate, false))
                }
            } else if metadata.is_file() {
                let working = candidate
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| PathBuf::from("."));
                Ok((candidate, working, false))
            } else {
                eprintln!(
                    "error: `{}` is not a file or directory",
                    candidate.display()
                );
                Err(1)
            }
        }
    }
}

/// Discovers, filters, and (when requested) lists the tests under `root`.
///
/// Returns the tests to run plus a `finished` flag that is `true` when the
/// command has already printed its result and should exit successfully.
fn select_tests(
    root: &Path,
    project_tests: bool,
    filter: Option<&str>,
    list: bool,
) -> Result<(Vec<vantyx::test_runner::TestFile>, bool), i32> {
    if !root.exists() {
        if project_tests {
            println!("no tests found: `{}` does not exist", root.display());
            return Ok((Vec::new(), true));
        }
        eprintln!("error: `{}` does not exist", root.display());
        return Err(1);
    }
    let discovery = match vantyx::test_runner::discover(root) {
        Ok(discovery) => discovery,
        Err(message) => {
            eprintln!("error: {message}");
            return Err(1);
        }
    };
    if discovery.skipped_links > 0 {
        println!(
            "skipped {} symbolic link(s) under `{}`",
            discovery.skipped_links,
            root.display()
        );
    }
    let mut tests = discovery.tests;
    if let Some(filter) = filter {
        tests.retain(|test| test.display.contains(filter));
    }
    if list {
        for test in &tests {
            println!("{}", test.display);
        }
        return Ok((Vec::new(), true));
    }
    if tests.is_empty() {
        println!("no tests found in `{}`", root.display());
        return Ok((Vec::new(), true));
    }
    Ok((tests, false))
}

/// Runs every selected test in a separate process and prints the summary.
fn run_selected_tests(
    executable: &Path,
    tests: &[vantyx::test_runner::TestFile],
    working_directory: &Path,
    timeout: Option<Duration>,
) -> i32 {
    let total = tests.len();
    let mut passed = 0usize;
    let mut failed = 0usize;
    for test in tests {
        match vantyx::test_runner::run_one(executable, test, working_directory, timeout) {
            Ok(outcome) => match outcome.status {
                vantyx::test_runner::TestStatus::Passed => {
                    println!("test {} ... ok", test.display);
                    passed += 1;
                }
                vantyx::test_runner::TestStatus::Failed { code } => {
                    failed += 1;
                    match code {
                        Some(code) => {
                            println!("test {} ... FAILED (exit {code})", test.display)
                        }
                        None => println!("test {} ... FAILED (no exit status)", test.display),
                    }
                    print_captured_output(&test.display, &outcome.stdout, &outcome.stderr);
                }
                vantyx::test_runner::TestStatus::TimedOut { seconds } => {
                    failed += 1;
                    println!("test {} ... TIMED OUT after {seconds}s", test.display);
                    print_captured_output(&test.display, &outcome.stdout, &outcome.stderr);
                }
            },
            Err(message) => {
                eprintln!("error: {message}");
                return 1;
            }
        }
    }
    println!();
    if failed == 0 {
        println!("test result: ok. {passed} passed; 0 failed; {total} total");
        0
    } else {
        println!("test result: FAILED. {passed} passed; {failed} failed; {total} total");
        1
    }
}

fn test_command(args: &[String]) -> i32 {
    let options = match parse_test_options(args) {
        Ok(options) => options,
        Err(code) => return code,
    };
    let current = match env::current_dir() {
        Ok(current) => current,
        Err(error) => {
            eprintln!("error: cannot read the current directory: {error}");
            return 1;
        }
    };
    let (root, working_directory, project_tests) = match resolve_test_root(options.path, &current) {
        Ok(resolved) => resolved,
        Err(code) => return code,
    };
    let (tests, finished) = match select_tests(&root, project_tests, options.filter, options.list) {
        Ok(result) => result,
        Err(code) => return code,
    };
    if finished {
        return 0;
    }
    let executable = match env::current_exe() {
        Ok(executable) => executable,
        Err(error) => {
            eprintln!("error: cannot locate the running `vantyx` executable: {error}");
            return 1;
        }
    };
    let timeout = if options.timeout_seconds == 0 {
        None
    } else {
        Some(Duration::from_secs(options.timeout_seconds))
    };
    run_selected_tests(&executable, &tests, &working_directory, timeout)
}

fn print_captured_output(name: &str, stdout: &str, stderr: &str) {
    if !stdout.is_empty() {
        println!("--- {name} stdout ---");
        print!("{stdout}");
        if !stdout.ends_with('\n') {
            println!();
        }
    }
    if !stderr.is_empty() {
        println!("--- {name} stderr ---");
        print!("{stderr}");
        if !stderr.ends_with('\n') {
            println!();
        }
    }
}

fn clean_command(args: &[String]) -> i32 {
    let mut directory: Option<&str> = None;
    let mut options = true;
    for argument in args {
        if options {
            match argument.as_str() {
                "--" => {
                    options = false;
                    continue;
                }
                "-h" | "--help" => {
                    print!("{CLEAN_USAGE}");
                    return 0;
                }
                _ => {}
            }
            if argument.starts_with('-') {
                eprintln!("error: unknown clean option `{argument}`");
                eprintln!();
                eprint!("{CLEAN_USAGE}");
                return 64;
            }
        }
        if directory.replace(argument.as_str()).is_some() {
            eprintln!("error: `clean` accepts at most one directory");
            return 64;
        }
    }
    let directory = directory.unwrap_or(".");
    match vantyx::test_runner::clean_target(Path::new(directory)) {
        Ok(vantyx::test_runner::CleanOutcome::Removed { target }) => {
            println!("removed {}", target.display());
            0
        }
        Ok(vantyx::test_runner::CleanOutcome::Missing { target }) => {
            println!("nothing to clean: `{}` does not exist", target.display());
            0
        }
        Err(message) => {
            eprintln!("error: {message}");
            1
        }
    }
}

/// Collected `vantyx fmt` options after parsing the command line.
struct FmtOptions<'a> {
    check: bool,
    write: bool,
    files: Vec<&'a str>,
}

/// Parses the `vantyx fmt` command line, preserving the original option
/// ordering, `--` handling, and usage-error precedence.
fn parse_fmt_options(args: &[String]) -> Result<FmtOptions<'_>, i32> {
    let mut check = false;
    let mut write = false;
    let mut files: Vec<&str> = Vec::new();
    let mut options = true;
    for arg in args {
        if options {
            match arg.as_str() {
                "--" => {
                    options = false;
                    continue;
                }
                "-h" | "--help" => {
                    print!("{FMT_USAGE}");
                    return Err(0);
                }
                "-c" | "--check" => {
                    check = true;
                    continue;
                }
                "-w" | "--write" => {
                    write = true;
                    continue;
                }
                _ => {}
            }
            if arg.starts_with('-') && arg != "-" {
                eprintln!("error: unknown fmt option `{arg}`");
                eprintln!();
                eprint!("{FMT_USAGE}");
                return Err(64);
            }
        }
        files.push(arg.as_str());
    }
    if check && write {
        eprintln!("error: `--check` and `--write` cannot be combined");
        return Err(64);
    }
    if write && files.contains(&"-") {
        eprintln!("error: `--write` cannot rewrite standard input");
        return Err(64);
    }
    Ok(FmtOptions {
        check,
        write,
        files,
    })
}

fn fmt_files(args: &[String]) -> i32 {
    let options = match parse_fmt_options(args) {
        Ok(options) => options,
        Err(code) => return code,
    };
    let FmtOptions {
        check,
        write,
        files,
    } = options;

    if files.is_empty() {
        if write {
            eprintln!("error: `fmt --write` requires at least one file");
            return 64;
        }
        if io::stdin().is_terminal() {
            eprint!("{FMT_USAGE}");
            return 64;
        }
        let source = match read_stdin_raw() {
            Ok(source) => source,
            Err(code) => return code,
        };
        return fmt_one("<stdin>", &source, check, false);
    }
    if files.len() > 1 && !check && !write {
        eprintln!("error: formatting multiple files requires `--check` or `--write`");
        return 64;
    }

    let mut failed = false;
    for file in files {
        if file == "-" {
            let source = match read_stdin_raw() {
                Ok(source) => source,
                Err(code) => return code,
            };
            if fmt_one("<stdin>", &source, check, false) != 0 {
                failed = true;
            }
            continue;
        }
        let source = match fs::read_to_string(file) {
            Ok(source) => source,
            Err(error) => {
                eprintln!("error: cannot read `{file}`: {error}");
                failed = true;
                continue;
            }
        };
        if fmt_one(file, &source, check, write) != 0 {
            failed = true;
        }
    }
    if failed { 1 } else { 0 }
}

fn read_stdin_raw() -> Result<String, i32> {
    let mut source = String::new();
    if let Err(error) = io::stdin().read_to_string(&mut source) {
        eprintln!("error: cannot read standard input: {error}");
        return Err(1);
    }
    Ok(source)
}

fn fmt_one(name: &str, source: &str, check: bool, write: bool) -> i32 {
    let formatted = match vantyx::fmt::format_source(source) {
        Ok(formatted) => formatted,
        Err(error) => {
            eprint!("{}", error.render(name, source));
            return 1;
        }
    };

    if check {
        if formatted == source {
            0
        } else {
            eprintln!("would reformat: {name}");
            1
        }
    } else if write {
        if formatted == source {
            0
        } else {
            write_formatted_file(name, &formatted)
        }
    } else {
        let mut stdout = io::stdout().lock();
        if let Err(error) = stdout
            .write_all(formatted.as_bytes())
            .and_then(|()| stdout.flush())
        {
            eprintln!("error: cannot write formatted output: {error}");
            return 1;
        }
        0
    }
}

/// Replaces one source file with formatted text.
///
/// Unix uses a same-directory temporary file and an atomic rename. The
/// original permission bits are copied to the temporary file. Symbolic links
/// are refused so `--write` cannot silently modify a different target.
fn write_formatted_file(path: &str, content: &str) -> i32 {
    let target = Path::new(path);
    let metadata = match fs::symlink_metadata(target) {
        Ok(metadata) => metadata,
        Err(error) => {
            eprintln!("error: cannot inspect `{path}`: {error}");
            return 1;
        }
    };
    if metadata.file_type().is_symlink() {
        eprintln!("error: refusing to rewrite symbolic link `{path}`");
        eprintln!("help: name the link target explicitly");
        return 1;
    }
    if !metadata.file_type().is_file() {
        eprintln!("error: `{path}` is not a regular file");
        return 1;
    }

    let parent = target
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = target
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or("source");
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);

    for attempt in 0..64 {
        let temp = parent.join(format!(
            ".{name}.vantyx-fmt-{}-{stamp}-{attempt}",
            std::process::id()
        ));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&temp) {
            Ok(mut file) => {
                if let Err(error) = file
                    .write_all(content.as_bytes())
                    .and_then(|()| file.flush())
                {
                    let _ = fs::remove_file(&temp);
                    eprintln!("error: cannot write `{}`: {error}", temp.display());
                    return 1;
                }
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = fs::set_permissions(
                        &temp,
                        fs::Permissions::from_mode(metadata.permissions().mode()),
                    );
                }
                #[cfg(unix)]
                {
                    if let Err(error) = fs::rename(&temp, target) {
                        let _ = fs::remove_file(&temp);
                        eprintln!("error: cannot replace `{path}`: {error}");
                        return 1;
                    }
                    return 0;
                }
                #[cfg(not(unix))]
                {
                    let result = fs::write(target, content);
                    let _ = fs::remove_file(&temp);
                    if let Err(error) = result {
                        eprintln!("error: cannot replace `{path}`: {error}");
                        return 1;
                    }
                    return 0;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                eprintln!("error: cannot create a temporary file next to `{path}`: {error}");
                return 1;
            }
        }
    }
    eprintln!("error: cannot create a unique temporary file next to `{path}`");
    1
}

/// Resolves a file or a project directory to its entry source file.
fn resolve_project_entry(path: &str) -> Result<PathBuf, i32> {
    let candidate = Path::new(path);
    if !candidate.is_dir() {
        return Ok(candidate.to_path_buf());
    }
    match vantyx::project::entry_path(candidate) {
        Ok(entry) => Ok(entry),
        Err(message) => {
            eprintln!("error: {message}");
            Err(1)
        }
    }
}

fn init_project_command(args: &[String]) -> i32 {
    let mut directory: Option<&str> = None;
    let mut name: Option<&str> = None;
    let mut index = 0usize;
    while index < args.len() {
        match args[index].as_str() {
            "-h" | "--help" => {
                print!("{PROJECT_USAGE}");
                return 0;
            }
            "--name" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    eprintln!("error: `init --name` requires a value");
                    return 64;
                };
                name = Some(value);
            }
            argument if argument.starts_with('-') => {
                eprintln!("error: unknown init option `{argument}`");
                eprintln!();
                eprint!("{PROJECT_USAGE}");
                return 64;
            }
            argument => {
                if directory.replace(argument).is_some() {
                    eprintln!("error: `init` accepts at most one directory");
                    return 64;
                }
            }
        }
        index += 1;
    }
    init_project(directory.unwrap_or("."), name)
}

fn new_project_command(args: &[String]) -> i32 {
    match args {
        [argument] if argument == "-h" || argument == "--help" => {
            print!("{PROJECT_USAGE}");
            0
        }
        [argument] if argument.starts_with('-') => {
            eprintln!("error: unknown new option `{argument}`");
            eprintln!();
            eprint!("{PROJECT_USAGE}");
            64
        }
        [directory] => new_project(directory),
        [] => {
            eprintln!("error: `new` requires a directory");
            eprintln!();
            eprint!("{PROJECT_USAGE}");
            64
        }
        _ => {
            eprintln!("error: `new` accepts exactly one directory");
            eprintln!();
            eprint!("{PROJECT_USAGE}");
            64
        }
    }
}

fn init_project(directory: &str, name: Option<&str>) -> i32 {
    let path = Path::new(directory);
    let derived = if name.is_none() && directory == "." {
        env::current_dir()
            .ok()
            .and_then(|path| path.file_name().map(OsStr::to_owned))
            .and_then(|name| name.to_str().map(str::to_string))
    } else {
        None
    };
    let name = name.map(str::to_string).or(derived);
    match vantyx::project::scaffold(path, name.as_deref()) {
        Ok(created) => {
            println!("created project in `{}`", path.display());
            for file in created {
                println!("  {}", file.display());
            }
            println!("next: vantyx run {}", path.display());
            0
        }
        Err(message) => {
            eprintln!("error: {message}");
            1
        }
    }
}

fn new_project(name: &str) -> i32 {
    let directory = Path::new(name);
    if directory.exists() {
        eprintln!(
            "error: `{}` already exists; refusing to create a project over it",
            directory.display()
        );
        return 1;
    }
    if let Err(error) = fs::create_dir(directory) {
        eprintln!("error: cannot create `{}`: {error}", directory.display());
        return 1;
    }
    let project_name = directory
        .file_name()
        .and_then(OsStr::to_str)
        .map(str::to_string);
    match vantyx::project::scaffold(directory, project_name.as_deref()) {
        Ok(created) => {
            println!("created project `{}`", directory.display());
            for file in created {
                println!("  {}", file.display());
            }
            println!("next: vantyx run {}", directory.display());
            0
        }
        Err(message) => {
            let _ = fs::remove_dir(directory);
            eprintln!("error: {message}");
            1
        }
    }
}

fn project_command(rest: &[String]) -> i32 {
    match rest {
        [sub, ..] if sub == "help" || sub == "--help" || sub == "-h" => {
            print!("{PROJECT_DEPS_USAGE}");
            0
        }
        [sub, name, flag, path, rest @ ..] if sub == "add" && flag == "--path" => {
            project_add(name, path, rest.first().map(String::as_str))
        }
        [sub, name, flag, path] if sub == "add" && flag == "--path" => {
            project_add(name, path, None)
        }
        [sub, name, ..] if sub == "add" => {
            eprintln!("error: `vantyx project add <name> --path <relative-path>`");
            eprintln!();
            eprint!("{PROJECT_DEPS_USAGE}");
            64
        }
        [sub, rest @ ..] if sub == "sync" => {
            let (check_only, directory) = match rest {
                [] => (false, None),
                [flag] if flag == "--check" => (true, None),
                [flag, directory] if flag == "--check" => (true, Some(directory.as_str())),
                [directory] => (false, Some(directory.as_str())),
                _ => {
                    eprintln!("error: `vantyx project sync [--check] [dir]`");
                    eprintln!();
                    eprint!("{PROJECT_DEPS_USAGE}");
                    return 64;
                }
            };
            project_sync(check_only, directory)
        }
        _ => {
            eprintln!("error: unknown `vantyx project` subcommand");
            eprintln!();
            eprint!("{PROJECT_DEPS_USAGE}");
            64
        }
    }
}

fn project_add(name: &str, path: &str, directory: Option<&str>) -> i32 {
    let root = match locate_project_directory(directory) {
        Ok(root) => root,
        Err(code) => return code,
    };
    let manifest_path = root.join(vantyx::project::MANIFEST_NAME);
    match vantyx::project::add_dependency_entry(&manifest_path, name, path) {
        Ok(()) => {
            println!(
                "declared dependency `{name}` at `{path}` in `{}`",
                manifest_path.display()
            );
            println!("next: vantyx project sync");
            0
        }
        Err(message) => {
            eprintln!("error: {message}");
            1
        }
    }
}

fn project_sync(check_only: bool, directory: Option<&str>) -> i32 {
    let root = match locate_project_directory(directory) {
        Ok(root) => root,
        Err(code) => return code,
    };
    match vantyx::project::sync(&root, check_only) {
        Ok(report) => {
            if report.lock.dependencies.is_empty() {
                println!("no dependencies declared");
            }
            for dependency in &report.lock.dependencies {
                println!(
                    "{} {} @ {} {}",
                    dependency.name, dependency.path, dependency.version, dependency.digest
                );
            }
            if check_only {
                println!("lock is up to date");
            } else if report.changed {
                println!("wrote `{}`", vantyx::project::LOCK_NAME);
            } else {
                println!("`{}` is already up to date", vantyx::project::LOCK_NAME);
            }
            for message in &report.drift {
                println!("note: {message}");
            }
            0
        }
        Err(message) => {
            eprintln!("error: {message}");
            1
        }
    }
}

/// Resolves the project directory an explicit argument names, or walks up from
/// the current directory looking for `vantyx.toml`.
fn locate_project_directory(directory: Option<&str>) -> Result<PathBuf, i32> {
    match directory {
        Some(directory) => {
            let path = PathBuf::from(directory);
            if path.join(vantyx::project::MANIFEST_NAME).is_file() {
                Ok(path)
            } else {
                eprintln!(
                    "error: no `{}` in `{}`",
                    vantyx::project::MANIFEST_NAME,
                    path.display()
                );
                Err(1)
            }
        }
        None => {
            let start = match env::current_dir() {
                Ok(current) => current,
                Err(error) => {
                    eprintln!("error: cannot read the current directory: {error}");
                    return Err(1);
                }
            };
            let mut current = start.as_path();
            loop {
                if current.join(vantyx::project::MANIFEST_NAME).is_file() {
                    return Ok(current.to_path_buf());
                }
                match current.parent() {
                    Some(parent) => current = parent,
                    None => {
                        eprintln!(
                            "error: no `{}` in `{}` or any parent directory",
                            vantyx::project::MANIFEST_NAME,
                            start.display()
                        );
                        eprintln!("help: pass a project directory, or run `vantyx init`");
                        return Err(1);
                    }
                }
            }
        }
    }
}

fn build_file(path: &str, output: Option<&str>) -> i32 {
    let compiled = match compile_entry(path) {
        Ok(compiled) => compiled,
        Err(code) => return code,
    };

    let ir = match vantyx::ir::build(&compiled.program, &compiled.model) {
        Ok(ir) => ir,
        Err(error) => {
            let mut diagnostic =
                vantyx::diagnostic::Diagnostic::error(error.code, error.message, error.span);
            if let Some(help) = error.help {
                diagnostic = diagnostic.with_help(help);
            }
            let rendered = match compiled.sources.get(error.span.file) {
                Some(file) => diagnostic.render(&file.name, &file.source),
                None => format!("error[{}]: {}\n", diagnostic.code, diagnostic.message),
            };
            eprint!("{rendered}");
            return 1;
        }
    };

    let output_path = match output {
        Some(path) => PathBuf::from(path),
        None => {
            if path == "-" {
                eprintln!("error: `vantyx build -` requires `-o <output>`");
                return 64;
            }
            let input = Path::new(path);
            if input.is_dir() {
                let manifest = match vantyx::project::discover(input) {
                    Ok(manifest) => manifest,
                    Err(message) => {
                        eprintln!("error: {message}");
                        return 1;
                    }
                };
                let target = input.join("target");
                if let Err(error) = fs::create_dir_all(&target) {
                    eprintln!(
                        "error: cannot create output directory `{}`: {error}",
                        target.display()
                    );
                    return 1;
                }
                target.join(manifest.name)
            } else {
                let mut path = PathBuf::from(path);
                if path.extension().is_some() {
                    path.set_extension("");
                } else {
                    path.set_extension("out");
                }
                path
            }
        }
    };

    if let Some(source) = compiled
        .source_paths
        .iter()
        .find(|source| vantyx::fs_safety::paths_refer_to_same_file_paths(&output_path, source))
    {
        eprintln!(
            "error: output path `{}` is also a source file `{}`; refusing to overwrite it",
            output_path.display(),
            source.display()
        );
        eprintln!("help: choose a different `-o` path");
        return 64;
    }

    // Refuse to compile through an existing symbolic link or into a directory.
    // Without this check the C compiler would follow the link and overwrite the
    // link target with a binary. The check is not a complete race-free
    // guarantee, but it prevents the accidental and scripted cases.
    match fs::symlink_metadata(&output_path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            eprintln!(
                "error: refusing to write output through symbolic link `{}`",
                output_path.display()
            );
            eprintln!("help: choose a different `-o` path or remove the link");
            return 64;
        }
        Ok(metadata) if metadata.is_dir() => {
            eprintln!(
                "error: output path `{}` is a directory",
                output_path.display()
            );
            eprintln!("help: pass a file path to `-o`");
            return 64;
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            eprintln!(
                "error: cannot inspect output path `{}`: {error}",
                output_path.display()
            );
            return 1;
        }
    }

    if !cfg!(unix) {
        eprintln!("error[E0401]: the native backend is not supported on this host");
        eprintln!(
            "help: generated C currently requires POSIX headers and APIs; use `vantyx run` or build on a POSIX host"
        );
        return 1;
    }

    let c_source = vantyx::codegen_c::emit_with_sources(&ir, &compiled.sources);
    let temp = match write_generated_c(&c_source) {
        Ok(path) => path,
        Err(code) => return code,
    };

    let compiler = env::var("VANTYX_CC").unwrap_or_else(|_| "clang".to_string());
    let status = Command::new(&compiler)
        .arg("-std=gnu11")
        .arg("-O2")
        .arg("-o")
        .arg(&output_path)
        .arg(&temp)
        .arg("-lm")
        .status();

    match status {
        Ok(status) if status.success() => {
            let _ = fs::remove_file(&temp);
            0
        }
        Ok(status) => {
            eprintln!("error: C compilation failed ({status})");
            eprintln!("note: generated C source retained at {}", temp.display());
            1
        }
        Err(error) => {
            eprintln!("error: cannot run C compiler `{compiler}`: {error}");
            eprintln!("help: install clang, or set VANTYX_CC to a C compiler");
            let _ = fs::remove_file(&temp);
            1
        }
    }
}

/// Compiles and runs one REPL entry against the accumulated session source.
///
/// Earlier entries are replayed with their output muted, which reconstructs
/// the persistent environment. An entry that fails to compile or run is not
/// appended to the history, so the next entry starts from the last good state.
/// Creates a fresh, owner-only temporary C file.
///
/// `create_new` refuses to follow an existing symlink, so a local attacker
/// cannot redirect the compiler input to another file. The retry loop handles
/// the unlikely name collision without weakening that guarantee.
fn write_generated_c(source: &str) -> Result<PathBuf, i32> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    for attempt in 0..64 {
        let path =
            env::temp_dir().join(format!("vantyx-{}-{stamp}-{attempt}.c", std::process::id()));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&path) {
            Ok(mut file) => {
                if let Err(error) = file.write_all(source.as_bytes()) {
                    let _ = fs::remove_file(&path);
                    eprintln!(
                        "error: cannot write generated C to `{}`: {error}",
                        path.display()
                    );
                    return Err(1);
                }
                return Ok(path);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                eprintln!(
                    "error: cannot create generated C file `{}`: {error}",
                    path.display()
                );
                return Err(1);
            }
        }
    }
    eprintln!("error: cannot create a unique temporary C file");
    Err(1)
}

fn execute_snippet(state: &mut ReplState, entry: &str, out: &mut (dyn Write + Send)) {
    let mut source = state.source.clone();
    if !source.is_empty() && !source.ends_with('\n') {
        source.push('\n');
    }
    let offset = u32::try_from(source.len()).unwrap_or(u32::MAX);
    source.push_str(entry);
    if !source.ends_with('\n') {
        source.push('\n');
    }

    let result = compile_with_options(&source, false);
    for diagnostic in &result.diagnostics.items {
        let from_entry = diagnostic.span.start >= offset;
        if from_entry || diagnostic.severity == Severity::Error {
            eprint!("{}", diagnostic.render("<repl>", &source));
            eprintln!();
        }
    }
    if result.has_errors() {
        return;
    }
    let (Some(program), Some(model)) = (&result.program, &result.model) else {
        return;
    };

    let prefix = program
        .items
        .iter()
        .filter(|item| match item {
            vantyx::ast::Item::Stmt(stmt) => stmt.span.start < offset,
            _ => false,
        })
        .count();
    let auto_main = state.source.is_empty();
    if let Err(error) = vantyx::interp::run_repl(program, model, prefix, auto_main, out) {
        let mut sources = SourceRegistry::new();
        sources.add("<repl>", source.clone());
        eprint!("{}", render_runtime_error_all(&error, &sources));
        return;
    }

    state.source = source;
    collect_names(state, program, offset);
    let _ = out.flush();
}

#[derive(Default)]
struct ReplState {
    source: String,
    names: Vec<String>,
}

fn collect_names(state: &mut ReplState, program: &vantyx::ast::Program, offset: u32) {
    use vantyx::ast::{Item, StmtKind};
    for item in &program.items {
        match item {
            Item::Fn(decl) if decl.span.start >= offset => state.names.push(decl.name.clone()),
            Item::Struct(decl) if decl.span.start >= offset => {
                state.names.push(decl.name.clone());
            }
            Item::Enum(decl) if decl.span.start >= offset => {
                state.names.push(decl.name.clone());
                for variant in &decl.variants {
                    state.names.push(variant.name.clone());
                }
            }
            Item::Stmt(stmt) if stmt.span.start >= offset => match &stmt.kind {
                StmtKind::Let { name, .. } => state.names.push(name.clone()),
                StmtKind::LetPattern { pattern, .. } => {
                    collect_let_pattern_names(pattern, &mut state.names);
                }
                _ => {}
            },
            _ => {}
        }
    }
    state.names.sort();
    state.names.dedup();
}

fn collect_let_pattern_names(pattern: &vantyx::ast::LetPattern, names: &mut Vec<String>) {
    match pattern {
        vantyx::ast::LetPattern::Name { name, .. } => names.push(name.clone()),
        vantyx::ast::LetPattern::Wildcard { .. } => {}
        vantyx::ast::LetPattern::Tuple { elements, .. } => {
            for element in elements {
                collect_let_pattern_names(element, names);
            }
        }
    }
}

fn handle_meta(command: &str, state: &mut ReplState, editor: &mut Editor, out: &mut dyn Write) {
    match command.trim() {
        "help" | "h" | "?" => {
            let _ = writeln!(out, "Commands:");
            let _ = writeln!(out, "  :help       Show this help");
            let _ = writeln!(out, "  :history    List saved and session history");
            let _ = writeln!(out, "  :names      List visible bindings and declarations");
            let _ = writeln!(out, "  :clear      Forget accumulated definitions");
            let _ = writeln!(out, "  :quit       Exit (also `exit` or Ctrl-D)");
            let _ = writeln!(out, "Tab completes keywords, builtins, and visible names.");
            let _ = writeln!(
                out,
                "Up/Down recall history; Ctrl-A/E, Ctrl-U/K/W, and Ctrl-L edit."
            );
            let _ = writeln!(
                out,
                "Blocks end on a blank line; unmatched brackets continue automatically."
            );
        }
        "history" | "hist" => {
            if editor.history().is_empty() {
                let _ = writeln!(out, "(history is empty)");
            } else {
                for (index, entry) in editor.history().iter().enumerate() {
                    let _ = writeln!(out, "{:4}  {entry}", index + 1);
                }
            }
        }
        "names" | "vars" => {
            if state.names.is_empty() {
                let _ = writeln!(out, "(no visible names)");
            } else {
                let _ = writeln!(out, "{}", state.names.join("  "));
            }
        }
        "clear" | "reset" => {
            state.source.clear();
            state.names.clear();
            editor.set_names(Vec::new());
            let _ = writeln!(out, "(definitions cleared)");
        }
        _ => {
            let _ = writeln!(out, "unknown command `:{command}`; try `:help`");
        }
    }
    let _ = out.flush();
}

fn start_repl() -> i32 {
    let mut out = StdoutWriter;
    let mut editor = Editor::new(repl::default_history_path());
    let mut state = ReplState::default();

    let _ = writeln!(out, "Vantyx {} REPL", env!("CARGO_PKG_VERSION"));
    let _ = writeln!(
        out,
        "Tab completes on a terminal; up/down recall history; `:help` lists commands."
    );
    let _ = writeln!(
        out,
        "Bindings and declarations persist across entries. End a block with a blank line;\nunmatched brackets continue automatically."
    );
    let _ = writeln!(out, "Type `exit` or press Ctrl-D to quit.");

    let mut buffer = String::new();
    let mut block_entry = false;
    loop {
        let prompt = if buffer.is_empty() { ">>> " } else { "... " };
        let outcome = match editor.read_line(prompt, &mut out) {
            Ok(outcome) => outcome,
            Err(error) => {
                eprintln!("error: cannot read input: {error}");
                return 1;
            }
        };
        let line = match outcome {
            ReadOutcome::Eof => break,
            ReadOutcome::Interrupted => {
                buffer.clear();
                block_entry = false;
                continue;
            }
            ReadOutcome::Line(line) => line,
        };
        let trimmed = line.trim_end_matches(['\r', '\n']);

        // Meta commands are accepted while a block is pending so `:clear`
        // can discard a partial definition.
        if !buffer.is_empty() {
            if trimmed == "exit" || trimmed == "quit" {
                break;
            }
            if let Some(command) = trimmed.strip_prefix(':') {
                buffer.clear();
                block_entry = false;
                handle_meta(command, &mut state, &mut editor, &mut out);
                continue;
            }
        }

        if buffer.is_empty() {
            if trimmed.is_empty() {
                continue;
            }
            if trimmed == "exit" || trimmed == "quit" {
                break;
            }
            if let Some(command) = trimmed.strip_prefix(':') {
                if matches!(command.trim(), "quit" | "q" | "exit") {
                    break;
                }
                handle_meta(command, &mut state, &mut editor, &mut out);
                continue;
            }
            if repl::needs_continuation(trimmed) {
                buffer.push_str(trimmed);
                buffer.push('\n');
                block_entry =
                    repl::bracket_depth(trimmed) == 0 && repl::needs_continuation(trimmed);
            } else {
                editor.add_history(trimmed);
                execute_snippet(&mut state, trimmed, &mut out);
                editor.set_names(state.names.clone());
            }
        } else if trimmed.is_empty() {
            // A blank line ends a block, but an open bracket still needs its
            // closing line. This prevents submitting half an expression.
            if repl::bracket_depth(&buffer) > 0 {
                continue;
            }
            let entry = std::mem::take(&mut buffer);
            block_entry = false;
            editor.add_history(&entry);
            execute_snippet(&mut state, &entry, &mut out);
            editor.set_names(state.names.clone());
        } else {
            buffer.push_str(trimmed);
            buffer.push('\n');
            if repl::bracket_depth(&buffer) == 0 && repl::needs_continuation(trimmed) {
                block_entry = true;
            }
            // A bracket expression such as `let xs = [` submits as soon as
            // its final delimiter closes; blocks still end on a blank line.
            if !block_entry && !repl::needs_continuation(&buffer) {
                let entry = std::mem::take(&mut buffer);
                editor.add_history(&entry);
                execute_snippet(&mut state, &entry, &mut out);
                editor.set_names(state.names.clone());
            }
        }
    }

    if !buffer.is_empty() {
        let entry = std::mem::take(&mut buffer);
        editor.add_history(&entry);
        execute_snippet(&mut state, &entry, &mut out);
    }
    0
}
