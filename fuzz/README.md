# Fuzzing

Every parser that reads untrusted bytes has a [cargo-fuzz](https://github.com/rust-fuzz/cargo-fuzz) target. The targets need a nightly toolchain:

```sh
rustup toolchain install nightly --profile minimal
cargo install cargo-fuzz
cargo +nightly fuzz run decode_image -- -max_total_time=600 -rss_limit_mb=2048
```

| Target | Input | Code under test |
|---|---|---|
| `decode_image` | arbitrary bytes | `engine_codecs::decode` with tight limits: PNG, JPEG, WebP, GIF, BMP, TIFF, OpenEXR, DNG (TIFF structure, lossless and DCT JPEG, Deflate, opcode lists, development) |
| `project_load` | arbitrary bytes | `.rvl` container header, index, checksums; `read_thumbnail`; `load` |
| `project_structured` | length-prefixed resources | manifest JSON, layer, mask and tile decoding behind valid checksums |
| `cube_lut` | UTF-8 text | `.cube` 3D LUT parser |
| `font_register` | arbitrary bytes | TrueType/OpenType font loading (user-supplied fonts) |
| `psd_load` | arbitrary bytes | PSD/PSB reader: resources, layer records, tagged blocks, RLE and ZIP channels, flattened image |
| `ora_load` | arbitrary bytes | OpenRaster reader: ZIP directory, inflate, `stack.xml`, layer PNGs |
| `icc_profile` | arbitrary bytes | ICC profile parsing (moxcms, with size limits), validation, built-in space matching, transform construction and conversion |

Seed corpora were generated with the engine's own encoders: one image per format, sample projects, a LUT and a bundled font. The PSD and ORA seeds include files written by RasterVeil, by psd-tools (raw, RLE, ZIP and ZIP-with-prediction channels, groups) and by Python's `zipfile`. The DNG seeds are the synthetic files of the engine's DNG tests, written with `RV_DNG_SEEDS=<dir> cargo test -p engine-codecs write_fuzz_seeds -- --ignored`.

The `corpus/`, `artifacts/` and `target/` directories are git-ignored. Recorded results are in `docs/security/fuzzing.md`.
