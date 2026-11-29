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
    let mut command = Command::new(env!("CARGO_BIN_EXE_vantyx"));
    command
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("TMPDIR", test_root())
        .env("TMP", test_root())
        .env("TEMP", test_root());
    let mut child = command.spawn().expect("spawn vantyx");
    {
        let mut input = child.stdin.take().expect("child stdin");
        if let Some(text) = stdin {
            input.write_all(text.as_bytes()).expect("write stdin");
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
        assert!(help.stdout.contains("no dependencies"), "{}", help.stdout);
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
    let unsupported = vantyx(&["check", project.to_str().expect("path")], None);
    assert_eq!(unsupported.code, 1);
    assert!(
        unsupported.stderr.contains("unsupported section"),
        "{}",
        unsupported.stderr
    );
}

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
