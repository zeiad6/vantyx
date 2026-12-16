//! CLI tests for tooling that is independent of the language core: the
//! formatter (`vantyx fmt`) and the expanded linter (`vantyx lint`).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

fn test_root() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let base = std::env::var_os("VANTYX_TEST_TMPDIR")
            .map(PathBuf::from)
            .or_else(|| option_env!("CARGO_TARGET_TMPDIR").map(PathBuf::from))
            .unwrap_or_else(std::env::temp_dir);
        let root = base.join(format!("vantyx-tooling-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("create tooling test root");
        root
    })
}

/// Creates a fresh directory for one test. Tests use distinct names so they
/// can run in parallel without sharing files.
fn workspace(name: &str) -> PathBuf {
    let directory = test_root().join(name);
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).expect("create workspace");
    directory
}

fn write_source(directory: &Path, name: &str, source: &str) -> PathBuf {
    let path = directory.join(name);
    fs::write(&path, source).expect("write source");
    path
}

fn vantyx(args: &[&str], stdin: Option<&str>) -> Run {
    vantyx_in(Path::new("."), args, stdin)
}

fn vantyx_in(directory: &Path, args: &[&str], stdin: Option<&str>) -> Run {
    let mut command = Command::new(env!("CARGO_BIN_EXE_vantyx"));
    command
        .args(args)
        .current_dir(directory)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("TMPDIR", test_root())
        .env("TMP", test_root())
        .env("TEMP", test_root());
    let mut child = command.spawn().expect("spawn vantyx");
    {
        let mut input = child.stdin.take().expect("child stdin");
        if let Some(text) = stdin
            && let Err(error) = input.write_all(text.as_bytes())
        {
            // A command that rejects its arguments may exit before the
            // parent finishes writing. Its exit code and stderr remain
            // the assertions; only this expected closed-pipe race is
            // tolerated, never another stdin failure.
            assert_eq!(
                error.kind(),
                std::io::ErrorKind::BrokenPipe,
                "write stdin: {error}"
            );
        }
    }
    let output = child.wait_with_output().expect("wait for vantyx");
    Run {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8(output.stdout).expect("utf-8 stdout"),
        stderr: String::from_utf8(output.stderr).expect("utf-8 stderr"),
    }
}

fn format(source: &str) -> String {
    let directory = workspace(&format!("format-{}", unique()));
    let path = write_source(&directory, "input.vtx", source);
    let run = vantyx(&["fmt", path.to_str().expect("utf-8 path")], None);
    assert_eq!(run.code, 0, "stderr: {}", run.stderr);
    run.stdout
}

fn unique() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[test]
fn fmt_prints_formatted_source_without_touching_the_file() {
    let directory = workspace("fmt-print");
    let source = "fn main():\n  print( 1 )\n";
    let path = write_source(&directory, "input.vtx", source);

    let run = vantyx(&["fmt", path.to_str().expect("path")], None);
    assert_eq!(run.code, 0);
    assert_eq!(run.stdout, "fn main():\n    print(1)\n");
    assert_eq!(run.stderr, "");
    assert_eq!(fs::read_to_string(&path).expect("source"), source);
}

#[test]
fn fmt_check_and_write_are_idempotent() {
    let directory = workspace("fmt-check-write");
    let source = "fn main():\n  let values=[1,2,3]\n  print(values)\n";
    let path = write_source(&directory, "input.vtx", source);
    let file = path.to_str().expect("path");

    let check = vantyx(&["fmt", "--check", file], None);
    assert_eq!(check.code, 1);
    assert!(check.stderr.contains("would reformat"), "{}", check.stderr);
    assert_eq!(fs::read_to_string(&path).expect("source"), source);

    let write = vantyx(&["fmt", "--write", file], None);
    assert_eq!(write.code, 0, "stderr: {}", write.stderr);
    let formatted = fs::read_to_string(&path).expect("formatted source");
    assert_eq!(
        formatted,
        "fn main():\n    let values = [1, 2, 3]\n    print(values)\n"
    );

    let clean = vantyx(&["fmt", "--check", file], None);
    assert_eq!(clean.code, 0, "stderr: {}", clean.stderr);

    let again = vantyx(&["fmt", "-w", file], None);
    assert_eq!(again.code, 0);
    assert_eq!(fs::read_to_string(&path).expect("source"), formatted);
}

#[test]
fn fmt_accepts_stdin_with_and_without_an_explicit_dash() {
    let source = "fn main():\n  print(\"héllo 🌍\")\n";
    let expected = "fn main():\n    print(\"héllo 🌍\")\n";

    let explicit = vantyx(&["fmt", "-"], Some(source));
    assert_eq!(explicit.code, 0, "stderr: {}", explicit.stderr);
    assert_eq!(explicit.stdout, expected);

    let implicit = vantyx(&["fmt"], Some(source));
    assert_eq!(implicit.code, 0, "stderr: {}", implicit.stderr);
    assert_eq!(implicit.stdout, expected);

    let check = vantyx(&["fmt", "--check", "-"], Some(source));
    assert_eq!(check.code, 1);
    assert!(
        check.stderr.contains("would reformat: <stdin>"),
        "{}",
        check.stderr
    );

    let clean = vantyx(&["fmt", "--check", "-"], Some(expected));
    assert_eq!(clean.code, 0, "stderr: {}", clean.stderr);
}

#[test]
fn fmt_rejects_invalid_syntax_without_writing() {
    let directory = workspace("fmt-invalid");
    let source = "fn main(:\n    print(1)\n";
    let path = write_source(&directory, "broken.vtx", source);

    let run = vantyx(&["fmt", "--write", path.to_str().expect("path")], None);
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains("error["), "{}", run.stderr);
    assert_eq!(fs::read_to_string(&path).expect("source"), source);
}

#[test]
fn fmt_preserves_comments_strings_imports_and_unicode() {
    let source = "\
# héader 🌍
import \"math\"

fn main():
  # naïve body
  let text = \"héllo # not a comment 🌍\"
  print( text )  # trailing # comment
";
    let expected = "\
# héader 🌍
import \"math\"

fn main():
    # naïve body
    let text = \"héllo # not a comment 🌍\"
    print(text)  # trailing # comment
";
    assert_eq!(format(source), expected);
    assert_eq!(format(expected), expected);
}

#[test]
fn fmt_usage_errors_exit_64() {
    let directory = workspace("fmt-usage");
    let first = write_source(&directory, "a.vtx", "fn main():\n    print(1)\n");
    let second = write_source(&directory, "b.vtx", "fn main():\n    print(2)\n");
    let first = first.to_str().expect("path");
    let second = second.to_str().expect("path");

    assert_eq!(vantyx(&["fmt", "--check", "--write", first], None).code, 64);
    assert_eq!(vantyx(&["fmt", first, second], None).code, 64);
    assert_eq!(vantyx(&["fmt", "--unknown", first], None).code, 64);
    assert_eq!(
        vantyx(&["fmt", "--write", "-"], Some("fn main():\n")).code,
        64
    );
    assert_eq!(vantyx(&["fmt", "--write"], None).code, 64);
}

#[cfg(unix)]
#[test]
fn fmt_write_refuses_symlinks_and_preserves_permissions() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let directory = workspace("fmt-symlink");
    let target = write_source(&directory, "target.vtx", "fn main():\n  print(1)\n");
    fs::set_permissions(&target, fs::Permissions::from_mode(0o751)).expect("chmod");
    let link = directory.join("link.vtx");
    symlink(&target, &link).expect("create symlink");

    let refused = vantyx(&["fmt", "--write", link.to_str().expect("path")], None);
    assert_eq!(refused.code, 1);
    assert!(
        refused.stderr.contains("symbolic link"),
        "{}",
        refused.stderr
    );
    assert_eq!(
        fs::read_to_string(&target).expect("target"),
        "fn main():\n  print(1)\n"
    );

    let written = vantyx(&["fmt", "--write", target.to_str().expect("path")], None);
    assert_eq!(written.code, 0, "stderr: {}", written.stderr);
    let mode = fs::metadata(&target)
        .expect("metadata")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o751);
}

#[test]
fn fmt_rejects_multiple_files_without_check_or_write() {
    let directory = workspace("fmt-multiple");
    let first = write_source(&directory, "a.vtx", "fn main():\n    print(1)\n");
    let second = write_source(&directory, "b.vtx", "fn main():\n    print(2)\n");
    let run = vantyx(
        &[
            "fmt",
            first.to_str().expect("path"),
            second.to_str().expect("path"),
        ],
        None,
    );
    assert_eq!(run.code, 64);
    assert!(run.stderr.contains("requires `--check` or `--write`"));
}

#[test]
fn fmt_check_accepts_multiple_files() {
    let directory = workspace("fmt-multiple-check");
    let first = write_source(&directory, "a.vtx", "fn main():\n    print(1)\n");
    let second = write_source(&directory, "b.vtx", "fn main():\n    print(2)\n");
    let run = vantyx(
        &[
            "fmt",
            "--check",
            first.to_str().expect("path"),
            second.to_str().expect("path"),
        ],
        None,
    );
    assert_eq!(run.code, 0, "stderr: {}", run.stderr);
}

#[test]
fn lint_reports_the_expanded_rule_set() {
    let directory = workspace("lint-rules");
    let source = "\
enum Item:
    Value(n: Int)
    Empty

fn helper() -> Int:
    return 1

fn main():
    if true:
        print(\"yes\")
    for i in range(2):
        print(\"x\")
    let item = Value(1)
    let text = match item:
        Value(n): \"v\"
        Empty(): \"e\"
    print(text)
";
    let path = write_source(&directory, "lint.vtx", source);
    let run = vantyx(&["lint", path.to_str().expect("path")], None);
    assert_eq!(run.code, 0, "stderr: {}", run.stderr);
    for code in ["L0005", "L0006", "L0007", "L0008"] {
        assert!(run.stderr.contains(code), "missing {code}:\n{}", run.stderr);
    }
    assert!(run.stdout.is_empty());
}

#[test]
fn lint_clean_program_is_quiet() {
    let directory = workspace("lint-clean");
    let source = "\
enum Item:
    Value(n: Int)
    Empty

fn describe(item: Item) -> Str:
    return match item:
        Value(n): \"value {n}\"
        Empty(): \"empty\"

fn main():
    for i in range(2):
        print(i)
    print(describe(Value(1)))
";
    let path = write_source(&directory, "clean.vtx", source);
    let run = vantyx(&["lint", path.to_str().expect("path")], None);
    assert_eq!(run.code, 0, "stderr: {}", run.stderr);
    assert_eq!(run.stderr, "");
}

#[test]
fn formatter_output_still_compiles_and_runs() {
    let directory = workspace("fmt-round-trip");
    let source = "\
fn main():
  var total=0
  for i in range(4):
    total+=i
  print(\"total\",total)
";
    let path = write_source(&directory, "round_trip.vtx", source);
    let formatted = vantyx(&["fmt", path.to_str().expect("path")], None);
    assert_eq!(formatted.code, 0, "stderr: {}", formatted.stderr);
    let formatted_path = write_source(&directory, "formatted.vtx", &formatted.stdout);
    let run = vantyx(&["run", formatted_path.to_str().expect("path")], None);
    assert_eq!(run.code, 0, "stderr: {}", run.stderr);
    assert_eq!(run.stdout, "total 6\n");
}

#[test]
fn init_creates_a_runnable_project() {
    let directory = workspace("project-init");
    let project = directory.join("app");
    let run = vantyx(&["init", project.to_str().expect("path")], None);
    assert_eq!(run.code, 0, "stderr: {}", run.stderr);
    assert!(run.stdout.contains("created project"), "{}", run.stdout);
    let manifest = fs::read_to_string(project.join("vantyx.toml")).expect("manifest");
    assert!(manifest.contains("name = \"app\""));
    assert!(manifest.contains("entry = \"src/main.vtx\""));
    assert!(project.join("src/main.vtx").is_file());

    let executed = vantyx(&["run", project.to_str().expect("path")], None);
    assert_eq!(executed.code, 0, "stderr: {}", executed.stderr);
    assert_eq!(executed.stdout, "hello from app\n");

    let checked = vantyx(&["check", project.to_str().expect("path")], None);
    assert_eq!(checked.code, 0, "stderr: {}", checked.stderr);
    let linted = vantyx(&["lint", project.to_str().expect("path")], None);
    assert_eq!(linted.code, 0, "stderr: {}", linted.stderr);
    assert_eq!(linted.stderr, "");
}

#[test]
fn init_and_new_refuse_to_overwrite() {
    let directory = workspace("project-overwrite");
    let project = directory.join("app");
    let first = vantyx(&["init", project.to_str().expect("path")], None);
    assert_eq!(first.code, 0, "stderr: {}", first.stderr);
    let manifest = fs::read_to_string(project.join("vantyx.toml")).expect("manifest");

    let second = vantyx(&["init", project.to_str().expect("path")], None);
    assert_eq!(second.code, 1);
    assert!(
        second.stderr.contains("already exists"),
        "{}",
        second.stderr
    );
    assert_eq!(
        fs::read_to_string(project.join("vantyx.toml")).expect("manifest"),
        manifest
    );

    let new_again = vantyx(&["new", project.to_str().expect("path")], None);
    assert_eq!(new_again.code, 1);
    assert!(
        new_again.stderr.contains("already exists"),
        "{}",
        new_again.stderr
    );

    let fresh = directory.join("fresh");
    let created = vantyx(&["new", fresh.to_str().expect("path")], None);
    assert_eq!(created.code, 0, "stderr: {}", created.stderr);
    let executed = vantyx(&["run", fresh.to_str().expect("path")], None);
    assert_eq!(executed.code, 0, "stderr: {}", executed.stderr);
    assert_eq!(executed.stdout, "hello from fresh\n");
}

#[test]
fn project_commands_explain_their_usage() {
    for command in ["init", "new"] {
        let help = vantyx(&[command, "--help"], None);
        assert_eq!(help.code, 0, "stderr: {}", help.stderr);
        assert!(help.stdout.contains("vantyx.toml"), "{}", help.stdout);
        assert!(
            help.stdout.contains("never downloads code"),
            "{}",
            help.stdout
        );
    }

    let missing = vantyx(&["new"], None);
    assert_eq!(missing.code, 64);
    assert!(
        missing.stderr.contains("requires a directory"),
        "{}",
        missing.stderr
    );

    let extra = vantyx(&["new", "one", "two"], None);
    assert_eq!(extra.code, 64);
    assert!(
        extra.stderr.contains("exactly one directory"),
        "{}",
        extra.stderr
    );

    let unknown = vantyx(&["init", "--force"], None);
    assert_eq!(unknown.code, 64);
    assert!(
        unknown.stderr.contains("unknown init option"),
        "{}",
        unknown.stderr
    );
}

#[test]
fn project_manifest_rejects_escaping_entries_and_unknown_sections() {
    let directory = workspace("project-invalid");
    let project = directory.join("bad");
    fs::create_dir_all(project.join("src")).expect("src");
    fs::write(
        project.join("vantyx.toml"),
        "[project]\nname = \"bad\"\nentry = \"../outside.vtx\"\n",
    )
    .expect("manifest");
    let escaped = vantyx(&["run", project.to_str().expect("path")], None);
    assert_eq!(escaped.code, 1);
    assert!(
        escaped.stderr.contains("must not contain"),
        "{}",
        escaped.stderr
    );

    fs::write(
        project.join("vantyx.toml"),
        "[project]\nname = \"bad\"\n[dependencies]\nserde = \"1\"\n",
    )
    .expect("manifest");
    let registry = vantyx(&["check", project.to_str().expect("path")], None);
    assert_eq!(registry.code, 1);
    assert!(
        registry
            .stderr
            .contains("registry dependencies are not implemented"),
        "{}",
        registry.stderr
    );

    fs::write(
        project.join("vantyx.toml"),
        "[project]\nname = \"bad\"\n[workspace]\nmembers = [\"a\"]\n",
    )
    .expect("manifest");
    let unknown = vantyx(&["check", project.to_str().expect("path")], None);
    assert_eq!(unknown.code, 1);
    assert!(
        unknown.stderr.contains("unsupported section"),
        "{}",
        unknown.stderr
    );
}

#[cfg(unix)]
#[test]
fn project_build_uses_the_target_directory() {
    if Command::new("clang").arg("--version").output().is_err() {
        return;
    }
    let directory = workspace("project-build");
    let project = directory.join("app");
    assert_eq!(
        vantyx(&["init", project.to_str().expect("path")], None).code,
        0
    );
    let build = vantyx(&["build", project.to_str().expect("path")], None);
    assert_eq!(build.code, 0, "stderr: {}", build.stderr);
    let binary = project.join("target/app");
    assert!(binary.is_file(), "missing {}", binary.display());
    let output = Command::new(&binary).output().expect("run built project");
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8(output.stdout).expect("stdout"),
        "hello from app\n"
    );
}

#[cfg(not(unix))]
#[test]
fn project_build_is_rejected_on_non_unix() {
    let directory = workspace("project-build-non-unix");
    let project = directory.join("app");
    assert_eq!(
        vantyx(&["init", project.to_str().expect("path")], None).code,
        0
    );
    let build = vantyx(&["build", project.to_str().expect("path")], None);
    assert_eq!(build.code, 1, "stderr: {}", build.stderr);
    assert!(build.stderr.contains("error[E0401]"), "{}", build.stderr);
    assert!(build.stderr.contains("POSIX"), "{}", build.stderr);
    assert!(!project.join("target/app").exists());
}

#[test]
fn build_refuses_to_follow_an_output_symlink() {
    if Command::new("clang").arg("--version").output().is_err() {
        return;
    }
    let directory = workspace("build-symlink-output");
    let source = write_source(&directory, "app.vtx", "fn main():\n    print(\"hi\")\n");
    let victim = directory.join("victim.txt");
    fs::write(&victim, "ORIGINAL\n").expect("victim");
    let output = directory.join("out");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&victim, &output).expect("symlink");
    }
    #[cfg(not(unix))]
    {
        // Creating symlinks is not portable; the guard still applies to a
        // directory output, covered below.
        fs::create_dir(&output).expect("output directory");
    }

    let run = vantyx(
        &[
            "build",
            source.to_str().expect("source"),
            "-o",
            output.to_str().expect("output"),
        ],
        None,
    );
    #[cfg(unix)]
    {
        assert_eq!(run.code, 64, "stderr: {}", run.stderr);
        assert!(run.stderr.contains("symbolic link"), "{}", run.stderr);
        assert_eq!(fs::read_to_string(&victim).expect("victim"), "ORIGINAL\n");
    }
    #[cfg(not(unix))]
    {
        assert_eq!(run.code, 64, "stderr: {}", run.stderr);
        assert!(run.stderr.contains("directory"), "{}", run.stderr);
    }
}

#[test]
fn build_refuses_a_directory_output_path() {
    if Command::new("clang").arg("--version").output().is_err() {
        return;
    }
    let directory = workspace("build-directory-output");
    let source = write_source(&directory, "app.vtx", "fn main():\n    print(\"hi\")\n");
    let output = directory.join("out");
    fs::create_dir(&output).expect("output directory");
    let run = vantyx(
        &[
            "build",
            source.to_str().expect("source"),
            "-o",
            output.to_str().expect("output"),
        ],
        None,
    );
    assert_eq!(run.code, 64, "stderr: {}", run.stderr);
    assert!(run.stderr.contains("is a directory"), "{}", run.stderr);
}

fn write_project(directory: &Path) {
    fs::write(
        directory.join("vantyx.toml"),
        "[project]\nname = \"demo\"\nversion = \"0.1.0\"\nentry = \"src/main.vtx\"\n",
    )
    .expect("manifest");
    let source = directory.join("src");
    fs::create_dir_all(&source).expect("src directory");
    fs::write(source.join("main.vtx"), "fn main():\n    print(\"demo\")\n").expect("entry");
}

fn write_test(directory: &Path, name: &str, source: &str) -> PathBuf {
    let tests = directory.join("tests");
    fs::create_dir_all(&tests).expect("tests directory");
    let path = tests.join(name);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("test parent");
    }
    fs::write(&path, source).expect("test source");
    path
}

#[test]
fn test_command_isolates_tests_and_reports_failures() {
    let directory = workspace("test-run");
    write_project(&directory);
    write_test(
        &directory,
        "pass.vtx",
        "fn main():\n    print(\"passing output is captured\")\n    assert(1 + 1 == 2)\n",
    );
    write_test(
        &directory,
        "fail.vtx",
        "fn main():\n    print(\"before failure\")\n    assert(false)\n",
    );

    let run = vantyx(&["test", directory.to_str().expect("path")], None);
    assert_eq!(
        run.code, 1,
        "stdout: {}\nstderr: {}",
        run.stdout, run.stderr
    );
    assert!(
        run.stdout.contains("test pass.vtx ... ok"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.contains("test fail.vtx ... FAILED (exit 2)"),
        "{}",
        run.stdout
    );
    assert!(
        !run.stdout.contains("passing output is captured"),
        "passing test output leaked: {}",
        run.stdout
    );
    assert!(
        run.stdout.contains("--- fail.vtx stdout ---"),
        "{}",
        run.stdout
    );
    assert!(run.stdout.contains("before failure"), "{}", run.stdout);
    assert!(
        run.stdout
            .contains("test result: FAILED. 1 passed; 1 failed; 2 total"),
        "{}",
        run.stdout
    );
}

#[test]
fn test_command_runs_in_sorted_order_and_passes() {
    let directory = workspace("test-sorted");
    write_project(&directory);
    write_test(&directory, "b.vtx", "fn main():\n    assert(true)\n");
    write_test(&directory, "a.vtx", "fn main():\n    assert(true)\n");

    let run = vantyx(&["test", directory.to_str().expect("path")], None);
    assert_eq!(run.code, 0, "stderr: {}", run.stderr);
    let a = run.stdout.find("test a.vtx ... ok").expect("a result");
    let b = run.stdout.find("test b.vtx ... ok").expect("b result");
    assert!(a < b, "tests ran out of order: {}", run.stdout);
    assert!(
        run.stdout
            .contains("test result: ok. 2 passed; 0 failed; 2 total"),
        "{}",
        run.stdout
    );
}

#[test]
fn test_command_lists_filters_and_accepts_a_file() {
    let directory = workspace("test-list-filter");
    write_project(&directory);
    write_test(&directory, "pass.vtx", "fn main():\n    assert(true)\n");
    write_test(&directory, "fail.vtx", "fn main():\n    assert(false)\n");
    write_test(&directory, "other.vtx", "fn main():\n    assert(true)\n");
    let project = directory.to_str().expect("project");

    let list = vantyx(&["test", project, "--list"], None);
    assert_eq!(list.code, 0, "stderr: {}", list.stderr);
    assert!(list.stdout.contains("pass.vtx"), "{}", list.stdout);
    assert!(list.stdout.contains("fail.vtx"), "{}", list.stdout);
    assert!(list.stdout.contains("other.vtx"), "{}", list.stdout);
    assert!(
        !list.stdout.contains("FAILED") && !list.stdout.contains("test result"),
        "--list executed tests: {}",
        list.stdout
    );

    let filtered = vantyx(&["test", project, "--filter", "pass"], None);
    assert_eq!(filtered.code, 0, "stderr: {}", filtered.stderr);
    assert!(
        filtered
            .stdout
            .contains("test result: ok. 1 passed; 0 failed; 1 total"),
        "{}",
        filtered.stdout
    );
    assert!(!filtered.stdout.contains("fail.vtx"), "{}", filtered.stdout);

    let none = vantyx(&["test", project, "--filter", "missing"], None);
    assert_eq!(none.code, 0, "stderr: {}", none.stderr);
    assert!(none.stdout.contains("no tests found in"), "{}", none.stdout);

    let failing = write_test(&directory, "direct.vtx", "fn main():\n    assert(false)\n");
    let direct = vantyx(&["test", failing.to_str().expect("file")], None);
    assert_eq!(direct.code, 1);
    assert!(
        direct
            .stdout
            .contains("test direct.vtx ... FAILED (exit 2)"),
        "{}",
        direct.stdout
    );
}

#[test]
fn test_command_handles_missing_tests_and_missing_manifests() {
    let directory = workspace("test-empty");
    write_project(&directory);
    fs::create_dir_all(directory.join("tests")).expect("tests directory");
    let run = vantyx(&["test", directory.to_str().expect("path")], None);
    assert_eq!(run.code, 0, "stderr: {}", run.stderr);
    assert!(run.stdout.contains("no tests found in"), "{}", run.stdout);

    let no_directory = workspace("test-no-tests");
    write_project(&no_directory);
    let run = vantyx(&["test", no_directory.to_str().expect("path")], None);
    assert_eq!(run.code, 0, "stderr: {}", run.stderr);
    assert!(run.stdout.contains("does not exist"), "{}", run.stdout);

    let bare = workspace("test-no-manifest");
    let run = vantyx_in(&bare, &["test"], None);
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains("vantyx.toml"), "{}", run.stderr);

    let missing = bare.join("nope");
    let run = vantyx(&["test", missing.to_str().expect("path")], None);
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains("cannot read"), "{}", run.stderr);
}

#[test]
fn test_command_usage_errors_exit_64() {
    let directory = workspace("test-usage");
    write_project(&directory);
    let project = directory.to_str().expect("path");

    assert_eq!(
        vantyx(&["test", project, "--timeout", "nope"], None).code,
        64
    );
    assert_eq!(vantyx(&["test", project, "--timeout"], None).code, 64);
    assert_eq!(vantyx(&["test", project, "--filter"], None).code, 64);
    assert_eq!(vantyx(&["test", project, project], None).code, 64);
    assert_eq!(vantyx(&["test", project, "--unknown"], None).code, 64);
    assert_eq!(vantyx(&["clean", project, project], None).code, 64);
    assert_eq!(vantyx(&["clean", "--unknown"], None).code, 64);

    let help = vantyx(&["test", "--help"], None);
    assert_eq!(help.code, 0);
    assert!(help.stdout.contains("vantyx test"), "{}", help.stdout);
    let help = vantyx(&["clean", "--help"], None);
    assert_eq!(help.code, 0);
    assert!(help.stdout.contains("vantyx clean"), "{}", help.stdout);
}

#[test]
fn test_command_timeout_kills_a_hanging_test() {
    let directory = workspace("test-timeout");
    write_project(&directory);
    write_test(
        &directory,
        "hang.vtx",
        "fn main():\n    var count = 0\n    while true:\n        count = count + 1\n",
    );

    let run = vantyx(
        &["test", directory.to_str().expect("path"), "--timeout", "1"],
        None,
    );
    assert_eq!(
        run.code, 1,
        "stdout: {}\nstderr: {}",
        run.stdout, run.stderr
    );
    assert!(
        run.stdout.contains("test hang.vtx ... TIMED OUT after 1s"),
        "{}",
        run.stdout
    );
}

#[test]
fn clean_removes_only_the_project_target_directory() {
    let directory = workspace("clean");
    write_project(&directory);
    fs::create_dir_all(directory.join("target/nested")).expect("target");
    fs::write(directory.join("target/demo"), "binary").expect("artifact");
    fs::write(directory.join("target/nested/data"), "data").expect("nested artifact");
    let project = directory.to_str().expect("path");

    let run = vantyx(&["clean", project], None);
    assert_eq!(run.code, 0, "stderr: {}", run.stderr);
    assert!(run.stdout.contains("removed"), "{}", run.stdout);
    assert!(!directory.join("target").exists());
    assert!(directory.join("src/main.vtx").is_file());
    assert!(directory.join("vantyx.toml").is_file());

    let again = vantyx(&["clean", project], None);
    assert_eq!(again.code, 0, "stderr: {}", again.stderr);
    assert!(
        again.stdout.contains("nothing to clean"),
        "{}",
        again.stdout
    );
}

#[test]
fn clean_requires_a_manifest_and_refuses_a_target_file() {
    let directory = workspace("clean-refusals");
    let run = vantyx(&["clean", directory.to_str().expect("path")], None);
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains("vantyx.toml"), "{}", run.stderr);

    write_project(&directory);
    fs::write(directory.join("target"), "not a directory").expect("target file");
    let run = vantyx(&["clean", directory.to_str().expect("path")], None);
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains("not a directory"), "{}", run.stderr);
    assert!(directory.join("target").is_file());
}

#[cfg(unix)]
#[test]
fn clean_refuses_a_symlinked_target() {
    use std::os::unix::fs::symlink;

    let directory = workspace("clean-symlink");
    write_project(&directory);
    let outside = workspace("clean-symlink-outside");
    fs::write(outside.join("keep.txt"), "keep").expect("sentinel");
    symlink(&outside, directory.join("target")).expect("target link");

    let run = vantyx(&["clean", directory.to_str().expect("path")], None);
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains("symbolic link"), "{}", run.stderr);
    assert!(fs::symlink_metadata(directory.join("target")).is_ok());
    assert_eq!(
        fs::read_to_string(outside.join("keep.txt")).expect("sentinel"),
        "keep"
    );
}

// --- project dependencies: `vantyx project add` / `sync` (T-300-T-302) ---

/// Writes a project manifest and entry file without scaffolding output.
fn write_dependency_slot(directory: &Path, name: &str) -> PathBuf {
    let project = directory.join(name);
    fs::create_dir_all(project.join("src")).expect("src");
    fs::write(
        project.join("src/main.vtx"),
        "fn main():\n    print(\"hello\")\n",
    )
    .expect("entry");
    fs::write(
        project.join("vantyx.toml"),
        "[project]\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"src/main.vtx\"\n",
    )
    .expect("manifest");
    project
}

fn write_dependency(project: &Path, name: &str, path: &str, version: &str) {
    let dependency = project.join(path);
    fs::create_dir_all(dependency.join("src")).expect("dependency src");
    fs::write(
        dependency.join("src/main.vtx"),
        format!("fn main():\n    print(\"{name}\")\n"),
    )
    .expect("dependency entry");
    fs::write(
        dependency.join("vantyx.toml"),
        format!("[project]\nname = \"{name}\"\nversion = \"{version}\"\n"),
    )
    .expect("dependency manifest");
}

#[test]
fn project_add_and_sync_lock_local_dependencies() {
    let directory = workspace("project-add-sync");
    let project = write_dependency_slot(&directory, "app");
    write_dependency(&project, "greeter", "vendor/greeter", "0.2.0");

    let added = vantyx_in(
        &project,
        &["project", "add", "greeter", "--path", "vendor/greeter"],
        None,
    );
    assert_eq!(added.code, 0, "stderr: {}", added.stderr);
    assert!(
        added.stdout.contains("declared dependency `greeter`"),
        "{}",
        added.stdout
    );
    let manifest = fs::read_to_string(project.join("vantyx.toml")).expect("manifest");
    assert!(
        manifest.contains("greeter = { path = \"vendor/greeter\" }"),
        "{manifest}"
    );

    let synced = vantyx_in(&project, &["project", "sync"], None);
    assert_eq!(synced.code, 0, "stderr: {}", synced.stderr);
    assert!(
        synced
            .stdout
            .contains("greeter vendor/greeter @ 0.2.0 sha256:"),
        "{}",
        synced.stdout
    );
    assert!(
        synced.stdout.contains("wrote `vantyx.lock`"),
        "{}",
        synced.stdout
    );
    let lock = fs::read_to_string(project.join("vantyx.lock")).expect("lock");
    assert!(lock.contains("format = \"1\""), "{lock}");
    assert!(lock.contains("name = \"greeter\""), "{lock}");

    let check = vantyx_in(&project, &["project", "sync", "--check"], None);
    assert_eq!(check.code, 0, "stderr: {}", check.stderr);
    assert!(
        check.stdout.contains("lock is up to date"),
        "{}",
        check.stdout
    );

    fs::write(
        project.join("vendor/greeter/src/main.vtx"),
        "fn main():\n    print(\"tampered\")\n",
    )
    .expect("tamper");
    let drifted = vantyx_in(&project, &["project", "sync", "--check"], None);
    assert_eq!(drifted.code, 1);
    assert!(
        drifted.stderr.contains("content changed"),
        "{}",
        drifted.stderr
    );

    let resynced = vantyx_in(&project, &["project", "sync"], None);
    assert_eq!(resynced.code, 0, "stderr: {}", resynced.stderr);
    let rechecked = vantyx_in(&project, &["project", "sync", "--check"], None);
    assert_eq!(rechecked.code, 0, "stderr: {}", rechecked.stderr);
}

#[test]
fn project_add_rejects_unsafe_and_duplicate_declarations() {
    let directory = workspace("project-add-reject");
    let project = write_dependency_slot(&directory, "app");
    write_dependency(&project, "greeter", "vendor/greeter", "0.2.0");

    let first = vantyx_in(
        &project,
        &["project", "add", "greeter", "--path", "vendor/greeter"],
        None,
    );
    assert_eq!(first.code, 0, "stderr: {}", first.stderr);

    for arguments in [
        vec!["project", "add", "greeter", "--path", "../escape"],
        vec!["project", "add", "greeter", "--path", "/absolute"],
        vec!["project", "add", "greeter", "--path", "vendor/../../escape"],
        vec!["project", "add", "bad name", "--path", "vendor/greeter"],
        vec!["project", "add", "greeter", "--path", "vendor/other"],
    ] {
        let run = vantyx_in(&project, &arguments, None);
        assert_eq!(run.code, 1, "accepted {arguments:?}: {}", run.stdout);
        assert!(!project.join("vantyx.lock").exists());
    }
    let manifest = fs::read_to_string(project.join("vantyx.toml")).expect("manifest");
    assert_eq!(manifest.matches("[dependencies]").count(), 1, "{manifest}");
    assert_eq!(manifest.matches("greeter = {").count(), 1, "{manifest}");

    let missing_flag = vantyx_in(&project, &["project", "add", "greeter"], None);
    assert_eq!(missing_flag.code, 64, "{}", missing_flag.stderr);
}

#[test]
fn project_sync_reports_a_missing_dependency_directory() {
    let directory = workspace("project-sync-missing");
    let project = write_dependency_slot(&directory, "app");
    let added = vantyx_in(
        &project,
        &["project", "add", "greeter", "--path", "vendor/greeter"],
        None,
    );
    assert_eq!(added.code, 0, "stderr: {}", added.stderr);
    let synced = vantyx_in(&project, &["project", "sync"], None);
    assert_eq!(synced.code, 1);
    assert!(
        synced.stderr.contains("does not exist"),
        "{}",
        synced.stderr
    );
    assert!(!project.join("vantyx.lock").exists());
}

#[test]
fn project_sync_accepts_an_explicit_directory_and_usage_errors_exit_64() {
    let directory = workspace("project-sync-dir");
    let project = write_dependency_slot(&directory, "app");
    write_dependency(&project, "greeter", "vendor/greeter", "0.2.0");
    vantyx_in(
        &project,
        &["project", "add", "greeter", "--path", "vendor/greeter"],
        None,
    );

    let synced = vantyx(&["project", "sync", project.to_str().expect("path")], None);
    assert_eq!(synced.code, 0, "stderr: {}", synced.stderr);
    assert!(project.join("vantyx.lock").is_file());

    let empty = workspace("project-sync-empty");
    let missing = vantyx(&["project", "sync", empty.to_str().expect("path")], None);
    assert_eq!(missing.code, 1);
    assert!(missing.stderr.contains("vantyx.toml"), "{}", missing.stderr);

    for arguments in [
        vec!["project"],
        vec!["project", "bogus"],
        vec!["project", "sync", "--check", "a", "b"],
    ] {
        let run = vantyx(&arguments, None);
        assert_eq!(run.code, 64, "{arguments:?}");
    }
}
