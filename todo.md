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

- [x] Add a release job alongside [regular CI](.github/workflows/ci.yml). Keep local tests
  usable without external files. Require `FCS_RAW_CORPUS` for [corpus tests](tests/corpus.rs)
  and `FCS_RAW_SAMPLES` for [DNG parity](tests/rawler_parity.rs) in the release job.
  Reject missing or empty datasets and unexpected sampling via `FCS_RAW_EVERY`.
  **Result** — `.github/workflows/photos.yml`, called for release tags by `ci.yml`, runs
  `tools/corpus/release.ps1` with `FCS_RAW_RELEASE` set: a missing or empty folder, or
  `FCS_RAW_EVERY`, fails it. The photos are private, so it needs a self-hosted runner labelled
  `raw-photos`. One is registered for a single job when a release is due: a release tag waits until it is.
- [x] Version the fixture manifest. Check expected cameras, formats, charts and large images.
  Record discovered, attempted, compared, skipped and refused counts with reasons. Separate
  sensor data, linear RAW and rendered fallbacks. Count damage independently of source.
  **Result** — `tools/corpus/manifest.tsv` has 1,730 files with their size, camera, format and what
  each must give; the report counts found, tried, compared, skipped and refused files with reasons,
  by source, and damage apart.
- [x] Run [the report example](examples/report.rs) on 0.2.0 and the candidate using the same
  fixtures and machine. Save sample and render differences, peak memory, timings and tool
  versions. Review changes by camera before accepting a new baseline.
  **Result** — December 2026, Rust 1.101 on Windows 11, 32 threads. Of 1,730 files none has other samples,
  and none of 1,726 plain renders differs by over 0.1 of 255 levels on average. Decoding and developing 59
  timed files take 99 to 104% of 0.2.0's time in five runs; 736 to 752 MB at the peak, for 746. No camera changed,
  so there was nothing to review by camera.
- [x] **Acceptance test** — Point the job at a missing directory, an empty folder and a test
  set missing a required camera in three separate runs. Each must fail the release job.
  A complete run must attach a comparison report to the candidate without publishing private photos or metadata.
  **Result** — `release.ps1`, run by hand on the photos: it fails on a missing folder, an empty one, and one
  without the EOS R5's photos, each by name. The complete run passes in 7 to 10 minutes, with 29 tests on photos,
  and writes `summary.md`, which has no photo and none of their metadata. It found a wrong timing (the report's
  thread limit reached the timed part) and a test that took any file for a photo; both are fixed. The
  GitHub job passes too, on 0.3.0 in 11 minutes, and attaches the summary. Its log is public, and names the
  runner's computer and folders, but no photo.

### Reopen an edit on another machine

[`DevelopParams`](src/edit/params.rs) stores a DCP name. External lens profiles are supplied
to [`Editor::set_lens`](src/edit/mod.rs) separately. A sidecar alone cannot identify all of
the resources used for a render.

- [x] Save stable identifiers, versions and content fingerprints for external camera and lens
  profiles. Record the resolved calibration when automatic lookup affects a saved edit.
  Allow the host to locate resources without relying on an absolute file path.
  **Result** — `Editor::recorded` puts names, versions and fingerprints of the camera and lens
  profiles and masks in the edit, and the matrix that was looked up. No path is stored.
- [x] Distinguish missing, changed, ambiguous and incompatible profiles. Require explicit
  fallback when exact reproduction is requested. Preserve the original recipe on failure.
  **Result** — `Editor::problems` tells `Missing`, `Changed`, `Ambiguous` and `Incompatible` apart.
  A recorded edit renders with the same or gives an error, unless the caller sets `made_with` to
  `None`; the recipe is never changed.
- [x] Extend [saved-render tests](src/edit/saved.rs) with real Bayer and X-Trans edits,
  old JSON and XMP sidecars, external profiles, masks and crops. Document the migration
  policy for version 1 recipes with only a name or no recorded lens.
  **Result** — Bayer and X-Trans, version 1 JSON and XMP, profiles, masks and crops are in
  `src/edit/saved.txt`; [the guide](docs/GUIDE.md) has the migration policy.
- [x] **Acceptance test** — Move an edit and its profiles to a clean machine. Compare with
  the saved reference at a recorded pixel tolerance. Repeat with a missing lens and a
  different DCP of the same name. Both must report the dependency problem.
  **Result** — Moved from Windows to a clean Linux (WSL) folder: 0 difference, at a tolerance of
  1/2000. The missing lens and the other DCP of the same name were both reported.

## 1. Per-camera color, lens corrections and metadata

### Calibrated camera profiles for non-DNGs

The [24-chart baseline](docs/COLOR.md) uses manufacturer matrices. The median of the
photo medians is ΔE00 2.9 and the worst single patch is 15.3. Keep these charts held out.

- [ ] Capture separate calibration and validation sets under daylight, tungsten and mixed
  light. Include skin tones, saturated cyan, neutral ramps and repeat shots under different
  camera picture styles. Record the illuminant, white balance and exposure normalization.
  **Not done** — needs cameras, charts, lights and people to photograph. No such set was made up.
- [x] Design an optional clean-room camera-profile data source (bundled feature or sibling
  `fcs-raw-profiles` crate). Derive per-camera dual-illuminant matrices from measured spectral
  sensitivities or ColorChecker captures. Record sources and keep LGPL tables out.
  **Result** — `src/dng/measured.rs`, in the crate: two-light matrices for 52 cameras, and 11 more
  with the same sensors, worked out by `examples/calibrate.rs` from the ASWF's rawtoaces-data
  (Apache-2.0). Sources are in [PROVENANCE.md](docs/PROVENANCE.md).
- [x] Integrate automatic per-camera lookup into `Rendering::Calibrated` and `Rendering::Neutral`
  after explicit and embedded profiles, before the manufacturer fallback. Report the exact
  source in `ProfileUsed` and keep previously saved renders reproducible.
  **Result** — After given and embedded profiles, before the maker's. `ProfileUsed` gives
  `Measured` and the camera's row. `measured_colors` is 0 in edits of version 0.2, so they do not
  change.
- [x] **Acceptance test** — Run the same held-out charts with and without the new profiles.
  Publish matched camera counts, per-light and per-camera errors, skin-tone results and
  outliers. Target a median of photo medians below 2.0 and worst patch below 8.0 on covered
  cameras. Keep the full fallback suite and report uncovered cameras separately.
  **Result** — Six of the 24 photos are of covered cameras (five models). Median of medians 2.5
  before and 1.9 after; worst patch 9.6 and 6.9; the two skin patches 2.6 and 3.0, a little worse.
  The other 18 are listed apart. No covered chart is in tungsten light. See
  [COLOR.md](docs/COLOR.md#cameras-with-measured-colours).

- [x] Correct skin in warm light, as version 2 of the measured colours, and check it from spectra at
  every release.
  **Result** — `measured_colors: 2`. ΔE00 of pale, medium and deep skin under bulbs 2.3, 2.3 and 1.8
  before, 0.8, 0.8 and 0.7 after. See [COLOR.md](docs/COLOR.md#skin-in-warm-light).
- [ ] Make version 2 the default, once raw portraits in tungsten, warm LED and mixed light have been
  judged with it and without: pale, medium and deep skin, on several of the measured cameras.
  **Not done** — There are no such portraits here.

### Embedded lens corrections and remaining MakerNotes

- [ ] Decode embedded in-camera lens correction parameters for distortion, lateral chromatic
  aberration and vignetting where the files provide them.
  - [ ] Canon RF / EF (CR3 & CR2 MakerNotes)
    **Not done** — No permitted source says where Canon's correction data is or what it means, and
    nothing was found by fitting.
  - [ ] Nikon Z (NEF MakerNotes)
    **Not done** — Distortion is read and applied (off by 7 to 13 after, 20 to 116 before, in
    [these units](docs/COLOR.md#lenses)). What the block says of vignetting and colour could not be
    told.
  - [x] Panasonic / Leica L-mount & Micro Four Thirds (RW2 / RWL)
    **Result** — Distortion, the only correction the files are known to have. Off by 8 to 26 after,
    13 to 400 before.
  - [x] Olympus / OM System Micro Four Thirds (ORF / ORI)
    **Result** — Distortion and lateral colour; the files are not known to have vignetting. Off by
    5 to 12 after, 35 to 264 before, on the cameras with enough to compare.
- [ ] Expand MakerNote coverage where validated by corpus fixtures.
  - [x] Canon shutter counts and remaining Sony DSLR, SLT, NEX and compact counts where available
    **Result** — 14 more Canon and 28 more Sony models. All 415 counts that ExifTool 13.71 reads
    too are the same. None for Sony's A100 to A700 and compacts, the 1D and 1Ds Mark III, R5 Mark
    II, R6 Mark III and R50 V.
  - [ ] Nikon DSLR / Pentax AF point coordinates where geometry is known
    **Not done** — No permitted source gives the places of the points. Their numbers are given, and
    live view's areas.
  - [x] Broader clean-room `LensId` resolution for common modern lenses that omit `LensModel`
    **Result** — 39 more lenses, each with one name in ExifTool's published tables that a sample
    file's focal length fits.
- [x] Update the [model coverage table](docs/METADATA_MODELS.md) from fixtures and compare
  decoded fields with ExifTool and known camera settings. Keep unknowns distinct from zero.
  **Result** — Written from the sample files; 1,723 of them compared with ExifTool 13.71 in
  [METADATA.md](docs/METADATA.md#compared-with-exiftool). An unknown value is `None`, never 0.
- [ ] **Acceptance test** — Measure straightness, corner brightness and channel alignment
  on real grids, flat fields and edges at several focal lengths. Verify DNG, external and
  embedded corrections take precedence in that order and never apply twice.
  **Not done** — the order and the once-only rule are tested (`every_lens_correction_runs_once`),
  and lenses were measured on a made-up grid and against the cameras' own JPEGs. Nobody has
  photographed a real grid or flat field.

### Metadata writing and privacy

- [x] Support editing extended JPEG XMP that no longer fits one APP1 segment. Test packet
  reassembly, stale extension removal and preservation of unrelated properties. Document
  what is discarded during redaction and keep unsafe layouts on the sidecar path.
  **Result** — Long XMP is split as Adobe's part 3 says, in copies and exports. Reassembly, removal
  of old segments, torn segments and what stays are tested;
  [METADATA.md](docs/METADATA.md#changing-a-copy-of-a-file) says what is lost.
- [x] Test conflicting sidecar writes, interrupted saves, multilingual captions, unknown
  namespaces, duplicate fields and embedded previews across JPEG, TIFF and DNG.
  **Result** — `metadata/sidecar.rs` has the first two,
  `a_change_leaves_the_rest_in_every_kind_of_file` the rest, and `a_changed_copy_keeps_its_photo`
  1,560 real files.
- [x] **Acceptance test** — Reopen changed copies with independent readers. Verify image
  samples, orientation, original file bytes, surviving MakerNotes and expected field changes.
  Seed location and identifier tags in multiple containers and check every copy after
  redaction. Document free text and visible image content outside the redaction scope.
  **Result** — 1,560 of 1,564 files changed and 1,559 redacted, all with the same samples,
  orientation and profile; ExifTool and ffmpeg agreed on copies of 139. Marked places and serial
  numbers in 32 fields of 12 files: none left in any redacted copy.

## 2. Image quality and interactive editing

### Demosaic, denoising and recovery

- [ ] Build a repeatable blind comparison using matched crops from fcs-raw, Lightroom,
  Capture One, DxO and darktable where available. Record versions, profiles, settings and
  output scale. Compare default renders separately from matched exposure and white balance.
  **Not done** — needs Lightroom, Capture One and DxO, and people to judge.
- [ ] Include high-ISO portraits, hair, fabric, foliage, grey rings, deep shadow lifts and
  one-, two- and three-channel clipping. Score texture, false color, halos, skin detail,
  shadow noise and highlight hue. Keep failed examples as regression cases.
  **Not done** — goes with the blind comparison.
- [x] Compare `Fast` and LMMSE on Bayer, and one- and three-pass detail modes on X-Trans.
  On [grey rings](docs/EDITING.md#demosaics), Bayer LMMSE scored 39.6 dB versus 46.6 dB
  for `Fast`. Investigate that trade-off. Evaluate RCD only if a sufficient independent
  description and compatible provenance become available.
  **Result** — In [EDITING.md](docs/EDITING.md#demosaics). The loss on grey rings is in LMMSE's own
  estimates: 28 other weighings reached 40.0 dB, and a perfect choice of direction 44.0, against
  46.6 for `Fast`. The default stays. RCD was not taken up, for want of a description with a
  licence that fits.
- [x] Profile [CPU denoising](src/edit/noise.rs) and test SIMD and multiscale previews.
  The [16-core measurements](docs/EDITING.md#how-fast-it-is) show 1280px proxy p95 of
  70–120 ms and 2560px preview p95 of 210–556 ms. Keep final-quality rendering available.
  **Result** — Small previews take fewer scales, and the work is done in tiles of 192 pixels. 1280
  px p95 is 14 to 24 ms, 2560 px 48 to 296 ms; full-size pictures are unchanged.
- [ ] **Acceptance test** — Run [demosaic](examples/demosaics.rs) and [latency](examples/latency.rs)
  benchmarks on the same inputs before and after changes. Target proxy denoise p95 below
  30 ms on the reference 7950X. Report memory, image-quality trade-offs and blind review
  results by scene before changing defaults.
  **Not done** — the measured part is done: proxy p95 of 14, 24 and 22 ms on the 7950X, under the
  30 ms target. The blind review is not, and no default was changed by taste.

### Optional masking and retouching tools

- [x] Add an **external raster alpha mask** input (e.g. `Kind::Alpha` or attached normalized mask
  plane in upright coordinates) so host apps can feed AI subject/sky/face segmentation straight
  into `LocalEdit` without adding ML dependencies to `fcs-raw`.
  **Result** — `Kind::Alpha` and `Editor::set_alpha`.
- [x] Add **spot healing / sensor-dust removal** (cloning and seamless Poisson/patch healing in
  upright coordinates, stored in `DevelopParams`, applied cleanly across proxy, ROI, and full-res).
  **Result** — `DevelopParams::spots`, healing or cloning.

### Optional display and proofing tools

- [x] Expose fast **histogram, RGB parade / luminance stats, and shadow/highlight clipping masks**
  from `Editor` renders without forcing apps to re-scan or re-render.
  **Result** — `Editor::render_scopes`.
- [x] Expose a direct **soft-proof + out-of-gamut overlay** helper combining `Editor` and
  `IccTransform` for interactive display proofing.
  **Result** — `Editor::render_proof`.
- [x] **Acceptance test** — Check masks and heals across proxy, rotated crop, tiled ROI
  and full-size export. Check histograms against a direct scan and gamut warnings against
  `IccTransform`. Distinguish sensor clipping from clipping in the display space.
  **Result** — `scopes_tests.rs`, `heal_tests.rs` and the alpha tests: proxy, rotated crop, tiles
  and full size agree; histograms equal a direct scan; the overlay equals
  `IccTransform::out_of_gamut`; sensor and display clipping are separate masks.

## 3. Export fidelity and optional compressed or HDR formats

- [x] Track the [independent DNG validation results](docs/EXPORT.md#checked-with-other-programs).
  Reproduce the three validator crashes with originals and rewritten files. Isolate the
  Blackmagic exposure difference and document how to preserve the file's stated exposure.
  **Result** — `dng_validate` 1.7.1 rebuilt on Linux: 265 saved DNGs are valid. Its crashes come
  only when it writes a DNG itself, in its own `exif_tag_set`, for files with an ImageUniqueID: 17
  of 239 originals and 19 rewritten ones; none without metadata. The Blackmagic difference is
  the exposure alone: with the stated one put back, five of five render the same to the last bit.
  [EXPORT.md](docs/EXPORT.md#dng) says how.
- [x] **Acceptance test** — Run the existing export matrix through independent readers.
  Compare lossless samples exactly, measure JPEG error and check orientation, color encoding
  and metadata policy. Record validator crashes separately from successful validation.
  **Result** — Four photos, three of them turned, in 11 colour spaces: ffmpeg reads the samples of
  240 lossless files exactly; 36 JPEGs are 34.6 to 47.9 dB off. Windows reads PNG and TIFF exactly.
  ExifTool finds orientation, profiles and all four metadata policies right. It also found that a
  TIFF without metadata had no resolution: fixed. [All results](docs/EXPORT.md#checked-with-other-programs),
  the validator's crashes apart from them.

### Optional formats

- [x] Add lossless JPEG or JPEG XL tiles to `export::Dng` alongside uncompressed strips.
  Specify which integer and float layouts each encoder accepts. Retain sample verification.
  **Result** — `Dng::compressed`: lossless JPEG for 16-bit samples, deflate for floats, checked
  as before. 1,704 files of the corpus came back to the bit. Median ratio for Bayer and X-Trans
  2.01 (Bayer 2.03, X-Trans 1.65): [by sensor and ISO](docs/EXPORT.md#compressed-samples).
- [x] Add **lossy JPEG XL** quality control (if a suitable safe Rust encoder is available) and
  evaluate **AVIF** output for wide-gamut 10/12-bit web delivery.
  **Result** — No suitable encoder: each found has `unsafe` code, a copyleft licence or C++. Lossy
  JPEG XL is not added. At the same error both formats take a quarter to under a half of a JPEG's
  size: [the evaluation](docs/EXPORT.md#lossy-jpeg-xl-and-avif), which was in 10 bits, not 12.
- [x] Add HDR delivery options.
  - [x] PQ (Rec. 2100 / ST 2084) and HLG transfer curves in `ColorSpace` / `export`
  - [x] ISO 21496-1 / Ultra HDR **gain-map JPEG** export from the unbounded scene-linear render
- [x] **Acceptance test** — Validate compressed DNGs with Adobe `dng_validate` and ExifTool.
  Require bit-exact samples and report size ratios by sensor type and ISO. Target a median
  2× reduction on the agreed Bayer/X-Trans set. Test PQ, HLG and gain maps in independent
  compatible viewers, including SDR fallback, peak luminance and color tagging.
  **Result** — `dng_validate` 1.7.1 finds 265 compressed DNGs valid and ExifTool 33; 1,704 come back
  to the bit, at a median ratio of 2.01 for Bayer and X-Trans. ffmpeg, libultrahdr, ExifTool and
  Chromium read the HDR files' samples, peak and colours rightly, and show the ordinary picture without
  HDR. All on one photo, and none on a display with HDR, which was not at hand.

## 4. Optional GPU and language bindings

Keep `#![forbid(unsafe_code)]` in `fcs-raw`. The [GPU](docs/EDITING.md#would-a-gpu-help)
and [binding](docs/BINDINGS.md) prototypes establish feasibility. Choose a real consumer
and validate its workflow before publishing each companion crate.

### GPU acceleration (`fcs-raw-gpu`)

- [x] Prototype a narrow interface for the `Editor`'s **Place-stage `RgbF32` buffer**
  and prepared color and tone parameters so external backends can accelerate stages 4–5 without
  duplicating demosaic, optics, or caching logic.
  - **Result** — `Editor::stage` and `edit::stage`: the light, places, masks and guide as buffers with a
    key each, the numbers, and the shader. `None` for output sharpening, gain tables, a DNG's late
    corrections and HDR spaces, which stay with the editor.
- [ ] Build and publish `fcs-raw-gpu` (`wgpu`) accelerating the color, tone, curve, mask, and
  display stages for 60 fps 2560px+ previews on low-core-count machines, verified within 1 LSB of
  the CPU reference.
  - **Result** — Built, in `crates/fcs-raw-gpu`; at most 1 level apart in 27 settings × 4 views.
  - **Result, Linux** — Its tests crashed now and then on GitHub, in Vulkan's own loader (1.4.341): it frees the
    drivers that found no card while another thread may be looking through them. Tests in parallel crashed 7 times in 135;
    one at a time, as `companions.yml` now runs them, 0 in 245, and there
    [they pass](https://github.com/gregorycarnegie/fcs-raw/actions/runs/52661051502). A release build in parallel, 0 in 466:
    that is no proof for a program that opens two cards at once.
  - **Not done** — Publishing: it needs a consumer. `fcs-raw` 0.3.0, which has `edit::stage`, is out.
- [x] **Acceptance test** — Measure cold start, transfers, readback, peak memory and p95
  latency on named hardware. For supported adjustments, target 16.7 ms per warm preview
  and at most one 8-bit level of error. Test CPU fallback when no adapter is available.
  - **Result** — December 2026, 2560-pixel previews on a Ryzen 9 7950X with a GeForce RTX 4090, Vulkan:
    p95 5–6 ms with 32 threads; 4–17 ms with 4, where one setting is just over at 17 and single frames took
    up to 23 ms. Start 0.25–0.5 s (1.8 s on DirectX 12), 50 MB up in 5–17 ms, 17 MB back in 7 ms, 645 MB of memory
    and 424 MB on the card. The Radeon in the processor misses the target at 14–30 ms. At most 1 level
    apart on both, on two software renderers and on DirectX 12. Without a card the editor's picture comes back,
    the same. Figures in [BINDINGS.md](docs/BINDINGS.md#graphics-card). No real 4-core machine was tried: the
    threads were limited.

### C ABI (`fcs-raw-capi`) and Python (`fcs-raw-py`)

- [x] Implement and publish `fcs-raw-capi` covering `inspect`, `decode`,
  `Editor` (8/16/f32, ROI, cancel/ticket), `metadata` + `Sidecar`, and `export`.
  - **Result** — Built with all of that, in `crates/fcs-raw-capi`. [0.1.1](https://github.com/gregorycarnegie/fcs-raw/releases/tag/companions-v0.1.1)
    has it for Windows, Linux and macOS, x86-64 and ARM64: a program built from each gives the same picture with the
    shared and the static library. No consumer has tried it yet.
- [x] Generate C headers with `cbindgen` (checked in CI) and test ownership/thread-safety under
  AddressSanitizer / ThreadSanitizer.
  - **Result** — `tests/header.rs` compares it. `check.sh` runs `tests/client.c` under both on Linux: nothing
    found, and a use after free and a race that were planted were. `companions.yml` runs them on GitHub, and
    they pass.
- [x] Implement and publish `fcs-raw-py` (`PyO3`, `abi3` for Python 3.11+) with zero-copy
  `memoryview` / NumPy buffer protocol, GIL release during decode/render, `KeyboardInterrupt`
  cancellation wiring, and prebuilt wheels for Windows, Linux, and macOS (x86-64 & ARM64).
  - **Result** — Built, in `crates/fcs-raw-py`. NumPy shares its memory, another thread waits 18 ms at most, and
    Ctrl+C 0.1 s into a 3.1 s render ends it at 0.16 s. `companions.yml` makes and tests wheels for Windows, Linux and macOS,
    x86-64 and ARM64 each.
  - **Result, publishing** — 0.1.1 is [on PyPI](https://pypi.org/project/fcs-raw/), for glibc 2.28 and later on Linux.
    The x86-64 Linux wheel of 0.1.0 needs glibc 2.43, which few systems have. No consumer has tried it yet, and
    there is no source package, so none for Alpine.
- [x] **Acceptance test** — Run C and Python clients through inspection, editing, sidecar
  conflicts, cancellation and export. Check buffer lifetimes, errors and sample parity
  with Rust. Compare encoded bytes only where the encoder guarantees deterministic output.
  - **Result** — `client.c` (Linux x86-64) and 11 Python tests (Windows and Linux x86-64) pass: samples in 8,
    16 and 32 bits and a PNG's bytes are Rust's. On a small DNG that the tests make.

## 5. Production use and 1.0 API stability

- [x] Exercise an interactive editor and a high-volume batch workflow in Face Crop Studio.
  Include mixed camera folders, damaged images, JPEG fallbacks, concurrent exports and
  rapid slider changes. Track peak memory, cache use, cancellation latency and stale frames.
  - **Result, batch** — Face Crop Studio 3.3.0's CLI, built on the packaged candidate and on the 0.1.0 it
    ships with: 351 files from 62 makers' folders, 24 of them damaged, and 12 of Nikon's High Efficiency
    that open as their embedded JPEGs. Both open the same 335 and find the
    same 8 faces, refuse the same 16, and leave the originals as they were. 9.3–9.7 s and 12.2–13.3 GB, for
    9.0–9.5 s and 10.4–13.7 GB: it opens many files at once.
  - **Result, editing** — Face Crop Studio has no editor of RAW settings, so a small program stood in for
    one: a slider at 60 changes a second on 2560-pixel previews of 45, 102 and 26 MP, with full-size exports
    beside it. 22–38 pictures a second, 34–49 ms after the change at the median; no older picture after a
    newer one; at most 489 MiB kept and 1.4 GB of memory.
  - **Found and fixed** — Overtaken renders took up to 3.2 s to stop when changes came faster than
    renders: now 9 ms at the median, 30 at most, and 1.4 GB for 3.6. Tiles rendered by rayon's own threads
    could wait for each other forever. `metadata::read` took a text file for a photo without metadata.
- [x] Repeat the [large-image tests](tests/corpus.rs) on 40–102 MP files with default
  and constrained caches. Measure total process memory separately from the 512 MiB cache.
  Compare 4-thread and 16-core runs for cold opens, repeated edits and batch throughput.
  - **Result** — Five photos of 40 to 106 MP, on 16 cores (32 threads) and limited to 4 threads. With the
    default cache a 2560-pixel preview opens in 98–172 ms (4 threads: 312–656) and an edit takes 18–29 ms
    (69–161); 102–180 MiB are kept and the process takes 0.5–1.1 GB. With 64 MiB nothing between the
    stages fits: 96–152 ms an edit (280–588), 0.4–0.9 GB. The full-size pictures are the same in all four.
    A batch of 335 photos makes 43 MP of JPEGs a second one at a time and 93 four at a time (4 threads:
    20 and 29). Tables in [EDITING.md](docs/EDITING.md#large-photos-and-a-small-cache).
- [x] Check `cargo package --list` for stray development files. Keep local `examples/zz_*`
  scripts ignored and move reusable benchmarks into documented examples.
  - **Result** — 232 files, 1.1 MB packed: sources, tests and their data, nine examples and the licences.
    No `zz_*` file. `lens.rs` is new among the examples; `calibrate.rs` stays out, as it needs data that is
    not the crate's.
- [x] Audit public types, `#[non_exhaustive]`, error handling, feature dependencies,
  minimum Rust version and recipe migrations against the [compatibility guide](docs/GUIDE.md).
  Test external callers with defaults, no defaults and supported feature combinations.
  - **Result** — `cargo-semver-checks` finds two breaks since 0.2.0, both made here on purpose:
    `ToneParams`, `Sharpen` and `WhiteBalance` are now `#[non_exhaustive]`, as the settings beside them were.
    So **the next release is 0.3.0**. The other types that callers can build are of settled shape. A
    program outside the crate builds and runs with none, each and all of the features, on Rust 1.100. One
    error was not as documented, `metadata::read`'s for what is no photo; that is fixed. Edits of 0.2.0 open
    and keep their look (below).
- [x] **Acceptance test** — Build a downstream application against the packaged candidate.
  Reopen edits from 0.2.0, repeat a batch after cancellation and verify exported pixels,
  metadata and unchanged originals. Record regressions, fixes and remaining limitations.
  - **Result** — Sixty pictures by edits that 0.2.0 saved, of 6 photos: 49 the same, 11 within one 8-bit
    level. A batch of 352 files stopped after 220 left no half-written file. Repeated, it made 334 PNGs and
    JPEGs, the same bytes as in a run that was not stopped, and refused 18. The PNGs hold the samples that
    were rendered, by the `image` crate; neither place nor serial number is in any file, by ExifTool; the
    originals' SHA-256 are as before.
  - **Remaining** — Decoding and encoding cannot be stopped half-way. A program that renders tiles on several
    threads should render one first (`docs/EDITING.md`).

## Checks for every release

Reset these checks for each candidate and link the evidence to its commit.

These are for 0.3.0, at da1d30c, on GitHub: [CI](https://github.com/gregorycarnegie/fcs-raw/actions/runs/52550388857),
[fuzzers](https://github.com/gregorycarnegie/fcs-raw/actions/runs/52550388860),
[companions](https://github.com/gregorycarnegie/fcs-raw/actions/runs/52550388751) and
[photos](https://github.com/gregorycarnegie/fcs-raw/actions/runs/52550981401). What was done by hand was done just
before it was committed; since then the code has changed only in cancelling on the graphics card and in the
histogram of brightness.

0.3.0 was released from 5e1030d, whose crate has the same code: [tests, proofs, photos and publishing](https://github.com/gregorycarnegie/fcs-raw/actions/runs/52608023476)
and [fuzzers](https://github.com/gregorycarnegie/fcs-raw/actions/runs/52607612023) pass there, and so do the companions at
38fee8b, [as 0.1.1](https://github.com/gregorycarnegie/fcs-raw/actions/runs/52627050605). On the photos again no sample or picture differs;
decoding takes 100% of the time and developing 103%, with 740 MB at the peak.

The next release is compared with 0.3.0: what `release.ps1` wrote for 5e1030d is the runner's baseline now.

- [x] Keep `#![forbid(unsafe_code)]` and the MIT OR Apache-2.0 licensing policy for `fcs-raw`.
  [Document provenance](docs/PROVENANCE.md), compatible licenses and redistribution rights
  for algorithms, profiles, fixtures and dependencies.
  - **Result** — The attribute stands and `src` has no `unsafe`. Every dependency's licence is permissive.
    `cargo audit` has one notice, for `chrono`, which only tests use. New algorithms, tables and the measured
    colours (Apache-2.0) are in `PROVENANCE.md`.
- [x] Fuzz every new parser and writer (MakerNotes, lens corrections, compressed DNG, HDR/gain-map
  containers, raster masks) with bounded allocations and nesting limits. Extend Verus and Lean
  proofs for new readers and geometry transforms. Document remaining coverage gaps.
  - **Result** — 827,000 inputs over the three targets, 5 processes each, for 15 minutes and 3 more after the
    last change: no crash, none over 5 s, 2 GB of memory or 512 MB in one allocation.
  - **Result, proofs** — Verus: 32 files hold and 137 broken copies fail. New is the walk over the records of
    CR3's timed metadata, which the shutter count is read from. Lean: new is that straightening's way back
    undoes its way there, of formulas copied by hand and over real numbers, not floats.
  - **Remaining** — The other new readers use proved reads or bounded `get`s, and what they do with those is
    tested and fuzzed only. Exporters but DNG's are fuzzed with 2 x 3 pixels, the C and Python interfaces and the
    shader not at all. [How it is checked](README.md#how-it-is-checked) says so.
- [x] Follow the [Nikon HE and HE* rules](docs/NIKON_HE.md#rules-for-contributors) (full-size
  embedded JPEG fallback or `Unsupported`). Exclude TicoRAW / JPEG XS decoders and streams.
  - **Result** — The 12 High Efficiency files of the photos open as their embedded JPEGs, as in 0.2.0. No lock
    file names a decoder of either.
- [x] Run [CI](.github/workflows/ci.yml) across Windows, macOS and Linux. Include formatting,
  Clippy, nextest, documentation tests, feature checks, packaging, Verus and Lean on their
  configured platforms. Review mutation results for changed modules.
  - **Result, by hand** — Windows 11 and Linux (WSL, Rust 1.100): 2,054 and 2,058 tests and 7 documentation tests
    pass, 1,361 without features. Formatting, Clippy for each set of features, the documentation, the package,
    Verus (Windows) and Lean (Linux) pass too.
  - **Result, mutations** — Over 2,000 of the changed lines tried: each survivor is now caught by a test, or
    left out in `.cargo/mutants.toml` with its reason. Left out untried are 634 minus signs in the table of
    measured colours, which `calibrate.rs` made and no test checks number by number.
  - **Not done, mutations** — They were run here, not by CI: its job stops after 3 hours, in which it tries
    about 130, and this change has over 2,000.
  - **Result, CI** — All pass at da1d30c: the tests and Verus on Windows, Linux and macOS, Lean, the fuzzers, the
    C client under the sanitizers, and the companions' tests and all six wheels.
- [x] Attach the required corpus and parity reports, independent export checks and
  performance comparisons. Record changes to samples, saved renders and metadata behavior
  in the [changelog](CHANGELOG.md).
  - **Result** — Corpus and parity: "Make real-file coverage visible" above. Exported files: sections 3 and 5.
    The changelog has the changes to saved renders and metadata.
  - **Result, 0.3.0** — `summary.md` is attached to the photos run, for 90 days: of 1,730 files none has other
    samples than in 0.2.0, and none of 1,726 pictures is over 0.1 of 255 levels off on average. Decoding takes
    101% of the time and developing 104%, with 752 MB at the peak for 746.
