# AI host examples

- `embeddings.md` — offline hash embeddings, stdin batches, a local
  OpenAI-compatible embedding server, and the bounded library cache.
- NVIDIA NIM — an OpenAI-compatible cloud endpoint with a configurable model;
  see `docs/ai/NIM.md` (no key is ever stored in this repository).
- `train.jsonl` — a tiny JSONL dataset for `vantyx ai dataset`.
- `train.schema.json` — the supported JSON Schema subset for that dataset.
- The structured extraction walkthrough below.

# Dataset inspection example

`vantyx ai dataset` validates a JSONL corpus without tokenizing it or loading
it whole. It reports the record count, top-level fields with type histograms,
numbered invalid lines, and a SHA-256 for provenance.

```sh
./target/debug/vantyx ai dataset examples/ai/train.jsonl
./target/debug/vantyx ai dataset examples/ai/train.jsonl --json
./target/debug/vantyx ai dataset examples/ai/train.jsonl \
  --schema examples/ai/train.schema.json
```

A dataset with any invalid non-blank line or schema-invalid record exits `1`,
so it can gate a pipeline:

```sh
./target/debug/vantyx ai dataset examples/ai/train.jsonl \
  --schema examples/ai/train.schema.json --json > dataset.json
```

The command is offline and read-only. It does not split, shuffle, deduplicate,
or tokenize records, and it validates only the supported JSON Schema subset
(`type`, `enum`, `const`, `anyOf`, `allOf`, `required`, `properties`,
`additionalProperties`, `items`, `minItems`, `maxItems`, `minLength`,
`maxLength`, `minimum`, and `maximum`). See `docs/ai/DATASET_INSPECTION.md` for
the limits.

# Structured extraction example

`vantyx ai extract` asks a provider for JSON and refuses to return it until the
result parses and validates against a schema. Invalid output is repaired at most
three times, and every attempt is charged to the same budget.

The schema in `person.schema.json` uses only the supported JSON Schema subset:
`type`, `enum`, `required`, `properties`, `additionalProperties`, `items`,
`minItems`, `maxItems`, `minLength`, `maxLength`, `minimum`, and `maximum`.

## Offline deterministic demo

No model, network, or API key is involved. `--response` supplies the fixture
that the mock provider returns, which makes the repair loop reproducible.

```sh
./target/debug/vantyx ai extract \
  --provider mock \
  --model demo \
  --schema examples/ai/person.schema.json \
  --response 'not json' \
  --response '{"name":"Ada","role":"engineer","years":36,"skills":["compilers"]}' \
  --repair-attempts 1 \
  --json \
  "Extract the person record"
```

The first fixture is rejected as invalid JSON; the second is validated and
printed as an envelope with `value`, `attempts`, `model`, `finish_reason`, and
`usage`.

## Local model demo

Start Ollama or another OpenAI-compatible server first, then point `--endpoint`
at its loopback address. Nothing is downloaded automatically.

```sh
ollama serve
ollama pull <model>

./target/debug/vantyx ai extract \
  --provider openai \
  --model <model> \
  --endpoint http://127.0.0.1:11434/v1 \
  --schema examples/ai/person.schema.json \
  "Ada is a compiler engineer with 36 years of experience."
```

Remote HTTPS endpoints additionally require `--allow-network`. API keys are read
only from the environment variable named by `--api-key-env`
(`VANTYX_AI_API_KEY_ENV` by default); they are never read from the project.

## NVIDIA NIM

`docs/ai/NIM.md` configures the NVIDIA NIM OpenAI-compatible endpoint
`https://integrate.api.nvidia.com/v1` with a model you choose; nothing is
hardcoded and no key or capability is assumed:

```sh
vantyx ai chat \
  --provider openai \
  --endpoint https://integrate.api.nvidia.com/v1 \
  --model <nim-model> \
  --api-key-env NVIDIA_API_KEY \
  --allow-network \
  "Summarize this file in one sentence."
```

The HTTPS connect phase is independently configurable with
`--connect-timeout-ms` (or `VANTYX_AI_CONNECT_TIMEOUT_MS`); the default is
min(request timeout, 10 s), clamped to 1 ms–1 h. Live NIM verification is
currently blocked for lack of credentials; the offline and loopback checks in
`docs/ai/NIM.md` run without any secret.

## Limits

- Repair attempts are capped at 3; the CLI defaults to 1.
- Schema and response sizes are capped at 1 MiB each.
- The adapter sends `response_format=json_object`; it does not claim server-side
  JSON Schema or constrained decoding.
- Validation is strict JSON plus the documented schema subset. A valid result
  is still untrusted data until your program applies its own policy.
