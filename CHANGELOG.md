# Changelog

Notable changes to fcs-raw, newest first, in the format of
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Fixed

- `Dng::encode` no longer panics on a picture whose crop is empty.

## [0.2.0] - 2026-12-28

### Added

- `edit`: an editor. `DevelopParams` are the settings, saved as versioned JSON; `Editor` renders
  them whole, in part or small, on a worker that can be stopped. White balance, exposure, tone,
  curves, colour, detail, noise, lens corrections, crop, perspective, masks, and two demosaics of
  higher quality.
- `metadata`: EXIF, IPTC, XMP and eight makers' notes; `Sidecar` for settings, rating and keywords
  beside a photo; and `updated`, a copy of a JPEG, TIFF or DNG with its XMP changed, or without its
  place and serial numbers.
- `export`: JPEG, PNG, TIFF and JPEG XL with colour profile, metadata and thumbnail; and `Dng`, a raw
  image saved as DNG.
- `inspect`: what a file holds, and its previews, without decoding it.
- `IccProfile` and `IccTransform`: any device's colours, soft proofs and out-of-gamut warnings.
- `ColorProfile`: camera profiles, a DNG's own or a DCP file, with a third light and gain tables.
- `Raw::floats`: the samples of floating-point DNGs as they are, not rounded to 16 bits.
- All 14 DNG opcodes. Those that were missing stopped a file from opening.
- Adobe RGB, BT.2020, ACES AP1 and linear sRGB, beside the spaces there were.
- `Raw::shot`: the camera's make and model, the lens, ISO, shutter speed, aperture and when
  the photo was taken, as far as the file says.
- `Raw::develop16_in`: 16-bit development into Display P3 or linear ProPhoto RGB, which keep
  colours sRGB clips.
- `Raw::recover_highlights`: set it to develop highlights where one or two colours clipped
  from what the others measured. Off by default.

- Features `edit`, `export`, `icc`, `jxl` and `metadata`, all on by default. With
  `default-features = false` the crate only decodes and develops, and brings 28 crates, not 61.

### Changed

- Reading DNGs compressed with JPEG XL is now the feature `jxl`. Programs that turn default features
  off need to name it.
- Bayer files develop with a better demosaic: edges keep their colour, with less zipper pattern
  and coloured noise. Developing takes about a quarter longer.
- Samsung SRW, Canon CR3 and Nikon NEF files and uncompressed 10-, 12- and 14-bit samples
  decode faster, and every camera format's colour is fitted faster. SRW, CR3 and NEF colour is
  now fitted to a smaller preview in the file, which changes it slightly; the raw samples are
  the same.
- Canon's C-RAW files, the smaller of the two kinds of CR3, decode up to a fifth faster on all
  cores.
- Canon, Nikon, Sony, Fujifilm and Panasonic files' colour leans on their own maker's sensors
  as measured in a laboratory. On photos of colour charts the median error falls by a sixth.
- Colour of camera formats is closer to calibrated. Files without a preview (many CRW, FFF,
  MRW, MOS and DCR) are no longer washed out, Hasselblad's 3FR and FFF use the white balance
  and matrix they hold, and scenes of few colours skew the rest less.

### Fixed

- DNGs that say version 1.0 and hold 16-bit lossless JPEG, as Xiaoyi's YIAC 3 writes, decode without
  broken tiles. The bits of their largest differences were skipped.
- DNG opcodes are applied in the order the file lists them. Files with several kinds in one list, as
  DJI's Osmo Action writes, develop differently.
- DNG profiles whose hue map or look table works on sRGB-encoded brightness develop with the right
  brightness. Its scale was applied to linear light.
- Linear DNGs with a look table and no tone curve get Adobe's usual one, which that table is made for.
- DNGs whose two calibrations are far apart no longer get the colours of a wrong light, when the search
  for the shot's light swung between two.
- Compressed Fujifilm RAF files decode on rayon's current pool, so they keep to its number of
  threads. They started one of their own for each stripe of the image.
- Sony ARW files from before about 2017 and the DSC-R1's SR2, the Hasselblad Lunar and Nikon
  Coolpix NRW files develop with their own black level. It was read as 0, which left a purple
  or grey veil over the shadows.
- Most Panasonic RW2 and Leica RWL files develop with the right black level, so dark photos keep
  their colour. It was read 15 levels low, which greyed them, and in some files was measured from
  the edge of the picture, which tinted them.
- Pentax PEF, Samsung NX1 and NX500, Epson R-D1, Kodak DCS 520 and 560 and Canon EOS D2000 files
  develop with their own black level. It was read as 0, which left a purple or grey veil.
- Photos taken with the camera set to black and white develop in colour by the white balance
  the file states, as most makers' do. Their preview is grey, which left them tinted or with
  red and blue swapped.
- Samsung NX300, NX300M, NX2000 and Galaxy NX files no longer come out green and purple: they
  state another sensor's colour filter, which is now checked against the photo.
- Fujifilm's EXR compacts (F550 to F900, HS20 to HS33, X10, X-S1, XF1), the X100, and X-T5 and
  X-M5 files cropped to 16:9 develop with the black level they state. It was read from outside
  the picture, which left them washed out in the wrong colours. X-Pro1 files no longer come out
  pale and banded: how their samples are packed is read from the file.
- Sony ARQ files, which merge four pixel-shift photos, decode to three-colour linear RGB. They
  were read as a mosaic and came out as noise.
- Kodak DCS 520 and 560 and Canon EOS D2000 files are no longer pale with lavender whites:
  their samples are stored compressed in tone, and are now expanded by the curve in the file.
- Nikon small RAW (sNEF) files, as the D4S and D810 write them, decode to three-colour linear
  RGB. They were read as a mosaic and came out as noise.

## [0.1.0] - 2026-12-25

First release.

### Added

- `decode`, and `decode_within` with a size limit, for DNG and the camera makers' own
  formats. The [README](https://github.com/gregorycarnegie/fcs-raw#what-it-decodes) lists them.
- `Raw::develop` to 8-bit sRGB and `Raw::develop16` to 16-bit sRGB.
- Damaged files open with what survives, flagged by `Raw::partial`.
- `Error`, which tells an unrecognized file from an unsupported, oversized or damaged one.

[Unreleased]: https://github.com/gregorycarnegie/fcs-raw/compare/v0.2.0...HEAD
[0.2.0]: https://crates.io/crates/fcs-raw/0.2.0
[0.1.0]: https://crates.io/crates/fcs-raw/0.1.0
