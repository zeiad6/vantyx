# NVIDIA NIM Configuration

Status: the NIM endpoint is configured through the generic OpenAI-compatible
provider, and the independent HTTPS connect-timeout knob
(`VANTYX_AI_CONNECT_TIMEOUT_MS` / `--connect-timeout-ms`) is implemented and
covered by unit, CLI, and loopback tests (2026-12-11). Live verification
against `https://integrate.api.nvidia.com/v1` is **BLOCKED**: this
environment holds no NVIDIA API key, so no live call was attempted and none
should be attempted without credentials.
Related: `AI_ARCHITECTURE.md`, `LIVE_VERIFICATION.md`, `AI_SECURITY.md`,
`examples/ai/README.md`

## Endpoint and model

NVIDIA NIM exposes an OpenAI-compatible API at a fixed base URL:

```text
https://integrate.api.nvidia.com/v1
```

The endpoint and the model are configuration values only. Vantyx never
hardcodes a NIM model, API key, or capability assumption; it speaks the generic
OpenAI-compatible protocol and lets the endpoint report its own capabilities.

```sh
export NVIDIA_API_KEY=...   # your own key; never commit, print, or log it

vantyx ai chat \
  --provider openai \
  --endpoint https://integrate.api.nvidia.com/v1 \
  --model <nim-model-name> \
  --api-key-env NVIDIA_API_KEY \
  --allow-network \
  "Hello"
```

The same settings are available through the environment:

```sh
export VANTYX_AI_PROVIDER=openai
export VANTYX_AI_ENDPOINT=https://integrate.api.nvidia.com/v1
export VANTYX_AI_MODEL=<nim-model-name>
export VANTYX_AI_API_KEY_ENV=NVIDIA_API_KEY
export VANTYX_AI_ALLOW_NETWORK=1
vantyx ai chat "Hello"
```

HTTPS to a remote host requires the explicit `--allow-network` flag (or
`VANTYX_AI_ALLOW_NETWORK=1`); without it the request fails with
`AI_E_NETWORK_DISABLED` before any connection is attempted. Loopback HTTP
stays available without the flag.

## Connect timeout

`VANTYX_AI_CONNECT_TIMEOUT_MS` / `--connect-timeout-ms` set the HTTPS connect
timeout independently of the total request timeout (`VANTYX_AI_TIMEOUT_MS` /
`--timeout-ms`):

- Default: min(request timeout, 10 s), preserving the historical behavior.
- Accepted range: clamped to 1 ms to 1 hour, the same parsing and validation
  convention as the total timeout. An environment value that is not a positive
  integer keeps the default; the CLI rejects one with exit code 64 and the
  message `--connect-timeout-ms requires a positive integer`.
- The connect phase never exceeds the request's total timeout, so a large
  connect timeout cannot extend a request past `--max-time`.
- The knob only affects the HTTPS `curl` transport (`send_curl` and
  `stream_curl`); loopback HTTP behavior, TLS opt-in, retries, and the
  provider abstractions are unchanged.

A NIM endpoint can be slow to accept a first connection, so a longer connect
timeout is useful together with a proportionally larger total timeout:

```sh
vantyx ai chat \
  --provider openai \
  --endpoint https://integrate.api.nvidia.com/v1 \
  --model <nim-model-name> \
  --api-key-env NVIDIA_API_KEY \
  --allow-network \
  --timeout-ms 120000 \
  --connect-timeout-ms 30000 \
  "Hello"
```

## Offline configuration example (no secrets)

This example is fully offline and contains no secret; it exercises argument
parsing and provider wiring only:

```sh
vantyx ai chat --provider mock --model nim-config-demo "hello"
vantyx ai chat --provider echo --model nim-config-demo --connect-timeout-ms 250 "hello"
```

## Controlled offline and loopback verification

These commands need no credentials and no internet access:

```sh
# Unit tests for config parsing/clamping and curl argv construction.
cargo test --lib ai::config
cargo test --lib ai::http

# CLI and loopback integration tests, including the connect-timeout knob.
cargo test --test ai

# Offline smoke checks.
./target/debug/vantyx ai chat --provider mock --model demo "hi"
./target/debug/vantyx ai chat --provider echo --model demo --connect-timeout-ms 250 "hi"

# Loopback check: start any OpenAI-compatible stub on 127.0.0.1 and point
# --endpoint at it; the connect-timeout knob must not disturb the loopback
# transport.
./target/debug/vantyx ai chat --provider openai --model demo \
  --endpoint http://127.0.0.1:11434/v1 \
  --connect-timeout-ms 5000 "hi"
```

The `tests/ai.rs` suite performs the loopback variant against an in-process
stub server (`loopback_chat_works_with_a_custom_connect_timeout`), and
`src/ai/http.rs` inspects the curl argv (`--max-time`, `--connect-timeout`)
without making a network request.

## Secret redaction requirements

- The API key is read only from the environment variable named by
  `--api-key-env` / `VANTYX_AI_API_KEY_ENV`, at call time. It is never stored
  in `AiConfig`, never written to disk, and never printed; the `Debug` impl of
  `AiConfig` does not include it.
- Vantyx's own stdout, stderr, diagnostics, and `--metrics` JSONL never
  contain the key: errors pass through `redact::sanitize` with known secret
  values replaced by `[REDACTED]`, and metrics are redacted and never include
  prompts or responses.
- The HTTPS transport invokes `curl` with `--disable` as the first argument, so
  a user or environment `curlrc` cannot inject a proxy, output file, or
  `--insecure` into a request that carries a key, and curl's stderr is
  sanitized before it can surface in an error.
- Known limit, unchanged by this configuration: the key is passed to the
  `curl` subprocess through its argument list, so same-user process inspection
  can see it (see `AI_SECURITY.md`, T-AI-06). Keep NIM keys out of shared
  machines and rotate them if a process listing could have observed one.

## Live verification checklist — BLOCKED

No NVIDIA API key is available in this environment, so every live step below
is blocked and was not attempted. When a key is available, run each step with
the key only in the environment (`NVIDIA_API_KEY`), never in argv, files, or
output.

- [ ] **BLOCKED** — `vantyx ai models --provider openai --endpoint
  https://integrate.api.nvidia.com/v1 --api-key-env NVIDIA_API_KEY
  --allow-network` lists the NIM catalog; record the models offered.
- [ ] **BLOCKED** — `vantyx ai chat ... --model <nim-model> --json` returns a
  completion; record model, finish reason, and usage.
- [ ] **BLOCKED** — `vantyx ai chat ... --stream` prints text deltas as they
  arrive.
- [ ] **BLOCKED** — `vantyx ai embed --dimensions <n> ...` returns vectors of
  the requested dimension.
- [ ] **BLOCKED** — with `--connect-timeout-ms 1` the request fails fast with
  a connect error instead of hanging; record the observed wall-clock time.
- [ ] **BLOCKED** — with `--connect-timeout-ms 30000 --timeout-ms 120000` the
  argv carries `--connect-timeout 30` and `--max-time 120` (verifiable offline
  via the `curl_argv_carries_max_time_and_connect_timeout` unit test; the live
  run additionally observes a successful connection within 30 s).
- [ ] **BLOCKED** — a `--metrics` file written during the live run contains no
  key material: grep it for the key value and require no match.
