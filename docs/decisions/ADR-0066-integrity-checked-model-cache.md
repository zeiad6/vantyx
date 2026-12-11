# ADR-0066: Integrity-checked model cache

- Status: Accepted and implemented by T-167; integrated in `43ca334`
- Date: 2026-12-11
- Related: ADR-0015, ADR-0041, T-167, `src/ai/model_store.rs`, `src/ai/model.rs`

## Context

Vantyx's AI host is offline-first and dependency-free. Earlier offline inspection could parse GGUF and Safetensors metadata without executing weights, but there was no controlled way to obtain, verify, or remove a model. An unrestricted downloader would add path traversal, partial installation, unbounded resource consumption, provenance, and trust-boundary risks.

The desired capability is a small cache, not a model runtime or package ecosystem. The implementation must preserve zero third-party Rust dependencies and require an explicit user action for every remote request.

## Decision

Provide manifest-driven `vantyx ai pull`, `verify`, and `remove`:

- A manifest explicitly names the model, source URLs, per-file byte sizes, and SHA-256 digests. No model is bundled or downloaded implicitly.
- Remote HTTPS requires the existing network opt-in. Loopback HTTP remains available for controlled tests. Redirects, unexpected schemes, escaping/absolute paths, symbolic links, format/extension mismatches, oversized files, and digest mismatches are rejected.
- Downloads are bounded by per-file and total size limits. Staging uses owner-only directories and exclusive file creation. Installation uses same-directory atomic replacement and refuses unsafe existing targets.
- `verify` revalidates the installed manifest, sizes, format, and digest without loading or executing model weights. `remove` operates only on validated installed entries and refuses symlink/path escapes.
- The existing offline GGUF/Safetensors inspectors provide format validation and provenance. System `curl` remains the explicit HTTPS process boundary.

This is an integrity-checked file cache, not a signature or licensing system.

## Consequences

- Users can obtain and verify models with reproducible provenance while retaining offline operation by default.
- Partial downloads and unsafe paths fail before a usable installed entry is exposed. Failure cleanup is bounded and documented.
- SHA-256 detects accidental corruption and mismatched content, but does not authenticate a publisher. A malicious manifest and payload with matching hashes are still trusted input chosen by the user.
- There is no `info` lifecycle command, signature verification, license-policy enforcement, archive extraction, model execution, tokenizer, or inference engine.
- Tests cover path traversal, unsafe manifests, size/digest failures, format mismatches, exclusive writes, and the local cache lifecycle. The full integrated cloud suite passes; no live model download is claimed.

## Reversal and follow-up

The cache can be removed without affecting the compiler or offline inspectors. Signature verification, license policy, archive support, and inference require separate ADRs with their own threat models and tests. Do not describe this cache as a secure model manager or a sandbox.
