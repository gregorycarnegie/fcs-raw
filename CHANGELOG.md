# Changelog

Notable changes to fcs-raw, newest first, in the format of
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- `Raw::shot`: the camera's make and model, the lens, ISO, shutter speed, aperture and when
  the photo was taken, as far as the file says.
- `Raw::develop16_in`: 16-bit development into Display P3 or linear ProPhoto RGB, which keep
  colours sRGB clips.
- `Raw::recover_highlights`: set it to develop highlights where one or two colours clipped
  from what the others measured. Off by default.

### Changed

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

[Unreleased]: https://github.com/gregorycarnegie/fcs-raw/commits/main
[0.1.0]: https://crates.io/crates/fcs-raw/0.1.0
