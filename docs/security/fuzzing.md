# Fuzzing results

The targets are described in `fuzz/README.md`. All runs used cargo-fuzz 0.13.2 with libFuzzer, the release profile and debug assertions, on 2026-12-08. The flags were `-rss_limit_mb=2048 -timeout=10`, with one job per target, run at low priority on the shared host.

| Target | Duration | Executions | Coverage (edges / features) | Peak RSS | Crashes, timeouts, OOMs |
|---|---|---|---|---|---|
| `decode_image` | 600 s | 1 264 259 | 9 164 / 23 225 | 2 022 MB | none |
| `project_load` | 600 s | 10 288 341 | 768 / 1 063 | 464 MB | none |
| `project_structured` | 300 s | 1 285 962 | 2 803 / 7 807 | 456 MB | none |
| `cube_lut` | 600 s | 23 324 144 | 288 / 1 433 | 344 MB | none |
| `font_register` | 600 s | 854 421 | 558 / 1 108 | 445 MB | none |
| `psd_load` | 300 s | 71 413 | 1 886 / 5 608 | 494 MB | none |
| `psd_load` (`-max_len=65536`) | 300 s | 187 313 | 1 618 / 4 570 | 390 MB | none |
| `ora_load` | 300 s | 204 356 | 2 472 / 6 985 | 331 MB | none |
| `icc_profile` (2026-12-15) | 300 s | 18 339 | 1 761 / 4 042 | 354 MB | none |
| `decode_image` with DNG seeds (2026-12-15, first run) | ≈ 257 s (stopped) | 299 693 | 13 823 / 34 426 | 394 MB | 1 timeout (OpenEXR, fixed) |
| `decode_image` with DNG seeds (2026-12-15, after the fix) | 600 s | 422 828 | 14 569 / 36 416 | 301 MB | none |

## Observations

### `psd_load` and `ora_load`
Their seed corpora include files written by RasterVeil, by psd-tools and by Python's `zipfile` (see `fuzz/README.md`). The first `psd_load` run kept the large seeds (up to 1.3 MB), which limited it to about 240 executions per second. A second run with inputs capped at 64 KiB reached 620 per second.

### `icc_profile`
It was run on 2026-12-15, with the same flags. Its seeds are the 72 profiles under 64 KiB in Ubuntu's `/usr/share/color/icc`: RGB, gray, CMYK, Lab and named-color profiles from `icc-profiles-free` and related packages.

It runs about 60 inputs per second, slower than the other targets, because every readable profile builds at least one moxcms transform with 64Ki-entry tables. An earlier run managed 24 inputs per second. It used a smaller corpus of eight generated profiles, and a parser that built up to eight transforms per profile.

### `decode_image` and DNG
On 2026-12-15 the target was run again after DNG support was added, with five synthetic DNG seeds added to the corpus. They cover both byte orders, SubIFDs, lossless JPEG tiles, Deflate, profile tags and the three opcode lists; `write_fuzz_seeds` writes them (see `fuzz/README.md`). Coverage rose from 9 164 to over 14 000 edges.

The first run stopped after about 257 seconds (its execution count over its reported rate) on a timeout. The input was not a DNG: it was a 717-byte OpenEXR header with a display window of 17 × 11 pixels and a data window of 17 × 33 554 443. The `image` crate sizes its output by the display window, but the `exr` crate walks every line of the data window before it notices that the data is missing. That took 1.5–2 s natively and over 10 s in the instrumented build. The fix is `crates/engine-codecs/src/exr_header.rs`: before decoding, the engine reads the header and checks the data window of every part against the decode limits. The input is kept in the local corpus, and a unit test reproduces it. The second run, with the fix, found nothing in 600 seconds.

### `project_load`
Its coverage is low by design. Random mutations break the header and index CRCs, so almost every input stops at the checksum checks. That validates the checks themselves.

`project_structured` was added to get past them. It rebuilds valid containers from fuzzed resources, which reaches the manifest, layer, mask and tile decoders, and almost quadruples the coverage.

### `decode_image`
Its peak RSS approached the 2 GiB limit without exceeding it. The decoders run with `max_alloc = 128 MiB`; the rest is libFuzzer's corpus and the allocator retaining memory across 1.26 million iterations.

There were no crashes in any target. Each target stays in the regression workflow: rerun it after changing the corresponding parser.

## Limitations

- These are short campaigns: minutes, not days. Continuous fuzzing (for example OSS-Fuzz-style infrastructure) is not set up.
- The image decoders are third-party crates (`image`, `png`, `zune-jpeg`, `image-webp`, `gif`, `tiff`, `exr`), which have their own fuzzing upstream. These runs test RasterVeil's limits and its integration with them.
