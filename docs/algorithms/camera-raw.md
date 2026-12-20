# Camera Raw Filter, DNG and Proprietary Camera RAW Import

Implementation:

- `crates/engine-filters/src/camera_raw.rs`: the Camera Raw Filter.
- `crates/engine-codecs/src/dng/`: DNG decoding and development.
- `crates/engine-codecs/src/raw.rs`: proprietary camera RAW decoding (CR2, NEF, ARW, ORF, PEF, RW2, SRW, RAF).
- `crates/engine-color/src/adapt.rs`: chromatic adaptation, shared by both.

No step uses a learned model.

## Opening a DNG or Proprietary Camera RAW

DNG and proprietary camera RAW files (Canon CR2, Nikon NEF, Sony ARW, Olympus ORF, Pentax PEF, Panasonic RW2, Samsung SRW and Fujifilm RAF) open like any image (File ▸ Open, drag and drop). The engine develops the sensor mosaic into a 16-bit Adobe RGB (1998) document and the web app opens the Camera Raw Filter over it, as Photoshop opens Camera Raw. OK applies the adjustments; Cancel keeps the default rendering.

Placing a DNG or RAW into an open document (File ▸ Place) develops it the same way and converts it into the document's working space.

Proprietary RAW decoding covers:

- **Canon CR2**: Lossless JPEG raw strip decoding with CR2 vertical slice unscrambling (`tag 0xC640`).
- **Sony ARW**: uncompressed 12/14/16-bit and ARW2 11-bit delta-compressed 16-pixel blocks (`compression 32767` with Sony tone curve `0x7010`).
- **Nikon NEF, Pentax PEF, Samsung SRW, Olympus ORF (`IIRO`/`IIRS`)**: uncompressed 8–16-bit packed, Lossless JPEG (SOF3) and Deflate CFA strips.
- **Panasonic RW2 (`II\x55\x00`)**: uncompressed 12/14/16-bit and Lossless JPEG CFA strips with RW2 active area, black levels and WB tags.
- **Fujifilm RAF (`FUJIFILMCCD-RAW `)**: bare CFA blocks and embedded-TIFF CFA sections, supporting both 2×2 Bayer and 6×6 X-Trans patterns.
- **Calibration**: built-in D65 XYZ → Camera color matrices for major Canon, Nikon, Sony, Fujifilm, Olympus/OM, Pentax/Ricoh, Panasonic and Samsung bodies; unknown bodies fall back to neutral daylight calibration with a warning.
- Vendor-specific proprietary Huffman variants (such as Nikon NEF compression `34713` or Canon CR3 HEIF/CRX) report a clear error recommending Adobe DNG Converter.

### Pipeline

The steps follow the DNG 1.7.1 specification (chapter 6, *Mapping Raw Values to Linear Reference Values*; chapter 7, opcode lists) and the baseline rendering of the DNG SDK.

1. **Raw IFD.** IFD 0, its chain and two levels of SubIFDs are searched for the full-resolution image: NewSubfileType 0 with CFA (32803) or LinearRaw (34892) data, the largest when there are several. Previews, depth maps and semantic masks are skipped.
2. **Samples.** Strips or tiles, decoded in parallel:
   - uncompressed, 8–16 and 32 bits, packed most significant bit first;
   - lossless JPEG (ITU-T T.81 process 14, predictors 1–7, point transform, restart intervals), mapped onto the tile sample by sample as DNG requires;
   - sequential Huffman DCT JPEG with 8- or 12-bit samples (compression 7 written by some CinemaDNG cameras);
   - Deflate with the horizontal predictors (TIFF 2, DNG 34892/34893) and the floating point predictors (TIFF 3, DNG 34894/34895);
   - 16-, 24- and 32-bit floating point samples;
   - lossy JPEG (34892, 8-bit LinearRaw).

   JPEG XL compression (DNG 1.7) is rejected with a message.
3. **Linearization.** Per sample: LinearizationTable, then BlackLevel (its repeat pattern anchored at the active area), BlackLevelDeltaH and BlackLevelDeltaV are subtracted. The result is divided by WhiteLevel minus the largest black level and clipped to 0–1. The image is cropped to the ActiveArea.
4. **Opcode list 2** (on the raw mosaic) and **opcode list 3** (after demosaicing). Supported: GainMap, MapTable, MapPolynomial, DeltaPerRow/Column, ScalePerRow/Column, FixVignetteRadial, WarpRectilinear and WarpFisheye. Values are clipped to 0–1 after each opcode. A warp at the end of list 3 is applied while the output is sampled (bilinear), so the image is resampled once. Other opcodes, and the whole of list 1, are reported as warnings and not applied.
5. **Demosaicing.**
   - 2×2 Bayer patterns: Malvar, He and Cutler (ICASSP 2004), bilinear interpolation corrected by the Laplacian of the sampled color (5×5 kernels, mirrored edges).
   - Other patterns (X-Trans and the like): green from the nearest green samples, then red and blue from the averaged color difference to that green.
6. **Camera profile** (three-color sensors; monochrome images are rendered as gray):
   - The white point comes from AsShotNeutral, found iteratively as in the DNG SDK, or from AsShotWhiteXY.
   - ColorMatrix, CameraCalibration and ForwardMatrix of the two calibration illuminants are interpolated in inverse color temperature. CameraCalibration is used only when its signature matches the profile's.
   - With forward matrices: camera → XYZ D50 = FM · D · (AB · CC)⁻¹, where D maps the reference neutral to 1. Without: the inverse of the color matrix composed with a Bradford adaptation from the white point to D50.
   - Camera values are clipped at the camera white, so clipped highlights stay neutral.
7. **Rendering**, in linear ProPhoto RGB as in the DNG SDK:
   1. ProfileHueSatMap (the two illuminants' tables interpolated);
   2. BaselineExposure plus BaselineExposureOffset;
   3. ProfileLookTable;
   4. ProfileToneCurve (natural cubic spline), applied with the SDK's hue-preserving RGB tone method.

   HSV tables index hue, saturation and value trilinearly. The sRGB table encoding is supported. Negative exposure uses the SDK's darkening curve.
8. **Default crop** (DefaultCropOrigin/Size), then the **orientation** of IFD 0.
9. **Output**: Adobe RGB (1998), 16 bits per channel, with its ICC profile. The document takes Adobe RGB as its working space.

### Differences from Adobe Camera Raw

- When the file has no ProfileToneCurve, Adobe applies its own default curve; this table is not published. RasterVeil keeps the scene-referred values instead. Below 0.8 they are unchanged; above, an exponential shoulder (slope 1 at 0.8) brings what BaselineExposure pushed past white back to 1. Such images therefore look flatter than in Adobe Camera Raw until Contrast, Whites or Blacks are raised. Phone DNGs and many camera DNGs carry their own tone curve and are not affected.
- Camera Raw adjustments are applied to the rendered 16-bit image, not to the raw data. Highlights clipped by the default rendering cannot be recovered by lowering Exposure.
- Not supported: DefaultScale (non-square pixels; reported), DefaultUserCrop, the DNG 1.6 third illuminant and IlluminantData, profile embedding of ExtraCameraProfiles (the default profile is used), semantic masks, enhanced (DNG 1.5) images, four-color sensors, staggered layouts, BayerGreenSplit, and the bad pixel and TrimBounds opcodes.

### Verification

- Unit tests (`crates/engine-codecs/src/dng/`) build DNG files with a small TIFF writer and a lossless JPEG encoder. A camera whose channels are linear Adobe RGB must render the original colors in every container variant: little and big endian, SubIFDs, lossless JPEG tiles, packed 12-bit with linearization and black level patterns, Deflate with both predictors, half floats. Further tests cover white balance neutrality, color matrix against forward matrix, exposure, tone curve, hue/saturation maps, opcodes, orientation (checked against the `image` crate), demosaicing of linear fields, and damaged or truncated files.
- Real files: 12 CC0 DNGs from raw.pixls.us were checked locally against LibRaw (rawpy). They include Adobe DNG Converter output (lossless, lossy and linear), Pixel 6 Pro, iPhone XS, Pentax, Leica M8 and M Monochrom (Typ 246), Fujifilm X-Trans, CHDK, Sigma fp and Blackmagic CinemaDNG. The comparison removed the profile looks, tone curve and baseline exposure, which LibRaw does not apply.
  - Exposure matched within 2 % on all files but the CHDK one (0.9).
  - Median channel differences were 0.2–2.6 % for daylight scenes. The tungsten-lit Canon scene differed by up to 6.7 %: LibRaw white balances in camera space with a single matrix, while DNG adapts in XYZ between two.
  - None of these files is part of the repository.

### Performance

Measured on the 10-thread development VPS (native, release build, 2026-12-15):

| File | Pixels | 10 threads | 1 thread |
|---|---|---|---|
| Canon 5D Mark III via DNG Converter (lossless JPEG, hue/sat map and look table) | 22.1 MP | 1.2 s | 7.7 s |
| Pixel 6 Pro (gain maps, lens warp) | 12.4 MP | 0.6 s | 3.5 s |
| Fujifilm X100S (X-Trans) | 16.0 MP | 1.2 s | 9.3 s |

Development needs about 26 bytes per sensor pixel at its peak, so the default 2 GiB decode limit admits mosaic DNGs up to about 80 MP.

Per pixel, the final rendering dominates. The two HSV tables of Adobe profiles cost about 160 ns per pixel on one thread. In headless Chromium on the same machine (multithreaded WebAssembly, 10 threads, production build), the time from choosing a file to the open Camera Raw dialog was 3.4 s for the 22 MP Canon file and 1.4–2.4 s for the Pixel file (two runs each). That time includes reading, development and the first display. The single-threaded build (pages without cross-origin isolation) is several times slower.

## Camera Raw Filter

Filter ▸ Camera Raw Filter… (Shift+Ctrl+A) develops the active pixel layer, or adds a smart filter to a smart object. Every default leaves the image unchanged. The steps follow a raw developer's order:

1. **White balance and exposure**, in linear light. Temperature and Tint describe an illuminant at 6504 K·2^(1.2·t), moved by 0.02·m in Δuv across the Planckian locus along its isotherm. The image is adapted from that illuminant back to the white point with Bradford. Exposure scales by 2^stops.
2. **Dehaze**: dark channel prior (He, Sun and Tang, CVPR 2009). The atmospheric light is the brightest pixel among the 0.1 % with the highest dark channel. The engine estimates it once from a reduced copy of the whole layer, so pieces agree. The transmission is refined with a guided filter.
3. **Tone**, on √Y (a perceptual scale); colors are scaled by the luminance change.
   - Luminance noise reduction: a guided filter with radius 2.
   - Base and detail are split with a guided filter. Highlights and Shadows act on the base; Clarity on mid-frequency detail and Texture on fine detail (split by a Gaussian).
   - Whites, Blacks and Contrast are applied as a tabulated curve; Contrast pivots on middle gray.
4. **Color**, in Oklab (Ottosson 2020):
   - color noise reduction;
   - Vibrance, which protects skin tones and saturated colors, and Saturation;
   - the eight-band color mixer (hue, saturation, luminance), with triangular band weights that sum to 1;
   - Color Grading: shadows, midtones, highlights and global wheels, with Blending and Balance.
5. **Vignette**, relative to the frame: Amount, Midpoint, Roundness, Feather and Highlights.
6. **Sharpening**: unsharp masking of luminance with Detail (halo suppression) and Masking (edges only).

Radii scale with the frame's shorter side, so results look the same at any resolution.

Guided filters with large radii run on a reduced grid aligned to the frame (He and Sun's fast guided filter). The filter reports a halo. The engine develops large layers in 1024-pixel pieces read with that halo, and tests check that the pieces match the whole image.

The frame is the selection's bounds when there is a selection, otherwise the layer. Smart filters develop the whole transformed smart object.

On 4 MP, stages cost 60–300 ms each on 10 threads; all of them together on 12 MP take about 4 s.
