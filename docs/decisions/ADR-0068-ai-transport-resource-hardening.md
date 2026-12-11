# ADR-0068: AI transport and resource hardening

- Status: Accepted and implemented by T-168; integrated in `43ca334`; bounded-stdin follow-up T-169
- Date: 2026-12-11
- Related: ADR-0015, ADR-0017, ADR-0023, ADR-0058, ADR-0060, T-168, T-169

## Context

The initial OpenAI-compatible adapter established offline-first providers and bounded requests, but review found security and robustness gaps across process configuration, protocol framing, untrusted model output, local resolution, persistence, numeric handling, and resource limits. These are cross-cutting invariants, not independent feature requests.

The later AI branch already contained a coherent set of fixes. The integration decision is to preserve and review those fixes instead of writing competing implementations.

## Decision

Adopt the following controls as one compatibility-preserving hardening set:

1. **Process and transport.** Pass `--disable` as curl's first argument so user/environment curl configuration cannot inject proxy, output, or TLS options. Keep HTTPS-only remote transport, no redirects, explicit network opt-in, bounded total/connect timeouts, and argv-based process execution without a shell.
2. **Framing and local trust.** Reject Transfer-Encoding plus Content-Length, conflicting lengths, and unsupported transfer codings in buffered and streaming responses. Validate every resolved loopback address instead of trusting the hostname string.
3. **Untrusted content.** Walk back to a UTF-8 boundary before truncating extraction-repair context. Reject incomplete/malformed buffered and streamed tool calls. Check JSON float/integer ranges and round trips instead of accepting saturated casts.
4. **Secrets.** Redact configured secrets and bearer tokens from adapter and transport failures, replacing overlapping secrets longest first. Never include payloads in metrics or checkpoints.
5. **Filesystem and readers.** Use owner-only `create_new` same-directory temporaries with atomic replacement. Bound bytes actually read rather than relying only on metadata length, and reject changed datasets/models where provenance would differ.
6. **Numerics and execution bounds.** Accumulate embedding math in f64 and reject non-finite results. Bound retries, Retry-After handling, streams, tool-call assembly, failed tool-call attempts, and wall-clock waits. Count failed invocations toward tool policy limits.
7. **CLI input.** Apply `Read::take(1 MiB + 1)` before decoding standard input. Exact-limit input succeeds, larger input exits 64, invalid UTF-8/I/O errors exit 1, and infinite readers terminate at the cap.

Unknown or unsupported behavior continues to fail closed. No third-party Rust dependency, implicit network access, or model execution is introduced.

## Verification

- Unit and loopback tests cover each boundary, including curl argv, multibyte repair, malformed tools, integer bounds, secret overlap, resolved addresses, ambiguous framing, temporary symlinks, infinite readers, changed files, large vectors, retry deadlines, and failed tool calls.
- The integrated cloud suite passes 1006 tests before T-169 and 1010 after it. GCC and ASan/UBSan native suites, differential fuzzing, parser fuzz smoke, streaming smoke, examples, skills, and documentation links remain green.
- A safe `.curlrc` proxy probe demonstrated the baseline defect and confirmed that the integrated code ignores the injected proxy.
- Independent AI security review returned ACCEPT WITH FOLLOW-UPS for the merge, then ACCEPT for the bounded-stdin follow-up after inspecting the modified file.

## Consequences and limits

- Ambient curl configuration can no longer redirect credentialed requests. System CA/TLS behavior and the explicitly trusted `curl` binary remain part of the trusted computing base; there is no certificate pinning.
- Provider output remains untrusted data. Citation checking is not semantic entailment, and schema validation is not server-side constrained decoding.
- Bounds prevent many accidental and adversarial resource-exhaustion paths, but are not a sandbox, tenant-isolation system, or proof against every side channel.
- Invalid UTF-8 wholly beyond the stdin cap is deliberately not read; over-limit exit 64 takes precedence over an error that would require reading more input.
- Live NVIDIA NIM behavior remains unverified until credentials and model support are available. Offline configuration and loopback evidence do not imply live compatibility.

## Reversal

Individual controls are localized and can be reverted to the prior documented behavior only with a security justification and replacement tests. Do not weaken them merely to obtain a green build or to support an untested provider.
