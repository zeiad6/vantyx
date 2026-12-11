# Checkpoint — Core language, native backend, and reclamation integration

- Date: 2026-12-11 UTC
- Branch: `mission/integrated-audit-2026-12`
- Draft PR: #4
- State: remote core, preserved local core, and T-159 verified

## Commit chain

- Baseline audit: `c9aae86ad47d6d7633b03b7f1d7dd7a7b554e7cd`
- AI integration: `43ca3343b4f117cf7dfaf29c3e21ce9759b7a374`
- Bounded stdin: `b5f6e1bb02b5c9ac40f1e9f3cf5d75171e61f9a8`
- Remote core merge: `86bf53c0d273c0f1c3a4450f7df3b0302155c559`
- Preserved local-core merge: `11c1153d2781be38f9a0af57ae301d5052edb567`
- T-159: working change reviewed for commit

## Integrated behavior

- Native structural tuples, local/top-level/parameter/for destructuring, and tuple patterns.
- Expanded standard-library builtins including trim variants, repeat, lines, index/search, positional list editing, slicing, extend, swap, get_or, stable sort, split_whitespace, ord/chr, and enumerate.
- Coverage-based unreachable-arm warnings with documented conservative limits.
- Recursive-copy diagnostic parity and a heap-backed native walker buffer.
- ADR-0056 Stage-2 slices T-151–T-159 for fresh print/display/loop/builtin/concat/comparison temporaries, with shallow destroys and conservative fallbacks.
- Canonical tasks T-128–T-159 and AI T-160–T-169 are recorded without duplicate IDs.

## Verification

Remote-core merge gate:

- 1146 tests: 629 library + 20 CLI + 67 AI + 198 e2e + 232 native.
- GCC and ASan/UBSan native 232 each.
- GitHub Actions run 48718410504 and SonarCloud successful; duplication 2.6%, zero security hotspots.

Final T-159 gate:

- **1169 tests**: 634 library + 20 CLI + 67 AI + 198 e2e + 250 native.
- `VANTYX_CC=gcc cargo test --locked --test native`: 250 passed.
- Clang ASan/UBSan native with leak detection disabled: 250 passed.
- Focused comparison tests: 2/2 under Clang, GCC, and ASan/UBSan.
- 100/100 differential cases on seed 1; 9 fuzzer self-tests; parser fuzz smoke and streaming smoke passed.
- Formatting, Clippy, debug/release builds, 13 skills, 138 links in 254 Markdown files, and all five interpreter/native examples passed.
- Independent memory-model review found no confirmed double-free/use-after-free and approved T-151–T-159.

## Focused T-159 memory evidence

The corrected cloud-only benchmark compares commit `11c1153` with the actual T-159 working tree using three alternating native runs per workload and `os.wait4` `ru_maxrss`. Every workload produced byte-identical stdout.

| Workload (1,000,000 iterations) | Before median maxrss | After median maxrss | Reduction |
| --- | ---: | ---: | ---: |
| Fresh list comparison | 189,312 KiB | 18,304 KiB | 90.3% |
| Fresh map comparison | 532,992 KiB | 18,304 KiB | 96.6% |
| Fresh struct comparison | 64,384 KiB | 18,304 KiB | 71.6% |

Raw runs, environment, workload sources, and output hashes: `benchmarks/results/2026-12-11-t159-comparison.{json,md}`. This is a focused peak-RSS measurement, not a throughput or general memory-safety claim. An earlier local agent measurement was rejected because it violated the cloud-only rule and did not contain the T-159 patch; it is not used as evidence.

## Remaining risks and next steps

- General native reclamation, arenas, refcount/tracing collectors, and interpreter cycle collection remain unimplemented. Early `return` can still bypass some loop cleanup, and destroys are shallow.
- Sonar reports `src/ir.rs::lower_stmt` cognitive complexity 36 versus 30; refactor separately with behavior-preserving tests, not suppression.
- Merge tooling next, mapping all fourteen branch-local tasks T-128–T-141 to canonical T-170–T-183 and preserving ADR-0061–ADR-0065.
- Cross-platform/security/performance/release workflows, NIM offline configuration/live credential blocker, final documentation, and independent final audit remain open.
- No main merge, release, tag, history rewrite, or publication is authorized by this checkpoint.
