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

### Changed

- Samsung SRW, Canon CR3 and Nikon NEF files and uncompressed 10-, 12- and 14-bit samples
  decode faster, and every camera format's colour is fitted faster. SRW, CR3 and NEF colour is
  now fitted to a smaller preview in the file, which changes it slightly; the raw samples are
  the same.

### Fixed

- Sony ARW files from before about 2017 and the DSC-R1's SR2, the Hasselblad Lunar and Nikon
  Coolpix NRW files develop with their own black level. It was read as 0, which left a purple
  or grey veil over the shadows.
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
