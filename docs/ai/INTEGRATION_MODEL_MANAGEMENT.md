# Integration proposal: model management and cache

Date: 2026-11-28
Owner: Agent 02 (AI platform, providers, agents, tools, RAG)
Status: implemented and verified in AI-owned files. Protected status files are
untouched and need the edits in §5. This proposal is independent of the
streaming, retrieval-filter, and grounded-answer proposals.

## 1. What changed

`vantyx ai inspect` could describe a local GGUF or Safetensors file, but there
was no supported way to place a model in a cache, prove its integrity later, or
remove it safely. The AI roadmap listed `pull`/`remove` as open and required
checksums and provenance first.

The host now exposes an explicit, manifest-driven model cache:

- `vantyx ai pull <manifest.json>` downloads every declared file over the
  bounded HTTP transport, verifies the exact byte count and SHA-256, inspects
  the model format, writes an installed manifest with provenance, and installs
  the entry with one atomic directory rename.
- `vantyx ai verify --cache <dir> --name <name>` re-hashes an installed entry
  offline and reports every mismatch.
- `vantyx ai remove --cache <dir> --name <name>` deletes only an entry that has
  a valid installed manifest and is a direct, non-symbolic-link child of the
  cache root.

No model file is executed, no archive is extracted, and no download starts
without an explicit manifest. The default total cap is 32 GiB and the hard cap
is 64 GiB.

## 2. Semantics implemented

- A pull manifest uses schema `vantyx.model-manifest.v1`. Unknown fields,
  duplicate paths, missing fields, wrong types, and unsupported schemas are
  rejected before any network activity.
- `name` is 1–64 bytes of ASCII letters, digits, `.`, `_`, and `-`, and must not
  start with `.`. `license` is required and displayed, not interpreted.
  `source` is a required absolute `http(s)` URL.
- Each file path is a relative slash-separated path of at most four components
  and 256 bytes. Empty, `.`, `..`, absolute, backslash, NUL, and non-model
  extensions are rejected. Only `.gguf` and `.safetensors` are accepted.
- Each file declares a positive byte count and exactly 64 hexadecimal SHA-256
  characters. The SHA-256 is normalized to lowercase.
- A file URL must be absolute `http(s)`, at most 2,048 bytes, and free of
  credentials, fragments, whitespace, and control characters.
- Loopback HTTP is allowed without a flag. Remote HTTPS requires
  `--allow-network` or `VANTYX_AI_ALLOW_NETWORK=1`. Plaintext HTTP to a
  non-loopback host is always refused. Redirects are not followed.
- Downloads are sequential. The response must be `200`; the body is hashed
  while it streams and aborts as soon as the declared size or the configured
  total cap is exceeded. No retry and no resume.
- The downloaded file must pass the offline GGUF/Safetensors inspector, and the
  inspected format must match the file extension. Safetensors shard indexes are
  not accepted by `pull`.
- Files are written with `0600` permissions on Unix into a private staging
  directory under the cache root. The installed manifest is written, then the
  directory is renamed to `<cache>/<name>`. A failure removes the staging
  directory.
- `verify` reads only the cache. It reports missing files, symbolic links,
  non-regular files, size changes, and SHA-256 mismatches without failing the
  command; the CLI exits `1` when any file is not intact.
- `remove` refuses symbolic-link entries, non-directories, and directories
  without a valid installed manifest whose name matches the requested name.
- The cache root is canonicalized. Installed names are single components, so an
  entry cannot escape the root through a name or a manifest path.

## 3. Implementation

| File | Change |
| --- | --- |
| `src/ai/model_store.rs` | Manifest parsing/validation, bounded download, streaming SHA-256, format inspection, atomic install, offline verify, validated remove, seven unit tests |
| `src/ai/provider.rs` | New `AI_E_INTEGRITY` error code for size/digest/format mismatches |
| `src/ai/mod.rs` | Module registration and public re-exports |
| `src/ai_cli.rs` | `pull`, `verify`, `remove`, `--cache`, `--name`, `--max-bytes`, cache-directory resolution, JSON output, `AI_E_INTEGRITY` help |
| `tests/ai.rs` | Loopback fixture and three CLI integration tests covering install/verify/tamper/remove, digest and size failures, format mismatch, traversal, network opt-in, and overwrite refusal |
| `docs/ai/MODEL_MANAGEMENT.md` | User-facing manifest, cache, limits, and security contract |
| `docs/ai/AI_ARCHITECTURE.md` | Module map, model-cache path, and status |
| `docs/ai/AI_ROADMAP.md` | Roadmap item and phase status |
| `docs/ai/AI_SECURITY.md` | Threat row and controls |

No dependency was added. No core, shared, or protected file was modified.

## 4. Verification

Run on 2026-11-28 on the AI branch working tree:

```text
cargo fmt --check --all                          clean
cargo clippy --all-targets -- -D warnings        clean
cargo test                                       904 passed, 0 failed
  514 library unit + 16 CLI unit + 63 AI integration
  + 145 e2e + 166 native
```

New tests:

- `src/ai/model_store.rs::manifest_accepts_a_valid_model`
- `src/ai/model_store.rs::manifest_rejects_path_traversal_and_bad_hashes`
- `src/ai/model_store.rs::manifest_rejects_duplicates_and_unknown_fields`
- `src/ai/model_store.rs::manifest_rejects_oversized_and_unsupported_files`
- `src/ai/model_store.rs::installed_manifest_round_trips_and_rejects_symlinks`
- `src/ai/model_store.rs::verify_detects_tampering_and_remove_is_validated`
- `src/ai/model_store.rs::names_and_paths_are_single_safe_components`
- `tests/ai.rs::model_pull_installs_verifies_and_removes_a_checksummed_entry`
- `tests/ai.rs::model_pull_rejects_integrity_failures_and_leaves_no_entry`
- `tests/ai.rs::model_pull_rejects_unsafe_manifests_and_remote_opt_in`

No public model was downloaded and no model file was executed. The loopback
tests use the existing tiny GGUF and Safetensors fixtures.

## 5. Required edits to protected files

These edits are required by repository rule 4 (behavior changes update
`TASKS.md` and `PROJECT_STATUS.md`). They are **not applied** here. Task ID
`T-132` is proposed; if Agent 01 or another AI proposal claims it first,
renumber this entry. The status files may have advanced since this proposal;
apply the intent against their current text.

### 5.1 `TASKS.md` — append after the current last task entry

```markdown
### T-132 — Integrity-checked model cache
- Priority: P1 (AI-2 model management)
- Status: VERIFIED locally on 2026-11-28; commit pending; CI pending
- Description: `inspect` could describe a local GGUF or Safetensors file, but there was no supported way to install a model into a cache, prove its integrity later, or remove it safely. The AI roadmap required checksums and provenance before any download.
- Acceptance: An explicit manifest with a source, license, and a byte size plus SHA-256 for every file; bounded streaming downloads with a default 32 GiB and hard 64 GiB cap; safe cache names and relative model paths; loopback HTTP by default and remote HTTPS only with opt-in; format inspection that matches the file extension; atomic installation; offline verification; validated removal; no model execution, archive extraction, implicit download, or automatic model selection.
- Dependencies: ADR-0015, T-090 (offline model inspection).
- Implementation: `src/ai/model_store.rs` adds strict manifest parsing and validation, `PullOptions`/`PullOutcome`, bounded HTTP download with streaming SHA-256 and exact byte checks, GGUF/Safetensors inspection, a private staging directory, atomic rename, installed-manifest persistence, offline `verify`, and validated `remove`; `src/ai/provider.rs` adds `AI_E_INTEGRITY`; `src/ai/mod.rs` re-exports the API; `src/ai_cli.rs` adds `pull`, `verify`, `remove`, `--cache`, `--name`, and `--max-bytes`, resolves `VANTYX_AI_MODEL_CACHE`/`XDG_CACHE_HOME`/`HOME`, and prints JSON.
- Tests: 7 library unit tests and 3 offline CLI integration tests using a loopback server and the existing tiny model fixtures.
- Verification: 2026-11-28 — `cargo fmt --check --all` and `cargo clippy --all-targets -- -D warnings` clean; `cargo test` = 904 passed (514 library unit + 16 CLI unit + 63 AI integration + 145 e2e + 166 native, 0 failed).
- Scope limits: The manifest is trusted input; SHA-256 is not a signature. No archive extraction, tokenizer/config JSON installation, sharded GGUF discovery, resume, mirror fallback, concurrency, progress bar, signature verification, malware scanning, license enforcement, or inference-server registration. `verify` checks only files listed in the installed manifest and does not re-run format inspection; extra files are ignored. A failed or interrupted process can leave a hidden `.tmp-*` staging directory. No public model was downloaded and no model file was executed in this environment.
```

### 5.2 `PROJECT_STATUS.md`

(a) In the Phase 6 paragraph (currently line 19), after the description of the
AI host foundation, add:

```text
An explicit manifest-driven model cache (`pull`, `verify`, `remove`) verifies
SHA-256 and exact byte sizes, inspects GGUF/Safetensors headers, installs
atomically, and never executes or extracts a downloaded file.
```

(b) In the "Last verification" paragraph, update the test-count sentence to the
current full-gate total and append:

```text
T-132 adds an opt-in model cache: `vantyx ai pull` requires a strict manifest
with a source, license, and per-file byte size plus SHA-256; downloads stream
over the bounded HTTP transport under a 32 GiB default / 64 GiB hard cap,
abort on size or digest mismatch, require a GGUF/Safetensors format that matches
the extension, and install by atomic rename. `verify` re-hashes an entry
offline; `remove` deletes only a validated cache entry and refuses symbolic
links. The AI delta is 7 library unit tests and 3 offline CLI integration tests;
no public model was downloaded or executed.
```

### 5.3 `README.md`

Replace the known-gap phrase:

```text
no constrained decoding/model manager/keyring
```

with:

```text
no constrained decoding or keyring; an explicit checksum-verified model cache
ships without signature verification or inference-server integration
```

If the known-gap sentence changes upstream, keep the distinction: model
installation now exists, but signatures, license enforcement, and server
registration do not.

### 5.4 `ROADMAP.md`

Replace the model-management line:

```markdown
- Model management: manifests, downloads, checksums, cache
```

with:

```markdown
- Model management: manifests, opt-in checksum-verified downloads, offline
  verification, and validated cache removal ship; signatures, license
  enforcement, and inference-server registration remain open
```

### 5.5 `AGENTS.md`

In the AI host support paragraph, replace:

```text
no constrained decoding/model manager/keyring
```

with:

```text
no constrained decoding or keyring; the model cache is explicit and
checksum-verified but has no signature verification or server integration
```

No other AGENTS.md edit is required. The known-gaps list should not claim that
model downloads are absent after T-132 lands.

## 6. Commit

Suggested commit message:

```text
feat(ai): add an integrity-checked model cache
```

## 7. Coordination notes

- All implementation changes are confined to `src/ai/**`, `src/ai_cli.rs`,
  `tests/ai.rs`, and `docs/ai/**`.
- The new API is additive. `AI_E_INTEGRITY` is a new error code; no existing
  code path changes behavior.
- The default cache is `$VANTYX_AI_MODEL_CACHE`, then
  `$XDG_CACHE_HOME/vantyx/models`, then `$HOME/.cache/vantyx/models`.
- Task ID `T-132` is a proposal. Renumber without changing the content if the
  integration coordinator assigns a different ID.
