# Model management and the local model cache

Status: implemented and verified offline on 2026-11-28. No public model has
been downloaded in this repository's test environment, and no model file is
executed by any command in this document.

## Scope

`vantyx ai pull`, `vantyx ai verify`, and `vantyx ai remove` manage local model
weights. They are deliberately separate from inference:

- `pull` installs files only from an explicit manifest that declares a source,
  license, byte size, and SHA-256 for every file.
- `verify` re-hashes an installed entry offline.
- `remove` deletes only a validated cache entry.

Nothing here loads tensors, starts a server, runs model code, or extracts an
archive. There is no implicit download, no background fetch, and no automatic
model selection.

## Manifest

A pull manifest is strict JSON. Unknown fields, duplicate JSON keys, trailing
data, and unsupported schemas are rejected.

```json
{
  "schema": "vantyx.model-manifest.v1",
  "name": "tiny-llama",
  "license": "Apache-2.0",
  "license_url": "https://www.apache.org/licenses/LICENSE-2.0",
  "source": "https://huggingface.co/example/tiny-llama",
  "files": [
    {
      "path": "tiny-llama.gguf",
      "url": "https://example.com/tiny-llama.gguf",
      "bytes": 123456789,
      "sha256": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
    }
  ]
}
```

| Field | Rule |
| --- | --- |
| `schema` | Exactly `vantyx.model-manifest.v1` |
| `name` | 1–64 bytes; ASCII letters, digits, `.`, `_`, `-`; must not start with `.` |
| `license` | 1–256 bytes; required; displayed, not interpreted |
| `license_url` | Optional absolute `http(s)` URL |
| `source` | Required absolute `http(s)` URL for provenance |
| `files` | 1–64 entries |
| `files[].path` | 1–256 bytes; relative `/` path, at most 4 components; each component ASCII letters, digits, `.`, `_`, `-`; no `.`/`..`; must end in `.gguf` or `.safetensors` |
| `files[].url` | Absolute `http(s)` URL; credentials and fragments are rejected |
| `files[].bytes` | Exact positive byte count |
| `files[].sha256` | Exactly 64 hexadecimal characters; stored lowercase |

The manifest itself is capped at 1 MiB. A URL is capped at 2,048 bytes by the
shared HTTP parser, and a manifest error never echoes a URL.

## Commands

```sh
vantyx ai pull model.json --cache ~/.cache/vantyx/models
vantyx ai pull model.json --cache ./models --allow-network --timeout-ms 600000
vantyx ai verify --cache ./models --name tiny-llama
vantyx ai remove --cache ./models --name tiny-llama
```

`--json` prints a machine-readable object for all three commands. `verify`
exits `1` when any expected file is missing, resized, replaced by a symbolic
link, or has a different SHA-256. Usage errors exit `64`; transport, integrity,
format, and filesystem errors exit `1`.

### Cache location

`--cache` wins. Otherwise the first non-empty value of:

1. `VANTYX_AI_MODEL_CACHE`
2. `$XDG_CACHE_HOME/vantyx/models`
3. `$HOME/.cache/vantyx/models`

If none is available, the command asks for `--cache`.

### Network opt-in

Loopback HTTP is allowed without a flag, matching the rest of the AI host.
Remote HTTPS requires `--allow-network` or `VANTYX_AI_ALLOW_NETWORK=1`.
Plaintext HTTP to a non-loopback host is always rejected. Redirects are not
followed by the loopback transport, and the HTTPS `curl` path sets
`--max-redirs 0`.

## Cache layout

```text
<cache>/<name>/manifest.json          installed metadata (0600 on Unix)
<cache>/<name>/<files[].path>         verified model files (0600 on Unix)
<cache>/.tmp-<pid>-<stamp>-<n>/       private staging directory during a pull
```

The installed `manifest.json` uses schema `vantyx.model-install.v1` and records:

- the model name, license, license URL, and source;
- the SHA-256 of the input manifest;
- each file's path, URL, byte size, SHA-256, format, format version,
  architecture, and parameter count.

The input manifest digest is provenance only. It is not a signature and does
not prove who wrote the manifest.

## Integrity and format checks

A pull performs all of these before the entry becomes visible:

1. The manifest passes structural and size validation.
2. Every URL passes the shared HTTP parser and the network policy.
3. The response status is `200`; any other status is an `AI_E_PROVIDER` error.
4. Bytes are hashed while they stream. The download stops immediately if the
   declared size or the configured limit is exceeded.
5. The exact byte count and SHA-256 must match the manifest.
6. The file is inspected with the offline GGUF/Safetensors inspector. A
   Safetensors shard index, an unsupported format, or a format that disagrees
   with the file extension is rejected.
7. The inspector's own byte count and SHA-256 must agree with the download.
8. The installed manifest is written, then the staging directory is renamed to
   `<cache>/<name>`. A failure removes the staging directory.

`verify` does not re-run format inspection; it re-hashes the exact bytes
recorded in the installed manifest. A file with the right digest is treated as
intact even if its format metadata is stale.

## Limits

| Limit | Value |
| --- | --- |
| Input/installed manifest | 1 MiB |
| Files per model | 64 |
| Model name | 64 bytes |
| File path | 256 bytes, depth 4 |
| License | 256 bytes |
| Source / license URL | 2,048 bytes |
| Default total download | 32 GiB |
| Hard total download | 64 GiB |
| Download order | Sequential |
| Retries | None; a failed pull is restarted explicitly |
| Resume / HTTP Range | Not implemented |

`--max-bytes` sets the total cap from 1 byte to 64 GiB. The effective cap is
also limited by the platform's `usize` range; on a 32-bit host, a manifest
above that range is rejected before transport.

## Security model

- The manifest is trusted input. Anyone who can replace it can replace the
  expected digest. Use a manifest from a source you trust and compare its
  digest through a separate channel when that matters.
- SHA-256 detects corruption and accidental substitution. It is not a
  signature, a certificate, or proof of authorship.
- URLs cannot carry credentials. Private repositories need a local proxy or a
  pre-downloaded file.
- Paths are relative, bounded, and free of dot components, and the target is a
  direct child of the canonical cache root. `verify` and `remove` refuse
  symbolic-link entries and symbolic-link installed manifests.
- `remove` refuses unknown directories. It never removes a path that does not
  contain a valid installed manifest whose name matches the requested name.
- A same-user attacker can rewrite both a model file and its installed
  manifest. The cache is not a trust boundary against the account that owns it.
- There is no malware scanning, MIME sniffing, content moderation, license
  enforcement, or execution sandbox. No downloaded file is executed.
- The model format inspector parses headers and tensor directories only; it
  does not load tensor payloads.

## Tests

Offline unit tests in `src/ai/model_store.rs` cover:

- a valid manifest round-trip and a rejection for path traversal, bad hashes,
  duplicate paths, unknown fields, oversized declarations, and non-model
  extensions;
- safe name and path components, including absolute paths, `..`, backslashes,
  empty components, and excessive depth;
- installed-manifest round-trip, symbolic-link manifest rejection, tamper
  detection, and refusal to remove an unknown directory or a symbolic link.

Offline CLI integration tests in `tests/ai.rs` use a loopback server and cover:

- a successful pull, installed files, `verify`, tamper detection, and `remove`;
- a SHA-256 mismatch, a declared-size overrun, and a format/extension mismatch,
  each leaving no installed entry or staging directory;
- path traversal rejection, remote HTTPS refusal without opt-in, refusal to
  overwrite an existing entry, and the missing-`--name` usage error.

No test contacts the internet or uses a real model.

## What this does not claim

- No public model has been downloaded or verified end to end in this
  environment.
- No archive extraction, tokenizer/config JSON installation, sharded GGUF
  discovery, download resume, mirror fallback, progress bar, concurrency,
  signature verification, or license policy enforcement is implemented.
- `pull` does not add a model to an inference server; it only places verified
  bytes in the Vantyx cache.
- `verify` checks the files listed in the installed manifest. Extra files in a
  cache entry are not reported.
- A failed or interrupted process can leave a hidden `.tmp-*` staging directory;
  there is no automatic stale-staging cleanup.
