//! File-based test runner and safe project cleaning.
//!
//! A test is a `.vtx` file that exits with status 0. Files are discovered under
//! a tests directory in byte-sorted order and run in separate processes, so
//! global state and output cannot leak between tests. This module does not
//! define a test syntax and does not download or generate tests; it runs
//! programs the user already has, with the user's privileges.

use std::ffi::OsStr;
use std::fs;
use std::fs::DirEntry;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::project;

/// Directory searched by `vantyx test` inside a project.
pub const TESTS_DIRECTORY: &str = "tests";
/// Directory removed by `vantyx clean` inside a project.
pub const TARGET_DIRECTORY: &str = "target";
/// Maximum number of test files discovered in one run.
pub const MAX_TEST_FILES: usize = 10_000;
/// Maximum directory depth walked from the tests root.
pub const MAX_TEST_DEPTH: usize = 64;
/// Bytes kept from each captured output stream.
pub const MAX_CAPTURE_BYTES: usize = 64 * 1024;
/// Default per-test timeout in seconds.
pub const DEFAULT_TIMEOUT_SECONDS: u64 = 60;

/// One discovered test file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestFile {
    /// Absolute path passed to `vantyx run`.
    pub path: PathBuf,
    /// Path relative to the tests root, using `/` separators.
    pub display: String,
}

/// The result of walking a tests root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Discovery {
    pub tests: Vec<TestFile>,
    /// Symbolic links skipped during the walk.
    pub skipped_links: usize,
}

/// How one test finished.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TestStatus {
    Passed,
    Failed { code: Option<i32> },
    TimedOut { seconds: u64 },
}

/// Captured result of one test.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestOutcome {
    pub test: TestFile,
    pub status: TestStatus,
    pub stdout: String,
    pub stderr: String,
}

/// What `clean_target` did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CleanOutcome {
    Removed { target: PathBuf },
    Missing { target: PathBuf },
}

/// Discovers test files under `root` with the default caps.
pub fn discover(root: &Path) -> Result<Discovery, String> {
    discover_with_limits(root, MAX_TEST_FILES, MAX_TEST_DEPTH)
}

/// Discovers test files under `root` with explicit caps.
///
/// A file root must end in `.vtx`. A directory root is walked recursively in
/// byte-sorted entry order; hidden entries and symbolic links are skipped.
pub fn discover_with_limits(
    root: &Path,
    max_files: usize,
    max_depth: usize,
) -> Result<Discovery, String> {
    if max_files == 0 {
        return Err("the test file cap must be at least 1".to_string());
    }
    let root = absolute(root)?;
    let metadata = fs::metadata(&root)
        .map_err(|error| format!("cannot read `{}`: {error}", root.display()))?;
    let mut discovery = Discovery {
        tests: Vec::new(),
        skipped_links: 0,
    };
    if metadata.is_file() {
        if !is_vtx(&root) {
            return Err(format!("test file `{}` must end in `.vtx`", root.display()));
        }
        discovery.tests.push(TestFile {
            display: file_name(&root),
            path: root,
        });
        return Ok(discovery);
    }
    if !metadata.is_dir() {
        return Err(format!("`{}` is not a file or directory", root.display()));
    }
    walk(&root, &root, 0, max_files, max_depth, &mut discovery)?;
    Ok(discovery)
}

/// Runs one test file in a child `vantyx run` process.
///
/// `timeout` bounds the child's lifetime; `None` waits indefinitely. Output is
/// drained on reader threads so a chatty test cannot block on a full pipe, and
/// each stream is truncated to [`MAX_CAPTURE_BYTES`].
pub fn run_one(
    executable: &Path,
    test: &TestFile,
    working_directory: &Path,
    timeout: Option<Duration>,
) -> Result<TestOutcome, String> {
    let mut command = Command::new(executable);
    command
        .arg("run")
        .arg(&test.path)
        .current_dir(working_directory)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|error| {
        format!(
            "cannot start `{}` for `{}`: {error}",
            executable.display(),
            test.display
        )
    })?;
    let stdout_pipe = child
        .stdout
        .take()
        .ok_or_else(|| "internal error: missing stdout pipe".to_string())?;
    let stderr_pipe = child
        .stderr
        .take()
        .ok_or_else(|| "internal error: missing stderr pipe".to_string())?;
    let stdout_reader = thread::spawn(move || read_bounded(stdout_pipe));
    let stderr_reader = thread::spawn(move || read_bounded(stderr_pipe));
    let (status, timed_out) = wait_for(&mut child, timeout)
        .map_err(|error| format!("cannot wait for `{}`: {error}", test.display))?;
    let stdout = stdout_reader
        .join()
        .map_err(|_| "the stdout reader panicked".to_string())?
        .map_err(|error| format!("cannot read stdout for `{}`: {error}", test.display))?;
    let stderr = stderr_reader
        .join()
        .map_err(|_| "the stderr reader panicked".to_string())?
        .map_err(|error| format!("cannot read stderr for `{}`: {error}", test.display))?;
    let status = if timed_out {
        TestStatus::TimedOut {
            seconds: timeout.map_or(0, |limit| limit.as_secs()),
        }
    } else if status.success() {
        TestStatus::Passed
    } else {
        TestStatus::Failed {
            code: status.code(),
        }
    };
    Ok(TestOutcome {
        test: test.clone(),
        status,
        stdout,
        stderr,
    })
}

/// Removes `target/` from a project directory after validating the manifest.
///
/// The target must be a real directory. A symbolic link or a regular file is
/// refused rather than followed or truncated.
pub fn clean_target(directory: &Path) -> Result<CleanOutcome, String> {
    let directory = fs::canonicalize(directory)
        .map_err(|error| format!("cannot resolve `{}`: {error}", directory.display()))?;
    if !directory.is_dir() {
        return Err(format!("`{}` is not a directory", directory.display()));
    }
    project::discover(&directory)?;
    let target = directory.join(TARGET_DIRECTORY);
    let metadata = match fs::symlink_metadata(&target) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(CleanOutcome::Missing { target });
        }
        Err(error) => return Err(format!("cannot inspect `{}`: {error}", target.display())),
    };
    let file_type = metadata.file_type();
    if file_type.is_symlink() {
        return Err(format!(
            "refusing to remove `{}`: it is a symbolic link",
            target.display()
        ));
    }
    if !file_type.is_dir() {
        return Err(format!(
            "refusing to remove `{}`: it is not a directory",
            target.display()
        ));
    }
    fs::remove_dir_all(&target)
        .map_err(|error| format!("cannot remove `{}`: {error}", target.display()))?;
    Ok(CleanOutcome::Removed { target })
}

fn absolute(path: &Path) -> Result<PathBuf, String> {
    if path.is_absolute() {
        return Ok(path.to_path_buf());
    }
    std::env::current_dir()
        .map(|current| current.join(path))
        .map_err(|error| format!("cannot resolve the current directory: {error}"))
}

fn walk(
    root: &Path,
    directory: &Path,
    depth: usize,
    max_files: usize,
    max_depth: usize,
    discovery: &mut Discovery,
) -> Result<(), String> {
    if depth > max_depth {
        return Err(format!(
            "tests directory `{}` exceeds the depth limit of {max_depth}",
            directory.display()
        ));
    }
    let mut entries = fs::read_dir(directory)
        .map_err(|error| format!("cannot read `{}`: {error}", directory.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("cannot read `{}`: {error}", directory.display()))?;
    entries.sort_by_key(DirEntry::file_name);
    for entry in entries {
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|error| format!("cannot inspect `{}`: {error}", path.display()))?;
        if file_type.is_symlink() {
            discovery.skipped_links += 1;
            continue;
        }
        if file_type.is_dir() {
            walk(root, &path, depth + 1, max_files, max_depth, discovery)?;
        } else if file_type.is_file() && is_vtx(&path) {
            if discovery.tests.len() >= max_files {
                return Err(format!(
                    "more than {max_files} test files under `{}`",
                    root.display()
                ));
            }
            discovery.tests.push(TestFile {
                display: display_path(root, &path),
                path,
            });
        }
    }
    Ok(())
}

fn is_vtx(path: &Path) -> bool {
    path.extension().and_then(OsStr::to_str) == Some("vtx")
}

fn display_path(root: &Path, path: &Path) -> String {
    let relative = path.strip_prefix(root).unwrap_or(path);
    let parts: Vec<String> = relative
        .components()
        .map(|component| component.as_os_str().to_string_lossy().into_owned())
        .collect();
    if parts.is_empty() {
        file_name(path)
    } else {
        parts.join("/")
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn wait_for(child: &mut Child, timeout: Option<Duration>) -> io::Result<(ExitStatus, bool)> {
    let Some(limit) = timeout else {
        return child.wait().map(|status| (status, false));
    };
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok((status, false));
        }
        if start.elapsed() >= limit {
            let _ = child.kill();
            let status = child.wait()?;
            return Ok((status, true));
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn read_bounded(mut reader: impl Read) -> io::Result<String> {
    let mut kept = Vec::new();
    let mut buffer = [0u8; 8192];
    let mut truncated = false;
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        if kept.len() < MAX_CAPTURE_BYTES {
            let room = MAX_CAPTURE_BYTES - kept.len();
            let take = room.min(read);
            kept.extend_from_slice(&buffer[..take]);
            truncated |= take < read;
        } else {
            truncated = true;
        }
    }
    let mut text = String::from_utf8_lossy(&kept).into_owned();
    if truncated {
        text.push_str("\n... output truncated ...\n");
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn workspace(name: &str) -> PathBuf {
        let directory = std::env::temp_dir().join(format!(
            "vantyx-test-runner-{}-{}-{name}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).expect("create workspace");
        directory
    }

    fn write(path: &Path, text: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(path, text).expect("write file");
    }

    fn manifest(directory: &Path) {
        write(
            &directory.join(project::MANIFEST_NAME),
            "[project]\nname = \"demo\"\n",
        );
    }

    #[test]
    fn discovers_vtx_files_in_sorted_order() {
        let root = workspace("discover");
        write(&root.join("b.vtx"), "");
        write(&root.join("a.vtx"), "");
        write(&root.join("notes.txt"), "");
        write(&root.join("nested/c.vtx"), "");
        write(&root.join(".hidden.vtx"), "");
        write(&root.join(".git/ignored.vtx"), "");

        let discovery = discover(&root).expect("discover");
        let displays: Vec<&str> = discovery
            .tests
            .iter()
            .map(|test| test.display.as_str())
            .collect();
        assert_eq!(displays, ["a.vtx", "b.vtx", "nested/c.vtx"]);
        assert_eq!(discovery.skipped_links, 0);
        assert!(discovery.tests.iter().all(|test| test.path.is_absolute()));
    }

    #[test]
    fn accepts_a_single_file_root() {
        let root = workspace("single");
        let file = root.join("only.vtx");
        write(&file, "");

        let discovery = discover(&file).expect("discover");
        assert_eq!(discovery.tests.len(), 1);
        assert_eq!(discovery.tests[0].display, "only.vtx");
        assert_eq!(discovery.tests[0].path, file);
    }

    #[test]
    fn rejects_a_non_vtx_single_file() {
        let root = workspace("single-text");
        let file = root.join("notes.txt");
        write(&file, "");
        let error = discover(&file).expect_err("must reject");
        assert!(error.contains("must end in `.vtx`"), "{error}");
    }

    #[test]
    fn enforces_depth_and_file_caps() {
        let root = workspace("caps");
        write(&root.join("a/b/c/deep.vtx"), "");
        assert!(discover_with_limits(&root, 10, 2).is_err());
        assert!(discover_with_limits(&root, 10, 3).is_ok());

        let flat = workspace("file-cap");
        write(&flat.join("a.vtx"), "");
        write(&flat.join("b.vtx"), "");
        write(&flat.join("c.vtx"), "");
        assert!(discover_with_limits(&flat, 2, 10).is_err());
        let discovery = discover_with_limits(&flat, 3, 10).expect("exact cap");
        assert_eq!(discovery.tests.len(), 3);
    }

    #[cfg(unix)]
    #[test]
    fn skips_symbolic_links() {
        use std::os::unix::fs::symlink;

        let root = workspace("links");
        write(&root.join("real.vtx"), "");
        fs::create_dir_all(root.join("empty")).expect("empty directory");
        symlink(root.join("real.vtx"), root.join("linked.vtx")).expect("file link");
        symlink(root.join("empty"), root.join("linked-dir")).expect("directory link");

        let discovery = discover(&root).expect("discover");
        assert_eq!(discovery.tests.len(), 1);
        assert_eq!(discovery.tests[0].display, "real.vtx");
        assert_eq!(discovery.skipped_links, 2);
    }

    #[test]
    fn read_bounded_marks_truncation() {
        let data = vec![b'a'; MAX_CAPTURE_BYTES + 10];
        let text = read_bounded(&data[..]).expect("read");
        assert!(text.ends_with("... output truncated ...\n"));
        assert_eq!(
            text.len(),
            MAX_CAPTURE_BYTES + "\n... output truncated ...\n".len()
        );
    }

    #[test]
    fn run_one_reports_a_spawn_failure() {
        let root = workspace("spawn");
        let test = TestFile {
            path: root.join("only.vtx"),
            display: "only.vtx".to_string(),
        };
        let error = run_one(Path::new("/definitely/not/vantyx"), &test, &root, None)
            .expect_err("must fail");
        assert!(error.contains("cannot start"), "{error}");
    }

    #[test]
    fn clean_removes_only_the_target_directory() {
        let root = workspace("clean");
        manifest(&root);
        write(&root.join("target/demo"), "binary");
        write(&root.join("target/nested/data"), "data");
        write(&root.join("src/main.vtx"), "fn main():\n    print(1)\n");

        let outcome = clean_target(&root).expect("clean");
        assert!(matches!(outcome, CleanOutcome::Removed { .. }));
        assert!(!root.join("target").exists());
        assert!(root.join("src/main.vtx").is_file());
    }

    #[test]
    fn clean_reports_a_missing_target() {
        let root = workspace("clean-missing");
        manifest(&root);
        let outcome = clean_target(&root).expect("clean");
        assert!(matches!(outcome, CleanOutcome::Missing { .. }));
    }

    #[test]
    fn clean_requires_a_manifest() {
        let root = workspace("clean-no-manifest");
        write(&root.join("target/demo"), "binary");
        let error = clean_target(&root).expect_err("must refuse");
        assert!(error.contains(project::MANIFEST_NAME), "{error}");
        assert!(root.join("target/demo").is_file());
    }

    #[test]
    fn clean_refuses_a_target_file() {
        let root = workspace("clean-file");
        manifest(&root);
        write(&root.join("target"), "not a directory");
        let error = clean_target(&root).expect_err("must refuse");
        assert!(error.contains("not a directory"), "{error}");
        assert!(root.join("target").is_file());
    }

    #[cfg(unix)]
    #[test]
    fn clean_refuses_a_symlinked_target() {
        use std::os::unix::fs::symlink;

        let root = workspace("clean-link");
        manifest(&root);
        let outside = workspace("clean-link-outside");
        write(&outside.join("keep.txt"), "keep");
        symlink(&outside, root.join("target")).expect("target link");

        let error = clean_target(&root).expect_err("must refuse");
        assert!(error.contains("symbolic link"), "{error}");
        assert!(fs::symlink_metadata(root.join("target")).is_ok());
        assert_eq!(
            fs::read_to_string(outside.join("keep.txt")).expect("sentinel"),
            "keep"
        );
    }
}
