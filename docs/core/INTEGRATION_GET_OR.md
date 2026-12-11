# Integration proposal: map lookup with a fallback

Date: 2026-11-28
Owner: Agent 01 (core language, compiler, and runtime)
Task: T-140
Status: implemented in core-owned files; the final gate evidence is recorded in
§5. Protected status files are untouched and need the edits in §7.

## 1. What changed

Reading a possibly missing key required either a `contains` test plus an index
or a `try`-style pattern the language does not have. Vantyx now has:

- `get_or(map: Map[K, V], key: K, default: V) -> V`

This is a pure standard-library addition. It adds no syntax, dependency, or
error code. The interpreter remains the oracle and the native backend
implements identical behavior.

## 2. Semantics

- `get_or` returns the value stored for the first key that is structurally
  equal to `key`, or `default` when no key matches.
- It uses the same structural key equality as `remove`, `contains`, and `m[k]`,
  so list, map, struct, enum, and `Unit` keys match by value.
- All three arguments are evaluated exactly once, left to right. `default` is
  evaluated even when the key is present, matching ordinary call evaluation;
  side effects in the default always run.
- The lookup is read-only: it never inserts the missing key and never changes
  insertion order.
- The result is the stored value or the default, so it keeps the map's value
  type `V`.
- A direct empty map literal as the first argument adopts `K` from the key
  argument and `V` from the default argument, so `get_or({}, "x", 7)` is
  `Map[Str, Int]` and builds natively.
- A statically non-map target, a wrong-typed key, or a wrong-typed default is
  checker error `E0301` with the argument role; wrong arity is `E0302`. A
  dynamically typed `Any` target is accepted by the checker; the interpreter
  dispatches on the runtime value and raises `R0005` naming `get_or`. The
  native backend rejects `Any` targets, keys, defaults, and `Map[Any, Any]`
  with `E0401` and a concrete help message.

## 3. Implementation

| File | Change |
| --- | --- |
| `src/checker.rs` | Adds `get_or` to `BUILTINS` and the three-argument rule: empty-map inference, key/default checks with roles, and `Any` dispatch. |
| `src/ir.rs` | Lowers `get_or` only for a statically typed map with assignable key and default; other types are `E0401`. |
| `src/interp.rs` | Finds the first structurally equal key and clones its value, else clones the default; type errors name `get_or`. |
| `src/codegen_c.rs` | Emits a call to `vantyx_map_get_or`, which reuses `vantyx_map_find` and copies the value or default into a local. |
| `docs/language_specification.md` | Adds the signature, the empty-map inference note, the prose, and `get_or` to the native supported list. |
| `docs/type_system.md` | Records empty-map inference from `get_or` arguments. |
| `docs/security.md` | Records `get_or` as the checked alternative to missing-key `R0008`. |
| `docs/decisions/ADR-0010-native-map.md` | Appends a T-140 update for semantics, lowering, and the helper. |
| `tools/differential_fuzz.py` | Prints a present-key and a missing-key `get_or` in the collection shape. |

`src/ownership.rs` needs no change: every builtin is conservatively classified
as `MayEscape`, and `get_or` returns an existing value or the default.

## 4. Tests

- `tests/e2e.rs::get_or_reads_present_and_missing_keys` — present keys,
  missing keys, two empty-map inference cases, nested list values, list keys,
  and a side-effecting default that runs even for a present key.
- `tests/e2e.rs::get_or_rejects_static_errors` — non-map target, wrong key
  type, wrong default type, and wrong arity.
- `tests/e2e.rs::get_or_dynamic_values_work_or_fail_at_runtime` — a dynamic map
  alias and dynamic key/default values succeed; a non-map `Any` target raises
  `R0005` naming `get_or`.
- `tests/native.rs::get_or_matches` — the boundary program in both engines,
  compared byte-for-byte.
- `tests/native.rs::get_or_evaluation_order_matches` — side-effecting map, key,
  and default expressions prove left-to-right evaluation and eager defaults.
- `tests/native.rs::get_or_empty_map_inference_matches` — `Map[Str, Int]`,
  `Map[Bool, Str]`, and `Map[Int, Float]` empty literals build natively.
- `tests/native.rs::dynamic_get_or_is_rejected_with_e0401` — `Any` target,
  `Any` key, `Any` default, and `Map[Any, Any]` are rejected at the native
  boundary.
- `tools/differential_fuzz.py` — the collection shape reads a present and a
  missing key through `get_or`.

## 5. Verification

Executed on 2026-11-28 in `/tmp/opencode/vantyx-core-trim` on
`vantyx-core-agent` with `CARGO_INCREMENTAL=0`:

| Command | Result |
| --- | --- |
| `cargo fmt --check --all` | clean |
| `cargo clippy --all-targets -- -D warnings` | clean |
| `cargo build` | success |
| `cargo build --release` | success |
| `cargo test` | 906 passed: 460 library unit + 15 CLI unit + 56 AI integration + 176 e2e + 199 native |
| `python3 tools/test_differential_fuzz.py` | OK |
| `python3 tools/differential_fuzz.py --iterations 100 --seed 1` | 100/100 cases agree, 0 rejected by both engines |
| `for f in examples/*.vtx; do ./target/debug/vantyx run "$f"; done` | all five examples ran |
| `python3 tools/check_links.py` | every relative link resolves |
| `VANTYX_CC=gcc cargo test --test native` | 199 passed |
| Sanitized focused native (`ASAN_OPTIONS=detect_leaks=0:abort_on_error=1`, `UBSAN_OPTIONS=halt_on_error=1:print_stacktrace=1`, `VANTYX_CC=tools/clang-sanitize.sh`) | `get_or_` 4 passed, `dynamic_get_or` 1 passed |

Focused runs before the gate also passed: the three `get_or` e2e tests, the
four native tests, clippy, the fuzzer self-tests, a 20-iteration seed-1 fuzz run
(20/20 agree), and a 10-iteration seed-7 run (10/10 agree). This change also
corrects the T-137 and T-139 integration reports, which said "sanitized native
187/195"; those gates ran sanitized focused tests, not the full native suite.

## 6. Compatibility and security

- `get_or` becomes a reserved builtin name, like every other builtin. A source
  file that previously declared a function or binding named `get_or` is now
  rejected with `E0202`; rename it. No program that did not use that name
  changes meaning.
- `get_or` is an in-memory map read. It adds no filesystem, network,
  environment, or process access.
- It never inserts the missing key, so a failed lookup cannot grow the map or
  change its insertion order.
- Structural key equality recurses through nested containers and nominal
  values with the same cycle-safe comparison as `remove` and `contains`.
- The native helper bounds its source pointer by the entry index returned from
  `vantyx_map_find` and copies exactly `value_size` bytes into a caller-local
  result, so it cannot read outside the value array.
- `get_or` is O(n) in the worst case and allocates no memory; it copies a value
  that already exists.
- No unsafe Rust.

## 7. Shared-file edits (integration coordinator only)

Apply these after the T-128 through T-139 edits. All counts assume that state:
899 tests before this change.

### 7.1 `TASKS.md`

Append after the T-139 section:

```markdown
### T-140 — Map lookup with a fallback
- Priority: P2 (standard library: collections)
- Status: VERIFIED locally on 2026-11-28; commit pending; CI pending
- Description: reading a possibly missing key required a `contains` test plus
  an index. `get_or` returns the stored value or an eagerly evaluated default.
- Acceptance: `get_or(Map[K, V], K, V) -> V` returns the structurally equal
  value or the default, evaluates all three arguments once left to right,
  evaluates the default even when the key is present, never inserts the missing
  key, infers an empty map literal from the key and default, and rejects
  `Any`/`Map[Any, Any]` arguments natively with `E0401`. Both engines agree.
- Dependencies: ADR-0010 (amended).
- Implementation: `src/checker.rs` adds the builtin, inference, and roles;
  `src/ir.rs` requires a statically typed map with assignable key/default;
  `src/interp.rs` scans structurally and clones the value or default;
  `src/codegen_c.rs` adds `vantyx_map_get_or`; the specification, type system,
  security notes, and ADR record the semantics.
- Tests: three e2e tests (present/missing/inference/eager default, static
  types/arity, dynamic values and runtime errors), four native tests
  (boundaries, evaluation order, empty-map inference, four `E0401`
  rejections), and present/missing `get_or` coverage in the differential fuzz
  collection shape.
- Verification: PENDING_GATE_TASKS
- Scope limits: No insertion on miss, no lazy default, no option/result return,
  and no reclamation of replaced values in v0.1.
```

### 7.2 `PROJECT_STATUS.md`

(a) Line 3 (`Updated: ...`) — after the T-139 clause, insert:

```text
T-140 adds `get_or(Map[K, V], K, V)`, an eager checked map lookup that never
inserts on a miss; the full 906-test gate passed: 460 library unit + 15 CLI
unit + 56 AI integration + 176 e2e + 199 native, GCC native 199, sanitized
focused native tests, 9 fuzzer self-tests, 100/100 differential fuzz on seed 1,
all five examples, and the link checker;
```

(b) Builtin inventory, line beginning `- Builtins: ...`: add `get_or` after
`remove`.

(c) Interpreter list bullet: after the T-139 sentence, add:

```text
`get_or(map, key, default)` reads a structurally equal key or falls back to an
eagerly evaluated default (T-140)
```

(d) Native list bullet: add checked map lookup with a fallback after in-place
swap.

(e) Native supported-builtin inventory: add `get_or` after `remove(Map)`.

(f) Last verification paragraph beginning `` `cargo build`, `cargo build
--release` ``: prepend the T-140 sentence from (a), and update its counts from
`899` to `906`, e2e `173` to `176`, and native `195` to `199`. Keep the T-128
through T-139 clauses and the rest of the historical evidence unchanged.

(g) Test table:

- `cargo test` row: `899` → `906`; e2e `173` → `176`; native `195` → `199`;
  append `T-140 added three e2e and four differential native tests for checked
  map lookup with a fallback`.
- `VANTYX_CC=gcc cargo test --test native` row: `195` → `199`.
- Native ASan/UBSan row: `195` → `199`.

(h) Map interpreter/native comparison row: after map key removal, insert
`checked map lookup with an eager fallback`.

### 7.3 `docs/PROJECT_BASELINE.md`

(a) The `| Tests |` row: update the leading counts from
`460 library unit + 15 CLI unit + 56 AI integration + 173 end-to-end + 195
native = **899 passing**` to `460 library unit + 15 CLI unit + 56 AI
integration + 176 end-to-end + 199 native = **906 passing**`, and prepend the
T-140 evidence clause after the date. Apply the T-128 through T-139 clauses
first if they are not yet present.

(b) The `| Interpreter |` row: after the T-139 swap clause, insert `, checked
map lookup with an eager fallback (T-140)`.

(c) Add a short T-140 sentence to the session summary: checked map lookup with
an eagerly evaluated fallback, empty-map inference, and differential tests.

### 7.4 `AGENTS.md`

(a) Baseline count line: `899 passed (460 library unit + 15 CLI unit + 56 AI
integration + 173 e2e + 195 native)` → `906 passed (460 library unit + 15 CLI
unit + 56 AI integration + 176 e2e + 199 native)`, including the T-128 tuple,
T-129 trim, T-132 repeat, T-133 lines, T-134 search, T-135 positional list,
T-136 slicing, T-137 append, T-138 list search, T-139 swap, and T-140 map
lookup tests.

(b) Native support paragraph, map builtins phrase: state that checked map
lookup with a fallback is supported.

(c) Known gaps collection sentence: note that `get_or` takes an eagerly
evaluated default, never inserts on a miss, allocates no memory, and does not
reclaim replaced values in v0.1.

### 7.5 `README.md` (optional)

The README does not enumerate `get_or`; no edit is required. If the standard
library list is expanded later, include it with the map builtins.
