# Independent review findings — mission-branch WIP (2026-12-16)

Read-only review by the forked engineering session
(`mission/engineering-directive-2026-12`) of the mission branch's
**uncommitted** work: `src/crypto/*` (7 files, 1,275 lines),
`src/ai/inference/*` (3 files, 186 lines), and
`docs/decisions/ADR-0069-first-party-standardized-cryptography.md`.
Nothing in the mission worktree was modified. Findings are graded
Blocker / High / Medium / Low and cite file and line.

## 1. State of the reviewed code

| Component | State | Evidence |
| --- | --- | --- |
| `src/crypto/mod.rs`, `policy.rs`, `rng.rs` | real code (error types, algorithm table, OS CSPRNG) | 0 `pending T-` markers |
| `src/crypto/hash.rs` | fail-closed stubs (SHA-2/3/HMAC/HKDF) | 11 stubs, each `Unsupported("… pending T-198")` |
| `src/crypto/aead.rs` | fail-closed stubs (3 AEADs + `chacha20_xor`) | 7 stubs |
| `src/crypto/kdf.rs` | real parameter validation + fail-closed stubs (PBKDF2, Argon2id) | 2 stubs; `validate()` is real |
| `src/crypto/envelope.rs` | fail-closed stubs | 4 stubs |
| `src/ai/inference/gguf.rs`, `dequant.rs` | reviewed in a second pass (below) | — |

**No fake results exist.** Every unimplemented path returns
`CryptoError::Unsupported` naming its task; the ADR is marked
"Accepted (design); implementation by T-198–T-205". That is the honest
in-progress posture the repository rules require, and the review treats it as
such: the findings below are aimed at the implementation that lands next, not
at defects in shipped code.

## 2. Findings

### F-R1 — AEAD API invites nonce reuse (Medium, design)

`src/crypto/aead.rs:120-147` — `Aead::encrypt(&self, nonce, aad, plaintext)`
takes a caller-supplied nonce. For ChaCha20-Poly1305 and AES-256-GCM, nonce
reuse under one key is catastrophic (keystream reuse / GCM forgeability), yet
nothing in the type system or API prevents a caller from passing a constant
nonce, and `nonce_len()` is never enforced at this level.

Recommendation for the implementing agent: either (a) make `encrypt` generate
the nonce internally and return it with the ciphertext (the envelope already
has a `base_nonce` field to carry it), or (b) keep the explicit nonce but add
a checked constructor path and document that callers must guarantee
uniqueness. RFC 8439's random-96-bit-nonce guidance is a *usage* limit, not a
guarantee; XChaCha20-Poly1305 (192-bit nonces) exists precisely to make
random generation safe. Whichever is chosen, the decision must be recorded in
ADR-0069 before T-199 lands, not after.

### F-R2 — Envelope header fields are unbounded on read (Medium, design)

`src/crypto/envelope.rs:29-37` — `base_nonce: Vec<u8>` and `metadata: Vec<u8>`
are read from an untrusted file. As written, `read_header` (T-202) could accept
a header declaring a multi-gigabyte `base_nonce`/`metadata` and allocate it.
The struct also does not pin `base_nonce`'s length, while the per-chunk nonce
derivation needs an exact length.

Recommendation: `read_header` must reject `base_nonce` longer than the AEAD's
`nonce_len()` and `metadata` longer than a named cap (suggest 64 KiB, matching
the repository's bounded-read style used in `src/ai/`). The writer must set
`base_nonce.len() == aead.nonce_len()` and derive per-chunk nonces by
overwriting the last 8 bytes with the big-endian chunk counter (the
`age`-style construction); that derivation must be specified in ADR-0069.

### F-R3 — Chunk binding must cover the whole stream (Medium, design)

`src/crypto/envelope.rs:6-9` — the module doc says the first chunk carries the
header as AAD. Authenticating the header in chunk 0 alone leaves chunk
**deletion and reordering** undetected if later chunks' AAD does not include
the header prefix and their own index.

Recommendation: every chunk's AAD must be the authenticated header prefix plus
the chunk index (or, equivalently, nonce = `base_nonce` with the counter in
the last 8 bytes and AAD = header prefix); the header must carry the total
chunk count or a terminator frame so truncation is detectable. Decryption must
stay "nothing written before the first chunk authenticates" as the doc
promises.

### F-R4 — KDF parameter floors are real and correct (Low, positive)

`src/crypto/kdf.rs:51-70` — `validate()` enforces `t_cost >= 1`,
`m_cost_kib >= 8`, `p_cost >= 1`, and the `test()` preset exists for fast
test runs. This matches the repository's "no silent downgrade" rule: the
degenerate-parameter rejection the acceptance criteria demand is already in
place. When T-201 lands, the RFC 9106 §5 vector must run under the standard
parameters, with `test()` used only by tests — never by default.

### F-R5 — The single `unsafe` block is documented and bounded (Low, positive)

ADR-0069 Amendment 1 and `src/crypto/rng.rs`: one `#[cfg(windows)]` `unsafe`
block calling `BCryptGenRandom` with a null algorithm handle, a
`u32::try_from`-checked length, and a caller-owned buffer; no pointer derived
from untrusted input is passed. This is the first `unsafe` in the repository
and the ADR says so. The review concurs; it must stay exactly one block, and
`/dev/urandom` failure must remain a hard error with no PRNG fallback.

## 3. Inference WIP findings (second pass)

### F-R6 — Unsupported ggml kinds must be rejected at parse time (Medium, design)

`src/ai/inference/dequant.rs:27-32` — `supported()` is a closed set of eight
types (F32, F16, Q4_0, Q4_1, Q5_0, Q5_1, Q8_0, Q8_1) while the constants for
Q2_K–Q6_K and BF16 are declared but unsupported. The module doc correctly
defers to `supported()`, so there is no inconsistency today, but
`gguf::parse` (T-208+) must reject a tensor directory entry whose `kind` is
not `supported(kind)` — a bounds-valid file naming an unsupported type must
fail with `AI_E_INF_UNSUPPORTED` rather than reaching a stub lookup.

### F-R7 — Tensor ranges need checked arithmetic (Medium, design)

`src/ai/inference/gguf.rs:68-73` — `tensor_range` adds `data_start + offset +
byte_length` in `u64` with no checked arithmetic, and `byte_length` will be
computed from file-declared `dimensions`. A malicious file can declare
dimensions or an offset near `u64::MAX` and wrap the range, defeating the
"every declared offset, alignment, and length is validated against
`image.len()`" promise in the module doc.

Recommendation: compute ranges with `checked_add`/`checked_mul` and compare
the final end against `total_bytes` before returning; a wrapped range is an
`AI_E_INF_LIMIT` error. The repository already uses this bounded-read
discipline in `src/ai/model.rs` (tensor-range validation, ADR-0042); the new
reader must match it.

### F-R8 — Linear metadata/tensor lookup is acceptable (Low, positive)

`gguf.rs:55-65` — linear scans over the directory are fine while parse caps
the entry counts; when the caps land (the plan's bounds validation), keep the
scans.

## 4. What the review did not do

- No cryptographic correctness claim is made here: the primitives are stubs.
- No test vectors were run against the mission tree (it is uncommitted and
  shared with a live session; building it here would contend for its
  worktree).
- The inference files (`gguf.rs`, `dequant.rs`) are reviewed in a follow-up
  pass; this document covers the cryptographic surface only.

## 4. Disposition

F-R1–F-R3 are design conversations to have with the crypto owner **before**
T-199/T-202 land; they cost nothing now and are expensive after. F-R4/F-R5 are
recorded as accepted-with-conditions.