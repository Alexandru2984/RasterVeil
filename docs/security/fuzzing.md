# Fuzzing results

The targets are described in `fuzz/README.md`. All runs used cargo-fuzz 0.13.2 with libFuzzer, the release profile and debug assertions, on 2026-12-08. The flags were `-rss_limit_mb=2048 -timeout=10`, with one job per target, run at low priority on the shared host.

| Target | Duration | Executions | Coverage (edges / features) | Peak RSS | Crashes, timeouts, OOMs |
|---|---|---|---|---|---|
| `decode_image` | 600 s | 1 264 259 | 9 164 / 23 225 | 2 022 MB | none |
| `project_load` | 600 s | 10 288 341 | 768 / 1 063 | 464 MB | none |
| `project_structured` | 300 s | 1 285 962 | 2 803 / 7 807 | 456 MB | none |
| `cube_lut` | 600 s | 23 324 144 | 288 / 1 433 | 344 MB | none |
| `font_register` | 600 s | 854 421 | 558 / 1 108 | 445 MB | none |

## Observations

### `project_load`
Its coverage is low by design. Random mutations break the header and index CRCs, so almost every input stops at the checksum checks. That validates the checks themselves.

`project_structured` was added to get past them. It rebuilds valid containers from fuzzed resources, which reaches the manifest, layer, mask and tile decoders, and almost quadruples the coverage.

### `decode_image`
Its peak RSS approached the 2 GiB limit without exceeding it. The decoders run with `max_alloc = 128 MiB`; the rest is libFuzzer's corpus and the allocator retaining memory across 1.26 million iterations.

There were no crashes in any target. Each target stays in the regression workflow: rerun it after changing the corresponding parser.

## Limitations

- These are short campaigns: minutes, not days. Continuous fuzzing (for example OSS-Fuzz-style infrastructure) is not set up.
- The image decoders are third-party crates (`image`, `png`, `zune-jpeg`, `image-webp`, `gif`, `tiff`, `exr`), which have their own fuzzing upstream. These runs test RasterVeil's limits and its integration with them.
