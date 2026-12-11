# Tooling benchmark — 2026-12-11T09:22:33Z

Generated 5,000 lines (164,971 bytes) from a fixed seed.
The formatter was verified idempotent, `--check` accepted the formatted file,
and `vantyx check` accepted it before any timing. One warm-up run was
discarded; each cell is over 5 measured runs. Output went to
`/dev/null`; process startup is included.

| Command | Median ms | Min ms | Max ms | Stdev ms |
| --- | ---: | ---: | ---: | ---: |
| `startup` | 1.191 | 1.178 | 1.220 | 0.018 |
| `fmt_stdout` | 11.514 | 11.134 | 11.577 | 0.177 |
| `fmt_check` | 11.615 | 11.341 | 15.732 | 1.851 |
| `check` | 13.075 | 13.013 | 13.266 | 0.123 |
| `lint` | 14.366 | 14.173 | 14.662 | 0.224 |

Source SHA-256: `545e3033cbeffbd4381bad82db3a4eb76d7c8150fde99f4ee830e5d767b17485`
Formatted SHA-256: `aad93ebab1db7ab1ca058d54af8f58c9041711187b6e579847c5d2dfbd9ae539`
Binary: `vantyx 0.1.0` on Linux-6.8.0-1070-azure-x86_64-with-glibc2.39 (x86_64).
Python 3.14.2. Raw timings are in the JSON file.
