# Security Audit — 2026-11-28

Scope: Vantyx v0.1 CLI tooling, formatter, project scaffolding, build output
handling, REPL history, module loading, recursive copy, and the AI HTTPS
transport. Method: source review of the owned and read-only boundaries,
targeted local reproductions on Linux, the full test suite, and comparison
with the prior audit ([2026-11-22](security-audit-2026-11-22.md)).

This audit does not claim that Vantyx is sandboxed, memory-safe, or
production-ready. The interpreter is the semantic oracle; a local user who can
modify source files or the compiler environment is outside the threat model.

## Summary

| ID | Severity | Finding | Status |
| --- | --- | --- | --- |
| A-013 | Medium | `build -o` followed an existing symbolic link and let the C compiler overwrite the link target | Fixed in `src/main.rs`; regression test |
| A-014 | Medium | Destructive recursive-removal root guard only understands `/`; Windows drive and UNC roots and `\`-separated `.`/`..` are not refused | Open, core-owned (`src/fs_safety.rs`, `src/codegen_c.rs`); report only |
| A-015 | Medium | `copy_dir_all` checks a source entry's type and then opens it, and `copy_file` opens the destination with truncation; a local attacker with write access to the copied tree can race a symlink and read or overwrite another file | Open, core-owned (`src/copy_tree.rs`); report only |
| A-016 | Medium | HTTPS request headers, including `Authorization: Bearer …`, are passed to `curl` in its argv and are visible to other local users through the process list | Open, AI-owned (`src/ai/http.rs`); report only |
| A-017 | Low | `fmt --write` is atomic on Unix but falls back to a direct write on other platforms; a failed write can leave a partial file | Accepted, documented |
| A-018 | Low | CI uses version tags for `actions/checkout` rather than immutable commit SHAs | Fixed in `.github/workflows/ci.yml`; pinned to commit SHA `3d3c42e5aac5ba805825da76410c181273ba90b1` (v7) |
| A-019 | Low | `VANTYX_HISTORY` is appended and truncated through a symbolic link, and its permissions are forced to 0600 | Accepted, documented; the path is user-controlled |
| A-020 | Info | Module loading canonicalizes before reading; a file swap between the check and the read is a race, but the result is only parsed source | Accepted |
| A-021 | Info | `curl` honors proxy environment variables, and `VANTYX_CC` names a trusted compiler | Documented trust boundary |
| A-022 | Info | Project manifests are a strict subset of TOML and reject dependencies, scripts, and unknown keys | Verified by tests |

## A-013 — `build -o` followed an output symlink (Medium, fixed)

**Reproduction (before the fix):**

```sh
printf 'ORIGINAL\n' > victim.txt
ln -s victim.txt out
vantyx build app.vtx -o out
head -c 4 victim.txt   # ELF magic; the source file was replaced
```

`build_file` passed `-o <output>` to the C compiler after checking only that
the output was not the entry or a loaded module. `clang` opens the output for
writing and follows a symbolic link, so a scripted build into a shared
directory could clobber an unrelated file the user can write.

**Fix:** before invoking the compiler, `fs::symlink_metadata` refuses an
existing symbolic link and a directory with exit `64`. The check is in
`src/main.rs` and is covered by
`tests/tooling.rs::build_refuses_to_follow_an_output_symlink` and
`build_refuses_a_directory_output_path`. The residual check-then-exec race is
acknowledged: the compiler still opens the path itself. A future fix can
compile to a same-directory temporary and rename, which would remove the race
on Unix.

## A-014 — Windows destructive-root guard (Medium, open, core-owned)

`fs_safety::refused_removal_root` trims only `/` and splits only on `/`:

```rust
let trimmed = path.trim_end_matches('/');
let name = trimmed.rsplit('/').next().unwrap_or(trimmed);
if name == "." || name == ".." { ... }
```

On Windows, `remove_dir_all("C:\\")`, `remove_dir_all("C:\\Windows\\..")`,
and `remove_dir_all("\\\\server\\share")` are not classified as roots because
the final component contains a backslash or a drive prefix. The native helper
`vantyx_remove_root_refusal` in `src/codegen_c.rs` has the same `/`-only
logic. The intended guard is therefore platform-dependent.

**Impact:** a Windows program can recursively remove far more than intended.
The operation still fails at the filesystem layer for a locked root, but the
language-level refusal is absent. `remove_dir_all` is already documented as
powerful and unconfirmed.

**Suggested fix (core owner):** classify roots with `std::path::Path`
components rather than string splitting, and treat `Component::Prefix` and
`Component::RootDir` as a filesystem root. Mirror the rule in the C helper or
document the guard as POSIX-only. Add Windows-gated tests; the current tests
cover only `/`, `//`, `.`, and `..`.

## A-015 — Recursive-copy symlink race (Medium, open, core-owned)

`copy_dir_all_with_limits` checks the target does not exist and canonicalizes
the parent, then calls `fs::create_dir(target)`. `create_dir` fails if a racing
attacker creates a file or link at that name, so the target itself is not
silently followed. The deeper race is in `copy_directory`:

```rust
let file_type = entry.file_type()?;   // lstat-like check
if file_type.is_symlink() { return Err(...); }
...
copy_file(&child_source, &child_target)?;
```

`copy_file` calls `fs::File::open(source)` and `fs::File::create(target)`,
both of which follow symbolic links. An attacker who can write to the source
tree while it is being copied can replace a regular file with a symlink after
`file_type()` and before `open`, causing the process to copy the contents of a
file it can read. On the destination side, if the destination parent is
attacker-writable, replacing a not-yet-created target with a symlink makes
`File::create` truncate the link target.

**Impact:** local information disclosure or truncation of a file the Vantyx
process can access. It requires a concurrent local attacker with write access
to the source or destination tree; it is not a remote vulnerability.

**Suggested fix (core owner):** open with `O_NOFOLLOW` on Unix
(`OpenOptionsExt::custom_flags(libc::O_NOFOLLOW)` is not available without
libc; the project can use `std::os::unix::fs::OpenOptionsExt` plus a raw
constant or compare `symlink_metadata` immediately before and after opening),
and create the destination with `create_new` where a new name is expected.
Document that the walker is not atomic against a concurrent writer.

## A-016 — HTTPS headers visible in `curl` argv (Medium, open, AI-owned)

`send_curl` and `stream_curl` build a command line like:

```text
curl ... --header "Authorization: Bearer sk-..." https://api.example/v1/chat
```

On Linux, `/proc/<pid>/cmdline` is world-readable by default, so another local
user can read the API key while the request is running. Shell history and
process accounting can also retain it. The AI host correctly reads the key
from an environment variable rather than a flag, and redacts it from errors,
but the transport then re-exposes it in argv.

**Suggested fix (AI owner):** write headers to a 0600 temporary file and use
`curl --header @file` (curl 7.55+), or a 0600 `--config` file. Remove the file
after the child exits, including on timeout and spawn failure. Alternatively
use a transport that keeps headers in-process; that would require a dependency
and an ADR under the zero-dependency policy.

## A-017 — Non-Unix `fmt --write` (Low, accepted)

On Unix, `write_formatted_file` creates a same-directory temporary with
`create_new`, copies the original mode, and renames over the target. On other
platforms it creates the same temporary, then calls `fs::write(target)`, which
is not atomic. A failure can leave a partially written source file, and the
temporary is removed afterward. The formatter refuses symlinks and
non-regular files first. This is a documented platform limitation; a future
change can use `ReplaceFileW` or a rename with a retry.

## A-018 — CI action pinning (Low, fixed)

`.github/workflows/ci.yml` used `actions/checkout@v7`, a mutable major-version
tag. A compromised or retargeted tag would run third-party code with the
workflow token. The workflow already declares `permissions: contents: read`.
**Fixed 2026-11-29:** all three checkout steps are pinned to the full commit
SHA `3d3c42e5aac5ba805825da76410c181273ba90b1` (tag `v7`, resolved with
`git ls-remote`). The version is kept as a comment for review. A future update
should change the SHA and comment together.

## A-019 — REPL history follows links (Low, accepted)

`append_history` and `save_history` open `$VANTYX_HISTORY` or
`$HOME/.vtx_history` with create/append/truncate and then force mode 0600.
They follow a symbolic link at that path. An attacker who can create files in
the user's home directory can redirect the append or chmod. That attacker
already controls a directory the user trusts, so this is a low-severity
hardening item, not a boundary bypass. The history is plain text and can
contain secrets; `VANTYX_HISTORY=off` disables it.

## Verified properties

- **No new dependencies.** `src/fmt.rs`, `src/project.rs`, and the expanded
  linter use only `std`. The Cargo manifest still has no third-party crates.
- **No `unsafe` in new code.** The formatter, project module, linter changes,
  and CLI paths contain no `unsafe` block.
- **Formatter file writes** use `create_new`, mode 0600 on Unix, preserve the
  original permission bits, refuse symbolic links and non-regular files, and
  clean up the temporary on failure. The target path is not passed through a
  shell.
- **Generated C temporary** uses `create_new`, mode 0600, a bounded retry, and
  removes the file on compiler success or spawn failure. A failed compilation
  deliberately retains the generated C for diagnosis; the path is printed.
- **Module confinement** canonicalizes the entry, the entry directory, and
  every import, and rejects a canonical import outside the entry directory.
  This catches `..` and symbolic-link escapes. A swap between canonicalization
  and read is a race, but the result is parsed as Vantyx source, not executed
  as a command.
- **AI header validation** rejects CR/LF injection, overlong values, and
  transport-managed headers; remote plaintext HTTP is refused; HTTPS uses
  `--proto =https`, `--proto-redir =https`, and no redirects; response sizes
  are bounded.
- **AI temporary stderr** uses `create_new`, mode 0600, and is removed after
  the child exits or is killed.
- **Project manifests** reject `[dependencies]`, unknown keys, absolute or
  escaping entry paths, and invalid names/versions; scaffolding uses
  `create_new` and never overwrites.
- **Parser limits** (expression, AST, block, type, and interpolation depth)
  remain in place; the fuzz smoke and differential fuzzer cover malformed and
  generated input.

## Prioritized remediation

1. **A-014** — Windows destructive-root classification (core owner).
2. **A-015** — symlink-race-safe copy open/create (core owner).
3. **A-016** — keep HTTPS headers out of `curl` argv (AI owner).
4. **A-013 residual** — compile to a temporary output and rename (tooling).
5. **A-018** — fixed: CI actions are pinned to a commit SHA (tooling/release).
6. **A-017/A-019** — document or harden non-Unix replacement and history
   links.

No finding in this audit demonstrates remote code execution, compiler memory
unsafety, or a bypass of the module path confinement as written. Untrusted
Vantyx programs still require OS-level isolation.
