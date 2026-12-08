# Color management

## What is managed today

### Working space
- Documents are tagged with a color space: sRGB (default), Display P3, Adobe RGB, Rec. 2020 or linear sRGB.
- Pixel values are stored and processed in that space's encoded form.
- `engine-color` defines each space by its primaries, white point (D65) and transfer function. Conversions go through CIE XYZ.

### Linear-light operations
- Exposure, and resampling in linear mode, convert with the IEC 61966-2-1 sRGB transfer functions (or the space's own transfer function).
- All other adjustments operate on encoded values, as professional editors do by default.

### ICC profiles
- Embedded profiles from PNG, JPEG, WebP and TIFF are preserved with the document.
- They are saved in `.rvl` and can be embedded again on export (Export ▸ "Embed color profile").

### 16-bit and 32-bit float documents
- High bit depths keep full precision through every operation.
- Export converts with rounding at the target depth.

## What is not managed (yet)

- **Pixels are not converted through ICC profiles.** Imported pixels keep their encoded values. A file with a non-sRGB profile therefore displays as if it were in the document's tagged space. The profile is still kept, so the round trip is lossless.
- **The viewport is not display-managed.** The canvas shows encoded values as sRGB, which is correct for sRGB documents on sRGB displays.
- **Soft-proofing and CMYK are not implemented.**

These limitations are listed in `IMPLEMENTATION_STATUS.md`.
