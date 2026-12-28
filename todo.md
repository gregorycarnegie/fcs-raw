# fcs-raw roadmap from 0.2.0 to 1.0

**Next up** — Make the real-file tests mandatory for release candidates, capture a 0.2.0
baseline, then improve color and detail against it. In parallel, make saved edits portable
before changing profile defaults. Track progress by the acceptance tests below.

| Priority | Work | Evidence |
|---|---|---|
| First | Release validation and recipe portability | A reproducible corpus report and edits that survive a move to another machine |
| Before 1.0 | Color, image quality, metadata reliability and API stability | Held-out comparisons, round trips and real application results |
| As demand warrants | Retouching, HDR, compression, GPU and language bindings | Separate benchmarks and compatibility tests for each addition |

See the [changelog](CHANGELOG.md) for shipped features and the [SDK guide](docs/GUIDE.md)
for compatibility guarantees. Numeric goals below are proposed targets unless marked as
measured results. Record the test conditions and actual results before checking an item off.

## Already shipped in 0.2.0

- [x] **Decoding and DNG** — The [reported corpus run](README.md#how-it-is-checked) opened
  1,726 of 1,729 files, including partial images and rendered fallbacks. Native `Raw::floats`,
  all 14 DNG opcodes, third-illuminant profiles and both profile gain table maps are supported.
  Verus covers selected readers and codec loops. Lean covers geometry and orientation.
- [x] **Inspection & previews** — `inspect` / `inspect_from` with bounded `Read + Seek`,
  `Source` classification, structured `Warning`s, and selective `Preview::extract_from`.
- [x] **Staged editor (`edit`)** — Five-stage `Editor` with a 512 MiB default cache limit, `Ticket`
  cancellation, seamless ROI tiles, proxy downsampling, versioned JSON `DevelopParams`, LMMSE
  Bayer and one- and three-pass X-Trans demosaicing, spatial highlight recovery, noise reduction,
  Lensfun/LCP optics, filmic/AgX tone mapping, Oklab grading, and geometric + range masks.
- [x] **Color and ICC** — Standalone DCP loading, wide linear and display spaces,
  ICC v2/v4 transforms and soft proofing with `moxcms`. Use `Editor` for profile gain tables.
- [x] **Metadata and sidecars** — EXIF, GPS, timestamp offsets, IPTC, XMP and selected
  fields from eight makers' notes. Atomic sidecar updates detect conflicts. JPEG, TIFF and
  DNG updates work on copies. Proofs cover selected byte operations. See the
  [redaction limits](docs/METADATA.md#taking-out-the-location-and-identifiers).
- [x] **Export** — JPEG, 8/16-bit PNG and TIFF with ICC, lossless JPEG XL with named color
  encoding, and uncompressed DNG with sample verification. See [format differences](docs/EXPORT.md).

## First priority — release validation and portable edits

### Make real-file coverage visible

- [ ] Add a release job alongside [regular CI](.github/workflows/ci.yml). Keep local tests
  usable without external files. Require `FCS_RAW_CORPUS` for [corpus tests](tests/corpus.rs)
  and `FCS_RAW_SAMPLES` for [DNG parity](tests/rawler_parity.rs) in the release job.
  Reject missing or empty datasets and unexpected sampling via `FCS_RAW_EVERY`.
- [ ] Version the fixture manifest. Check expected cameras, formats, charts and large images.
  Record discovered, attempted, compared, skipped and refused counts with reasons. Separate
  sensor data, linear RAW and rendered fallbacks. Count damage independently of source.
- [ ] Run [the report example](examples/report.rs) on 0.2.0 and the candidate using the same
  fixtures and machine. Save sample and render differences, peak memory, timings and tool
  versions. Review changes by camera before accepting a new baseline.
- [ ] **Acceptance test** — Point the job at a missing directory, an empty folder and a test
  set missing a required camera in three separate runs. Each must fail the release job.
  A complete run must attach a comparison report to the candidate without publishing private photos or metadata.

### Reopen an edit on another machine

[`DevelopParams`](src/edit/params.rs) stores a DCP name. External lens profiles are supplied
to [`Editor::set_lens`](src/edit/mod.rs) separately. A sidecar alone cannot identify all of
the resources used for a render.

- [ ] Save stable identifiers, versions and content fingerprints for external camera and lens
  profiles. Record the resolved calibration when automatic lookup affects a saved edit.
  Allow the host to locate resources without relying on an absolute file path.
- [ ] Distinguish missing, changed, ambiguous and incompatible profiles. Require explicit
  fallback when exact reproduction is requested. Preserve the original recipe on failure.
- [ ] Extend [saved-render tests](src/edit/saved.rs) with real Bayer and X-Trans edits,
  old JSON and XMP sidecars, external profiles, masks and crops. Document the migration
  policy for version 1 recipes with only a name or no recorded lens.
- [ ] **Acceptance test** — Move an edit and its profiles to a clean machine. Compare with
  the saved reference at a recorded pixel tolerance. Repeat with a missing lens and a
  different DCP of the same name. Both must report the dependency problem.

## 1. Per-camera color, lens corrections and metadata

### Calibrated camera profiles for non-DNGs

The [24-chart baseline](docs/COLOR.md) uses manufacturer matrices. The median of the
photo medians is ΔE00 2.9 and the worst single patch is 15.3. Keep these charts held out.

- [ ] Capture separate calibration and validation sets under daylight, tungsten and mixed
  light. Include skin tones, saturated cyan, neutral ramps and repeat shots under different
  camera picture styles. Record the illuminant, white balance and exposure normalization.
- [ ] Design an optional clean-room camera-profile data source (bundled feature or sibling
  `fcs-raw-profiles` crate). Derive per-camera dual-illuminant matrices from measured spectral
  sensitivities or ColorChecker captures. Record sources and keep LGPL tables out.
- [ ] Integrate automatic per-camera lookup into `Rendering::Calibrated` and `Rendering::Neutral`
  after explicit and embedded profiles, before the manufacturer fallback. Report the exact
  source in `ProfileUsed` and keep previously saved renders reproducible.
- [ ] **Acceptance test** — Run the same held-out charts with and without the new profiles.
  Publish matched camera counts, per-light and per-camera errors, skin-tone results and
  outliers. Target a median of photo medians below 2.0 and worst patch below 8.0 on covered
  cameras. Keep the full fallback suite and report uncovered cameras separately.

### Embedded lens corrections and remaining MakerNotes

- [ ] Decode embedded in-camera lens correction parameters for distortion, lateral chromatic
  aberration and vignetting where the files provide them.
  - [ ] Canon RF / EF (CR3 & CR2 MakerNotes)
  - [ ] Nikon Z (NEF MakerNotes)
  - [ ] Panasonic / Leica L-mount & Micro Four Thirds (RW2 / RWL)
  - [ ] Olympus / OM System Micro Four Thirds (ORF / ORI)
- [ ] Expand MakerNote coverage where validated by corpus fixtures.
  - [ ] Canon shutter counts and remaining Sony DSLR, SLT, NEX and compact counts where available
  - [ ] Nikon DSLR / Pentax AF point coordinates where geometry is known
  - [ ] Broader clean-room `LensId` resolution for common modern lenses that omit `LensModel`
- [ ] Update the [model coverage table](docs/METADATA_MODELS.md) from fixtures and compare
  decoded fields with ExifTool and known camera settings. Keep unknowns distinct from zero.
- [ ] **Acceptance test** — Measure straightness, corner brightness and channel alignment
  on real grids, flat fields and edges at several focal lengths. Verify DNG, external and
  embedded corrections take precedence in that order and never apply twice.

### Metadata writing and privacy

- [ ] Support editing extended JPEG XMP that no longer fits one APP1 segment. Test packet
  reassembly, stale extension removal and preservation of unrelated properties. Document
  what is discarded during redaction and keep unsafe layouts on the sidecar path.
- [ ] Test conflicting sidecar writes, interrupted saves, multilingual captions, unknown
  namespaces, duplicate fields and embedded previews across JPEG, TIFF and DNG.
- [ ] **Acceptance test** — Reopen changed copies with independent readers. Verify image
  samples, orientation, original file bytes, surviving MakerNotes and expected field changes.
  Seed location and identifier tags in multiple containers and check every copy after
  redaction. Document free text and visible image content outside the redaction scope.

## 2. Image quality and interactive editing

### Demosaic, denoising and recovery

- [ ] Build a repeatable blind comparison using matched crops from fcs-raw, Lightroom,
  Capture One, DxO and darktable where available. Record versions, profiles, settings and
  output scale. Compare default renders separately from matched exposure and white balance.
- [ ] Include high-ISO portraits, hair, fabric, foliage, grey rings, deep shadow lifts and
  one-, two- and three-channel clipping. Score texture, false color, halos, skin detail,
  shadow noise and highlight hue. Keep failed examples as regression cases.
- [ ] Compare `Fast` and LMMSE on Bayer, and one- and three-pass detail modes on X-Trans.
  On [grey rings](docs/EDITING.md#demosaics), Bayer LMMSE scored 39.6 dB versus 46.6 dB
  for `Fast`. Investigate that trade-off. Evaluate RCD only if a sufficient independent
  description and compatible provenance become available.
- [ ] Profile [CPU denoising](src/edit/noise.rs) and test SIMD and multiscale previews.
  The [16-core measurements](docs/EDITING.md#how-fast-it-is) show 1280px proxy p95 of
  70–120 ms and 2560px preview p95 of 210–556 ms. Keep final-quality rendering available.
- [ ] **Acceptance test** — Run [demosaic](examples/demosaics.rs) and [latency](examples/latency.rs)
  benchmarks on the same inputs before and after changes. Target proxy denoise p95 below
  30 ms on the reference 7950X. Report memory, image-quality trade-offs and blind review
  results by scene before changing defaults.

### Optional masking and retouching tools

- [ ] Add an **external raster alpha mask** input (e.g. `Kind::Alpha` or attached normalized mask
  plane in upright coordinates) so host apps can feed AI subject/sky/face segmentation straight
  into `LocalEdit` without adding ML dependencies to `fcs-raw`.
- [ ] Add **spot healing / sensor-dust removal** (cloning and seamless Poisson/patch healing in
  upright coordinates, stored in `DevelopParams`, applied cleanly across proxy, ROI, and full-res).

### Optional display and proofing tools

- [ ] Expose fast **histogram, RGB parade / luminance stats, and shadow/highlight clipping masks**
  from `Editor` renders without forcing apps to re-scan or re-render.
- [ ] Expose a direct **soft-proof + out-of-gamut overlay** helper combining `Editor` and
  `IccTransform` for interactive display proofing.
- [ ] **Acceptance test** — Check masks and heals across proxy, rotated crop, tiled ROI
  and full-size export. Check histograms against a direct scan and gamut warnings against
  `IccTransform`. Distinguish sensor clipping from clipping in the display space.

## 3. Export fidelity and optional compressed or HDR formats

- [ ] Track the [independent DNG validation results](docs/EXPORT.md#checked-with-other-programs).
  Reproduce the three validator crashes with originals and rewritten files. Isolate the
  Blackmagic exposure difference and document how to preserve the file's stated exposure.
- [ ] **Acceptance test** — Run the existing export matrix through independent readers.
  Compare lossless samples exactly, measure JPEG error and check orientation, color encoding
  and metadata policy. Record validator crashes separately from successful validation.

### Optional formats

- [ ] Add lossless JPEG or JPEG XL tiles to `export::Dng` alongside uncompressed strips.
  Specify which integer and float layouts each encoder accepts. Retain sample verification.
- [ ] Add **lossy JPEG XL** quality control (if a suitable safe Rust encoder is available) and
  evaluate **AVIF** output for wide-gamut 10/12-bit web delivery.
- [ ] Add HDR delivery options.
  - [ ] PQ (Rec. 2100 / ST 2084) and HLG transfer curves in `ColorSpace` / `export`
  - [ ] ISO 21496-1 / Ultra HDR **gain-map JPEG** export from the unbounded scene-linear render
- [ ] **Acceptance test** — Validate compressed DNGs with Adobe `dng_validate` and ExifTool.
  Require bit-exact samples and report size ratios by sensor type and ISO. Target a median
  2× reduction on the agreed Bayer/X-Trans set. Test PQ, HLG and gain maps in independent
  compatible viewers, including SDR fallback, peak luminance and color tagging.

## 4. Optional GPU and language bindings

Keep `#![forbid(unsafe_code)]` in `fcs-raw`. The [GPU](docs/EDITING.md#would-a-gpu-help)
and [binding](docs/BINDINGS.md) prototypes establish feasibility. Choose a real consumer
and validate its workflow before publishing each companion crate.

### GPU acceleration (`fcs-raw-gpu`)

- [ ] Prototype a narrow interface for the `Editor`'s **Place-stage `RgbF32` buffer**
  and prepared color and tone parameters so external backends can accelerate stages 4–5 without
  duplicating demosaic, optics, or caching logic.
- [ ] Build and publish `fcs-raw-gpu` (`wgpu`) accelerating the color, tone, curve, mask, and
  display stages for 60 fps 2560px+ previews on low-core-count machines, verified within 1 LSB of
  the CPU reference.
- [ ] **Acceptance test** — Measure cold start, transfers, readback, peak memory and p95
  latency on named hardware. For supported adjustments, target 16.7 ms per warm preview
  and at most one 8-bit level of error. Test CPU fallback when no adapter is available.

### C ABI (`fcs-raw-capi`) and Python (`fcs-raw-py`)

- [ ] Implement and publish `fcs-raw-capi` covering `inspect`, `decode`,
  `Editor` (8/16/f32, ROI, cancel/ticket), `metadata` + `Sidecar`, and `export`.
- [ ] Generate C headers with `cbindgen` (checked in CI) and test ownership/thread-safety under
  AddressSanitizer / ThreadSanitizer.
- [ ] Implement and publish `fcs-raw-py` (`PyO3`, `abi3` for Python 3.11+) with zero-copy
  `memoryview` / NumPy buffer protocol, GIL release during decode/render, `KeyboardInterrupt`
  cancellation wiring, and prebuilt wheels for Windows, Linux, and macOS (x86-64 & ARM64).
- [ ] **Acceptance test** — Run C and Python clients through inspection, editing, sidecar
  conflicts, cancellation and export. Check buffer lifetimes, errors and sample parity
  with Rust. Compare encoded bytes only where the encoder guarantees deterministic output.

## 5. Production use and 1.0 API stability

- [ ] Exercise an interactive editor and a high-volume batch workflow in Face Crop Studio.
  Include mixed camera folders, damaged images, JPEG fallbacks, concurrent exports and
  rapid slider changes. Track peak memory, cache use, cancellation latency and stale frames.
- [ ] Repeat the [large-image tests](tests/corpus.rs) on 40–102 MP files with default
  and constrained caches. Measure total process memory separately from the 512 MiB cache.
  Compare 4-thread and 16-core runs for cold opens, repeated edits and batch throughput.
- [ ] Check `cargo package --list` for stray development files. Keep local `examples/zz_*`
  scripts ignored and move reusable benchmarks into documented examples.
- [ ] Audit public types, `#[non_exhaustive]`, error handling, feature dependencies,
  minimum Rust version and recipe migrations against the [compatibility guide](docs/GUIDE.md).
  Test external callers with defaults, no defaults and supported feature combinations.
- [ ] **Acceptance test** — Build a downstream application against the packaged candidate.
  Reopen edits from 0.2.0, repeat a batch after cancellation and verify exported pixels,
  metadata and unchanged originals. Record regressions, fixes and remaining limitations.

## Checks for every release

Reset these checks for each candidate and link the evidence to its commit.

- [ ] Keep `#![forbid(unsafe_code)]` and the MIT OR Apache-2.0 licensing policy for `fcs-raw`.
  [Document provenance](docs/PROVENANCE.md), compatible licenses and redistribution rights
  for algorithms, profiles, fixtures and dependencies.
- [ ] Fuzz every new parser and writer (MakerNotes, lens corrections, compressed DNG, HDR/gain-map
  containers, raster masks) with bounded allocations and nesting limits. Extend Verus and Lean
  proofs for new readers and geometry transforms. Document remaining coverage gaps.
- [ ] Follow the [Nikon HE and HE* rules](docs/NIKON_HE.md#rules-for-contributors) (full-size
  embedded JPEG fallback or `Unsupported`). Exclude TicoRAW / JPEG XS decoders and streams.
- [ ] Run [CI](.github/workflows/ci.yml) across Windows, macOS and Linux. Include formatting,
  Clippy, nextest, documentation tests, feature checks, packaging, Verus and Lean on their
  configured platforms. Review mutation results for changed modules.
- [ ] Attach the required corpus and parity reports, independent export checks and
  performance comparisons. Record changes to samples, saved renders and metadata behavior
  in the [changelog](CHANGELOG.md).
