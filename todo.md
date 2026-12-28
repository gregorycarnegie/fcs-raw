# Professional RAW editing and metadata SDK roadmap

The first milestone is a catalog that can inspect a folder, show previews and tell the
user which files support sensor-level edits. The second is a reproducible edit that can
be saved, reopened and exported without changing the original.

Checked items describe this checkout. See the [changelog](CHANGELOG.md) for release
status. API names below are proposals. Each phase ends with a testable result.

## Already available

- [x] [Decode RAW files](src/lib.rs) from bytes with a pixel limit, typed errors and a
  [partial image flag](src/raw.rs) for recoverable damage.
- [x] Read make, model, lens, ISO, shutter speed, aperture and capture time where
  available through [`Raw::shot`](src/shot.rs). Orientation is on `Raw`.
- [x] [Develop](src/develop/mod.rs) Bayer, X-Trans and linear images with controls for
  exposure, camera neutral, tone curve, crop and optional highlight recovery.
- [x] Return 8-bit sRGB or 16-bit sRGB, Display P3 and linear ProPhoto RGB. The caller
  handles orientation and profile tagging. Linear ProPhoto can still include a tone curve.
- [x] Apply [embedded DNG color data](src/dng/colour.rs) and [supported opcodes](src/dng/opcodes.rs).
  Many native formats use [color fitted to the embedded preview](src/develop/fit.rs).
- [x] Run cross-platform tests, fuzz decode and develop, verify selected readers and
  codec loops with Verus, and prove geometry properties with Lean. See [verification scope](README.md#how-it-is-checked).

## 1. Inspect files and extract previews

- [x] Expose `inspect(bytes)` using the existing `Shot::of` readers. Return format,
  dimensions, orientation, capture metadata and available images without decoding pixels.
- [x] Distinguish missing tags, malformed metadata and unsupported formats. Return usable
  fields with warnings when the sensor stream is unreadable.
- [x] Report the image source on inspection and decode. Distinguish mosaic, monochrome,
  linear RAW, standalone rendered images and embedded JPEG fallbacks. Keep damage
  (`partial`) independent of source. Let callers require sensor data.
- [x] List embedded JPEGs and RGB thumbnails with size, encoding, orientation and color
  information where known. Extract a selected preview without decoding every candidate.
- [x] Add bounded `Read + Seek` access. Validate offsets, lengths and nesting. Document
  formats that require a full scan or decompression, including bzip2 wrappers.
- [x] **Acceptance test** — Compare inspection with decode on DNG, NEF, CR3, RAF and JPEG.
  Include a missing preview, truncated pixels with intact metadata and a synthetic Nikon
  HE fallback. Use a counting reader to verify that indexed files skip sensor payloads.

## 2. Make edits reproducible and preserve highlight detail

- [x] Introduce versioned, serializable `DevelopParams` and a render API that borrows
  the source. Separate file defaults from edit overrides, including baseline exposure
  versus relative EV. Support reset, presets and migration of saved settings.
- [x] Add `RgbF32` and a scene-linear rendering path with an explicit working space,
  white point and reference white. Bypass display tone curves, creative looks and
  output clipping. Document sensor saturation and any format-required range limits.
- [x] Audit early clamps in [`Raw::render`](src/develop/mod.rs) and DNG processing.
  Keep valid negative and above-white values through white balance, exposure and
  matrix transforms. Define behavior for NaN, infinity and rendered inputs.
- [x] Preserve floating-point DNG samples before [conversion to integers](src/dng/mod.rs).
  Offer a compatibility path for callers using `Raw::data: Vec<u16>`. Test floating-point
  JPEG XL tiles separately from the existing integer JPEG XL decoder.
- [x] Add as-shot, temperature/tint and grey-card white balance. Sample an unclipped
  neutral region, reject unusable selections and test camera-neutral conversions
  under both calibration illuminants. Document tint units and round-trip tolerance.
- [x] Separate reusable sensor preparation, demosaic, optical corrections, color,
  creative edits and output encoding. Record which corrections decode already applied.
  Invalidate cached stages when an upstream setting changes.
- [x] **Acceptance test** — Render the same source with two recipes, reload the first
  and reproduce its pixels. Check a synthetic exposure ramp above 1.0 and negative
  matrix output before display mapping. Compare existing 8/16-bit APIs with saved
  reference outputs and verify that the source samples remain unchanged.

## 3. Read, reconcile and write metadata

### Structured fields and raw tags

- [x] Keep `Shot` as the summary. Add a typed `Metadata` view and enumerate tags by
  directory, namespace, ID, type and source. Preserve unknown tags and exact rationals.
- [x] Add focal length, 35 mm equivalent, exposure bias and program, metering, flash,
  white balance mode and subject distance.
- [x] Preserve capture subseconds and UTC offsets. Keep a missing offset unknown.
  Read GPS coordinates, altitude, direction and UTC time with their reference tags.
- [x] Read artist, copyright, description, software and body/lens serial numbers.
- [x] Close the [documented gaps](README.md#what-it-decodes) for Leaf MOS, ARRI ARI,
  Light LRI, Kodak DCR/KDC ISO and Nikon D1-series ISO where fixtures provide evidence.
- [x] Parse embedded XMP in TIFF/DNG, JPEG, CR3 and RAF. Handle split packets and
  extract ICC profiles from TIFF and multipart JPEG segments.
- [x] Read legacy IPTC IIM and map IPTC Core and Extension fields in XMP, including
  keywords, captions, creator, rights and location.

### MakerNotes and camera-specific data

- [x] Track support by model and firmware with sample files for Nikon, Canon, Sony,
  Fujifilm, Pentax, Olympus/OM and Panasonic. Distinguish unavailable data from zero.
- [x] Expose shutter counts, focus points and AF areas where validated. Preserve
  numeric lens IDs and report ambiguous lens matches.
- [x] Decode picture styles, film simulations, Creative Look, Active D-Lighting, DRO
  and Highlight Tone Priority where present.
- [x] Read maker lens correction coefficients, ISO-dependent noise data and DNG
  `NoiseProfile` with the units and coordinate systems needed by the renderer.

### Sidecars and safe writes

- [x] Read and write XMP sidecars for ratings, labels, keywords and hierarchies,
  captions, rights and supported pick/reject conventions. Store versioned edit
  recipes in an SDK namespace. Document mappings to other editors.
- [x] Define precedence and conflict reporting across sidecar, embedded XMP, IPTC
  and EXIF. Preserve unrelated namespaces, arrays and language alternatives.
- [x] Write sidecars atomically and detect concurrent modifications. Keep original
  RAWs untouched by default. Offer explicit removal of location and identifiers
  from exports, including duplicate tags and embedded previews.
- [x] Add opt-in JPEG, TIFF and DNG metadata updates on a copy. Preserve image
  payloads, MakerNote offsets and unknown data. Refuse layouts that cannot be
  rewritten safely and offer a sidecar instead.
- [x] **Acceptance test** — Compare selected fields against independent ExifTool
  output. Round-trip non-ASCII, conflicting and unknown tags. Simulate interrupted
  writes, check original bytes and image payloads, and verify redacted exports.

## 4. Calibrate color and correct optics

### Camera profiles and DNG rendering

- [x] Load standalone DCP profiles using the existing matrix, hue/saturation map,
  look table, tone curve and exposure-offset logic. Validate camera compatibility.
- [x] Offer calibrated, neutral and preview-matched rendering. Report which profile
  or fallback was used. Check calibrated color across different camera picture styles.
- [x] Check `CameraCalibrationSignature` against `ProfileCalibrationSignature`.
  Support third-illuminant matrices, calibration, illuminant data and hue/saturation
  maps. Recompute interpolation when white balance changes.
- [x] Implement DNG 1.6 `ProfileGainTableMap` and 1.7 `ProfileGainTableMap2` with
  precedence tests. Follow the [Adobe DNG specification](https://helpx.adobe.com/camera-raw/desktop/dng-and-file-formats/digital-negative.html)
  for profile processing and opcode order.
- [x] Test mixed opcode lists against a reference implementation. Apply list 1 to
  stored samples, list 2 after linearization and list 3 after demosaic. Check the
  existing early application of list 3 gains with spatially varying maps and warps.
- [x] Add `WarpFisheye` (2), `TrimBounds` (6), row/column deltas (10/11), row/column
  scales (12/13) and `WarpRectilinear2` (14), including its fallback warp rule.
  Keep rejecting unknown required opcodes and skipping unknown optional ones.

### Sensor, lens and output profiles

- [x] Detect hot/dead pixels and correct green-channel imbalance on affected sensors.
- [x] Correct lateral chromatic aberration, purple fringing, distortion and vignetting.
  Reconcile MakerNotes, DNG corrections and external Lensfun or LCP profiles so each
  correction runs once. Check profile redistribution rights before bundling data.
- [x] Add linear sRGB, linear Display P3, linear Rec. 2020, ACEScg and ACES2065-1
  working spaces. Add Adobe RGB output and test white-point adaptation.
- [x] Support ICC v2/v4 matrix/TRC and LUT transforms, display conversion and
  soft proofing. Expose rendering intent and out-of-gamut warnings.
- [x] **Acceptance test** — Track median and worst-patch ΔE00 on held-out charts
  under multiple illuminants. Record profile, camera and thresholds. Test distortion
  on grids, vignetting on flat fields and channel alignment on high-contrast edges.

## 5. Build interactive editing and image-quality controls

### Global and local edits

- [x] Add contrast, highlights, shadows, whites, blacks and master/per-channel point
  and parametric curves. Test neutral settings and smooth gradients.
- [x] Add vibrance, saturation, HSL mixer, split toning, color grading, local contrast,
  clarity and dehaze. Check skin tones, halos and hue continuity.
- [x] Offer configurable filmic display mapping with toe, shoulder and highlight
  desaturation. Evaluate AgX and ACES transforms with reference images.
- [x] Support crop, straighten, arbitrary rotation and perspective correction.
  Specify coordinates across sensor crop, lens warp, EXIF orientation and display.
- [x] Add linear and radial gradients, brush masks and luminosity/hue ranges.
  Persist mask geometry, feathering and local edits across preview and export.

### Demosaic and detail

- [x] Keep the current directional Bayer path as the speed baseline. Compare RCD,
  AMaZE or LMMSE for Bayer and one/three-pass Markesteijn for X-Trans. Evaluate
  clean-room implementations on detail, moiré, false color, memory and latency.
- [x] Add optional chroma filtering and spatial highlight reconstruction alongside
  [the current per-pixel recovery](src/develop/mod.rs). Test one, two and three
  saturated channels and transitions into unclipped areas.
- [x] Add raw/scene-linear luminance and chroma denoising guided by ISO and noise
  profiles. Separate capture sharpening from output sharpening after resizing.

### Preview performance

- [x] Add reduced-resolution Bayer and X-Trans previews and region-of-interest
  rendering. Include neighboring pixels required by filters and geometric warps.
- [x] Bound cache and scratch memory, expose progress and cancellation, and discard
  stale renders when a newer edit wins. Benchmark cold opens and repeated edits.
- [x] Measure median and p95 slider-to-preview latency on named hardware at recorded
  source and preview sizes. Evaluate 60 fps on proxies and an optional `wgpu`
  backend against the CPU reference after profiling.
- [x] **Acceptance test** — Compare stitched tiles and zoomed regions with full-frame
  crops within a documented tolerance. Check seams, mask placement, cache invalidation,
  cancellation and peak memory on representative 50–100 MP images.

## 6. Export images and stabilize the SDK

- [x] Export 8-bit JPEG, 8/16-bit PNG and TIFF, and JPEG XL with explicit bit depth,
  ICC profile and metadata policy. Apply orientation once and update dimensions,
  orientation tags and thumbnails after crop or rotation.
- [x] Treat DNG writing separately. Define supported mosaic and linear inputs,
  preserve calibration and required opcodes, and validate reopened samples.
- [x] Publish Rust examples for folder inspection, preview selection, editing,
  sidecar sync, batch rendering and export. Document limits, errors, cancellation,
  thread-pool use, compatibility guarantees and recipe migrations.
- [x] Evaluate separate C ABI and Python binding crates. Specify buffer ownership,
  error propagation and version negotiation while keeping the Rust core safe.
- [ ] **Acceptance test** — Open exports in independent readers. Compare pixel values
  using codec-appropriate tolerances, check profiles, orientation and metadata, and
  run the documented end-to-end examples on Windows, macOS and Linux.
  Done on Windows and Linux (December 2026, see [docs/EXPORT.md](docs/EXPORT.md)).
  Left: macOS, where the code is only type-checked so far. The CI job "Test
  (macos-latest)" runs `tests/end_to_end.rs`: tick this once it passes.

## Checks for every release

- [x] Keep `#![forbid(unsafe_code)]` and the clean-room MIT OR Apache-2.0 licensing
  policy. Record provenance for algorithms, profiles, fixtures and dependencies.
- [x] Fuzz new parsers and writers with truncated, oversized and cyclic inputs. Bound
  allocations, decompression, XML nesting and tag counts. Disable external XML
  entity resolution. Extend Verus and Lean coverage and document unproved paths.
- [x] Follow the [Nikon HE and HE* rules](docs/NIKON_HE.md#rules-for-contributors).
  Use the full-size embedded JPEG or return `Unsupported`. Exclude TicoRAW/JPEG XS
  decoders, including plugins and dependencies. Use marker bytes and zeros in tests.
- [x] Run formatting, Clippy, tests, documentation, packaging and proof checks.
  Record actual fixture counts for [DNG parity](tests/rawler_parity.rs) and flag
  runs without `FCS_RAW_SAMPLES` as skipped.
- [x] Track full sensor decodes, linear RAWs, rendered fallbacks, damaged files and
  refusals separately in corpus reports. Compare decode and render time, peak memory
  and image-quality regressions against the previous release on the same fixtures.
