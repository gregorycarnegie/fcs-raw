# Changelog

Notable changes to fcs-raw, newest first, in the format of
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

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
