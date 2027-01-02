# fcs-raw 0.3.0 to 1.0 — Professional RAW editing and metadata SDK

**Next up** — Check portrait color and fine detail on real photographs before changing
rendering defaults. In parallel, make metadata support visible to callers and exercise the
editor in a real application. A camera that opens still needs separate checks for color,
lens corrections and metadata.

| Priority | Work | Evidence for completion |
|---|---|---|
| First | Color, detail, denoising and highlight recovery (§1) | Held-out photographs, blind comparisons and repeatable regression tests |
| Before 1.0 | Lens accuracy, metadata reliability and saved edits (§1–3) | Physical measurements, independent readers and old recipes reopened on another machine |
| Before 1.0 | Downstream use, bindings and API stability (§5–6) | Interactive and batch results, supported API matrix and release reports |
| As needed | Creative tools, new formats and GPU expansion (§2, §4–5) | A host workflow, quality checks and benchmarks for each addition |

The feature lists are proposals. A new codec, creative tool or GPU backend can ship separately
from 1.0. Record the commit, fixtures, settings, hardware and results with each completed check.
Numbers marked as targets are proposed thresholds. See the [changelog](CHANGELOG.md) for
release history and the [SDK guide](docs/GUIDE.md) for compatibility guarantees.

## Shipped through 0.3.0

- [x] **Decoding & DNG** — The [manifest](tools/corpus/manifest.tsv) records 1,729 files.
  Of 1,726 opened, 1,603 give complete sensor data, 101 complete linear RAW, 6 partial sensor
  data, 12 embedded JPEGs and 4 other finished pictures. Three are refused. Keep these counts
  separate when reporting coverage. The decoder supports native `Raw::floats`, all 14 DNG
  opcodes, third-illuminant profiles and both profile gain table maps. Verus checks selected
  readers and codec loops. Lean checks geometry and the straightening formulas.
- [x] **Staged editor (`edit`)** — Five-stage cached `Editor`, `Ticket` cancellation, proxy
  previews and seamless tiles at a given output size. Versioned JSON recipes support
  `Editor::recorded` dependency fingerprints and `Editor::problems`. Editing tools include
  LMMSE Bayer and one- and three-pass X-Trans demosaics, highlight recovery, wavelet denoising,
  Lensfun/LCP and embedded optics, Filmic/AgX/ACES, Oklab grading, geometric, range and external
  masks, spot healing and cloning, scopes and soft proofs.
- [x] **Color & ICC** — DCP loading, dual-illuminant profiles for 52 measured models and 11
  sharing sensors, wide linear, display and HDR spaces, and ICC v2/v4 transforms via `moxcms`.
  [`Rendering::File`](src/edit/params.rs) is the default. `Calibrated` and `Neutral` use
  measured profiles when neither the caller nor the file provides one.
- [x] **Metadata & sidecars** — EXIF, GPS, timestamps, typed IPTC/XMP fields, conflict
  tracking, selected MakerNotes, atomic sidecar saves and extended JPEG XMP. Updates and
  redaction return copies of supported JPEG, TIFF and DNG files. Use sidecars for proprietary
  RAWs. See [metadata behavior and limits](docs/METADATA.md).
- [x] **Export & HDR** — JPEG, 8/16-bit PNG and TIFF, device profiles and CMYK TIFF, lossless
  JPEG XL, PQ/HLG, gain-map JPEGs and lossless compressed DNG. See [export checks](docs/EXPORT.md).
- [x] **Releases** — The [photo comparison](.github/workflows/photos.yml) gates Rust releases.
  C libraries and Python wheels shipped as [companions 0.1.1](docs/BINDINGS.md).

**Since 0.3.0** — [0.4.0](CHANGELOG.md#040---2026-12-31) includes a white-level fix
for dim photos and opt-in `measured_colors = 2` for warm light. New recipes still use `1`.
The [GPU renderer](crates/fcs-raw-gpu/README.md) and the [lossy encoders](crates/fcs-raw-codecs/README.md) are on crates.io.

## 1. Image quality and lens accuracy

### Portraits and camera profiles

The [chart tests](docs/COLOR.md#cameras-with-measured-colours) cover 24 photographs. Only six
from five models exercise the measured profiles, all outside tungsten light. On those six the
median of photo medians improved from 2.5 to 1.9 ΔE00 and the worst patch from 9.6 to 6.9.
Mean error on the two skin patches rose from 2.6 to 3.0. The [warm-light results](docs/COLOR.md#skin-in-warm-light)
for version 2 come from spectra. Real portraits remain the deciding test.

- [ ] **Build a held-out set** — Keep calibration and validation captures separate. Record body,
  lens, illuminant, ISO, exposure, white balance, picture style and profile source. Include
  daylight, tungsten, warm LED and mixed light, neutral ramps, saturated cyan and portraits
  spanning pale, medium and deep skin tones. Keep private photos out of public reports.
- [ ] **Decide whether to promote version 2** — Blindly compare `1` and `2` on multiple measured
  cameras with exposure and white balance fixed. Report preferences and failures by light and
  skin tone. Check nearby reds, fabrics, neutrals and daylight controls. Keep `1` as the default
  while regressions remain unexplained. Reopen saved recipes with `0`, `1` and `2` after any
  default change, including older recipes where the field was omitted.
- [ ] **Expand measured profiles** — Rank uncovered bodies by actual use and observed errors.
  Record the data source and distinguish sensor-sharing assumptions from direct measurements.
  Report median, worst and skin-patch ΔE00 per camera and light, with fallback cameras separate.
  Retain the current six-photo limits of median below 2.0 and worst patch below 8.0.

### Demosaicing, noise and highlights

- [ ] **Build a repeatable comparison** — Render identical Bayer and X-Trans crops in fcs-raw
  and available versions of Lightroom, Capture One, DxO and darktable. Run defaults and matched
  exposure/white balance separately. Record profiles, processing settings, output scale and
  color space. Randomize labels and collect independent scores, ties and reviewer counts.
- [ ] **Turn failures into tests** — Score high-ISO portraits, hair, fabric, foliage, grey rings,
  lifted shadows and one-, two- and three-channel clipping for texture, false color, noise,
  halos and highlight hue. Include dim skies with no stated white level. Keep reproducible
  crops or synthetic equivalents for failures and compare fixes with the previous release.
  - [x] Drawn ones run in every test run: one, two and three clipped channels, grey rings, a sharp grey
    edge, halos, noise in lifted darks, smooth greys, and dim skies with no stated white level.
  - [ ] High-ISO portraits, hair, fabric and foliage: need photographs, and people to score them.
- [x] **Check quality and speed together** — Run [demosaics](examples/demosaics.rs) and
  [latency](examples/latency.rs) on the same inputs before and after each change. Report peak
  memory, detail and false color alongside p95 latency. The [7950X baseline](docs/EDITING.md)
  is 14–24 ms for 1280px proxy denoising. Keep the target below 30 ms and check full-size
  quality separately. Document the trade-offs before changing a default.
  *Done against 0.3.0 on an EOS R5 Mark II and an R8: detail and false colour are the same to the last digit
  for all six filters and ways. 1280px denoising takes 16 ms (p95 18). In 2560px previews the mixer
  takes 7% longer and a mask 12% (about 3 ms), for the tools added since; straightening at 100% went from 22 to 13 ms.*

### Lens corrections and HDR displays

- [ ] **Measure real lenses** — Photograph grids, flat fields and high-contrast edges at
  several focal lengths and apertures. Report before/after line deviation and red/blue
  displacement in pixels, and corner falloff in EV. Cover embedded data, Lensfun and LCP.
  Verify each correction runs once, in priority order from DNG opcodes to external profile
  to embedded camera data. Record missing corrections in the model coverage table (§3).
- [ ] **Check HDR displays** — Inspect PQ, HLG and Ultra HDR gain-map exports on calibrated
  monitors and phones (macOS XDR, Windows HDR, iOS/Android). Record display settings, measured
  headroom, highlight roll-off and how the SDR rendition compares with the reference export.

---

## 2. Editing tools and preview performance

Version new settings in [`DevelopParams`](src/edit/params.rs). Keep older recipes visually
stable and use the CPU path for any edit the GPU cannot reproduce.

### Creative color, tone & detail tools

- [x] **Lookup tables** — Parse `.cube` (and optionally `.3dl`). Use linear interpolation
  for 1D tables and tetrahedral interpolation for 3D tables. Record the input color space,
  domain and content fingerprint in the recipe. Test identity tables and out-of-range inputs.
- [x] **Dedicated Black & White mixer** — Per-hue/channel luminance weights and optional split/
  sepia toning in Oklab, preserving smooth tonal transitions without clipping.
- [x] **RGB Primary Calibration** — Lightroom/ACR-style hue and saturation shifts on R/G/B
  primaries (plus shadow tint) before creative grading.
- [x] **Post-crop vignette & film grain** — Creative vignette applied in the cropped frame
  (midpoint, roundness, feather and highlight preservation, independent of `optics.corners`)
  and deterministic resolution-independent film grain (amount, size, roughness).
- [x] **Sharpening edge masking & threshold** — Extend `Sharpen` with an edge-masking /
  threshold control (and optional detail slider) so capture/output sharpening spares smooth
  skin and skies.
- [x] **HDR display tone mapper** — Add an HDR-aware `Display` mapping (configurable peak
  headroom in stops/nits, coordinated SDR + HDR rendition) so PQ/HLG and Ultra HDR gain-map
  exports do not require manual linear exposure guessing.

### Local edits & retouching

- [x] **Expand `LocalEdit` controls** — Add a tone curve, hue rotation, sharpening,
  luminance and chroma noise reduction, and defringing alongside the existing tone,
  warmth, tint and saturation controls.
- [x] **Stroke / brush healing** — Extend [spot healing](src/edit/heal.rs) (or add
  `strokes`) to heal/clone along polyline paths (wires, hairs, scratches) with seamless
  Poisson blending, plus an optional **auto-source finder** helper.
- [x] **Mask authoring helpers** — Support per-point brush flow/opacity or polygon/lasso shapes
  and a fast mask-overlay renderer for interactive UIs.

### Optics, geometry & raster inputs

- [x] **Fisheye lens models** — Support fisheye projection/distortion models in
  [`LensProfile::from_lensfun`](src/edit/optics.rs) and `LensProfile::from_lcp`.
- [x] **Automatic lateral CA & guided upright** — Add a helper to estimate `red_blue_scale`
  from high-contrast edges and a guided-line perspective solver that computes `FrameParams`
  (`angle`, `vertical`, `horizontal`) from user-drawn vertical/horizontal lines.
- [x] **Non-RAW finished raster inputs into `Editor`** — Allow opening 8/16-bit **TIFF**,
  **PNG**, and **JPEG XL** (and ideally HEIC/AVIF via companion crate) into `Editor` for
  round-trip editing alongside RAWs and JPEGs.
- [x] **Acceptance test** — Compare tiled regions with the same crop of a whole render at
  each output size (≤ 1/50,000 of white). Exercise rotated crops, perspective, mask edges
  and tile boundaries. Proxies average sensor samples before demosaicing, so check alignment
  and visual consistency across sizes. Round-trip JSON/XMP and replay [saved edits](src/edit/saved.rs).
  Target p95 below 20 ms for warm 1280px tone and color adjustments on the 7950X. Report
  expensive stages such as denoising separately (§1).

---

## 3. Metadata & DNG interoperability

### Make coverage and limitations visible

- [x] **Publish a capability matrix** — Extend [model coverage](docs/METADATA_MODELS.md)
  with camera, firmware, compression mode, sample source, color profile, lens corrections and
  MakerNote fields seen in fixtures. List metadata read, sidecar, copy update, redaction and
  export support separately by format. Distinguish untested features from unsupported ones.
- [x] **Expose capabilities to callers** — Build on [`Source` and `Warning`](src/inspect.rs)
  for file inspection and `Raw::partial` for damage discovered during decode. Let hosts
  identify edits that require a sidecar and explain refused writes.
  Test that Nikon HE previews cannot be mistaken for editable sensor samples.
- [x] **Track field-level regressions** — Repeat the [ExifTool comparison](docs/METADATA.md#compared-with-exiftool)
  on the same fixtures. The baseline covers 1,723 files from 988 models. Report agreement,
  disagreement and values found by only one reader. Investigate conflicting ISO, exposure,
  orientation and timestamp sources. Preserve unknowns as `None` and document precedence.

### Expanded metadata read/write & pro schemas

- [ ] **Face & region annotations (`mwg-rs:Regions` / `MP:RegionInfo`)** — Typed read/write
  support for normalized region rectangles, names, and types (Face, Pet, Focus, BarCode) in
  `Editorial`, `Xmp` and `Sidecar`. Test interchange with Lightroom, Apple Photos, digiKam
  and Face Crop Studio where supported. Check all eight EXIF orientations, crops, scaling,
  partially visible faces and removal of regions outside an exported crop.
  - [x] Reading, writing, all eight orientations, crops, partly visible faces and exports; read back by
    ExifTool 13.71.
  - [x] digiKam 9.0 reads the names and rectangles written here to the pixel in all eight orientations, in JPEG, PNG and
    TIFF, and those it writes are read back the same. It has no pets: it saves one as a face.
  - [x] Face Crop Studio shows the names on the faces it finds, tested in all eight orientations, turned and tilted, and writes
    them into its crops when asked.
  - [ ] Lightroom and Apple Photos: needs those programs.
- [x] **General EXIF & timestamp editing in `metadata::updated`** — Support shifting or setting
  `DateTimeOriginal` / `OffsetTimeOriginal` (batch clock/timezone fixes), editing full GPS
  metadata (altitude, direction, UTC timestamp), and updating `xmp:MetadataDate` when supplied
  by the caller. Preserve subseconds and unknown offsets. Test day and year boundaries,
  conflicting EXIF/XMP values and explicit clearing of fields.
- [x] **Broaden `metadata::updated` container support** — Support lossless metadata updates and
  redaction on **PNG** (`eXIf` / `iTXt`) and **JPEG XL** (`Exif` / `xml ` boxes) in addition to
  JPEG, TIFF and DNG.
- [x] **History & provenance** — Preserve and optionally append `xmpMM:History` / `stEvt`
  entries. Detect C2PA / Content Credentials in JUMBF boxes, report how an edit affects
  them and test with an independent validator. Define when to preserve, strip or refuse a
  write. Never imply that a copied credential authenticates a changed export.
- [x] **IPTC completeness** — Verify/update the legacy IPTC IIM digest when writing JPEG/TIFF
  copies, and expand `Field` coverage for common IPTC Extension fields (model/property release
  status, artwork/object, licensing/PLUS).

### DNG & MakerNote fidelity

- [x] **Evaluate converting MakerNote lens corrections to DNG opcodes** — Fit only the
  [corrections each maker supplies](docs/METADATA.md#lens-corrections) to `WarpRectilinear`
  and `FixVignetteRadial` where representable. Compare geometry and shading with the original
  render (§1). Report corrections lost in conversion and skip any already applied to samples.
- [ ] **Remaining MakerNotes and embedded lens data** — Record permitted sources and validate
  each field against known camera settings, independent readers or camera JPEGs as appropriate.
  - [ ] Canon RF / EF embedded lens corrections (CR3 / CR2).
  - [ ] Nikon Z vignetting and lateral chromatic aberration (CA), plus Panasonic lateral CA.
  - [ ] Nikon DSLR optical-viewfinder and Pentax AF point coordinates.
  - [ ] Additional Canon/Sony body shutter counts (e.g. R5 Mark II, R6 Mark III, R50 V) as
    fixtures become available.

### Acceptance tests

- [x] **Copy updates and sidecars** — Extend the [1,564-file check](docs/METADATA.md#taking-out-the-location-and-identifiers)
  (1,560 updates, 1,559 redactions) with PNG and JPEG XL fixtures. Track refusals by reason.
  Reopen successful copies in ExifTool and an independent image reader. Compare samples,
  orientation, profiles, edited fields and untouched MakerNotes on ordinary updates. Test
  multilingual text, unrecognized namespaces, torn extended XMP and concurrent sidecar saves.
- [x] **Redaction** — Seed unique location and identifier values in EXIF, XMP, IPTC, comments
  and nested previews. Inspect the output bytes and decoded tags. Refuse unsafe layouts.
  Specify how names and face regions are handled before adding region writes. Document
  [the scope](docs/METADATA.md#taking-out-the-location-and-identifiers), including free text
  and visible image content that can still identify a subject or place.
- [x] **DNG** — Run Adobe `dng_validate` and ExifTool on compressed and uncompressed exports.
  Compare sensor samples and rendered geometry with independent readers. Test that existing
  DNG corrections survive once and partial or finished images are refused.

---

## 4. Export and optional integrations

Keep `#![forbid(unsafe_code)]` and permissive licensing in `fcs-raw`. Put codecs that require
`unsafe` or heavy native/Rust dependencies in optional sibling crates under `crates/`.

- [x] **Configurable JPEG export** — Expose explicit chroma subsampling (`4:4:4`, `4:2:2`,
  `4:2:0`) and progressive scan encoding alongside `quality`.
- [x] **32-bit float TIFF & OpenEXR export** — Add 32-bit IEEE float TIFF (`SampleFormat = 3`)
  for linear scene-referred interchange, and evaluate a pure-Rust `exr` export option (feature
  or companion crate) for VFX/compositing pipelines.
- [x] **Companion crate for modern lossy web/HDR codecs (`fcs-raw-codecs` or similar)** —
  Provide **AVIF** (10/12-bit wide-gamut & PQ/HLG), **lossy JPEG XL**, and **WebP** export
  (and optional decode into `Editor`) outside the `#![forbid(unsafe_code)]` core crate, while
  reusing `fcs-raw`'s metadata carry/redaction and ICC/CICP tagging. *Done:
  [`fcs-raw-codecs`](docs/EXPORT.md#lossy-jpeg-xl-avif-and-webp) writes all three. It does not read AVIF.*
- [x] **Optional external / AI denoise hook** — Define a clean trait or stage-injection hook so
  host apps can plug in neural denoisers (e.g. ONNX/CoreML/TensorRT on linear pre-demosaic or
  post-demosaic buffers) while preserving `Editor`'s cache, optics, color, and recipe
  fingerprinting. *Done: [`Denoiser`](docs/EDITING.md#noise-reduction-of-your-own); parts equal the
  whole to the bit, and tests cover the cache, mixing, fingerprints and failures.*
- [x] **Acceptance test** — Choose an independent reader for each format and record versions
  and unsupported combinations. Check linear values above white for float files, decoded
  samples for lossless formats, and quality versus size for lossy formats. Verify color
  tags, metadata and redaction. Report changes to core dependencies and build size. *Done:
  [how each format was read back](docs/EXPORT.md#how-each-format-was-read-back). The core has no new dependency; a program
  that saves in every format is 16.0 MB.*

---

## 5. Bindings, GPU and downstream adoption

What each binding can do is in [its table](docs/BINDINGS.md#what-each-can-do). `fcs-raw-gpu` and
`fcs-raw-codecs` are on crates.io since 31 December 2026, as 0.2.0.

### C ABI (`fcs-raw-capi`) and Python (`fcs-raw-py`)

- [x] Expose **camera and lens profile loading** (DCP `ColorProfile`, Lensfun XML, Adobe LCP,
  and `Resource::find_profile`, `Resource::find_lens` and `find_named`).
- [x] Expose **external masks** (`Editor::set_alpha`) and **coordinate / white-balance helpers**
  (`Editor::to_upright`, `grey_card`, `as_shot`).
- [x] Expose **portable recipe verification** (`Editor::recorded`, `Editor::problems`,
  `ProfileUsed`).
- [x] Expose **scopes and ICC soft-proofing** (`render_scopes`, `render_proof`, `IccProfile`,
  `IccTransform`, rendering intents).
- [x] Expose **DNG export** (`Dng`, compressed and uncompressed), **HDR gain-map JPEG export**
  (`Picture::hdr`), and **metadata updates and redaction on copies** (`metadata::updated`,
  `Redact`).
  *All five done in C and Python: the same 14 renders, files and maps as Rust's, to the byte.*
- [x] Publish a **Python source distribution (sdist)** alongside wheels so musl/Alpine and
  unlisted architectures can build `fcs-raw-py`.
  - [x] It builds with `pip` on Alpine Linux and passes the tests there. [CI](.github/workflows/companions.yml) does that too.
  - [x] It is [on PyPI](https://pypi.org/project/fcs-raw/0.2.0/#files) with 0.2.0, 31 December 2026.
- [x] Add **fuzz targets** for `fcs-raw-capi` JSON/buffer entry points and `fcs-raw-py`
  conversions. Run the full C client on macOS and ARM64. The [wheel jobs](.github/workflows/companions.yml)
  already run Python tests on six platforms. Supply `FCS_RAW_LARGE` to exercise the optional
  long-render interruption and threading tests, and report skips by platform.
  - [x] `capi` fuzzes the C interface: 99,815 inputs in 2 minutes under AddressSanitizer, nothing found. A Python
    test gives every function values of any kind, 3,000 calls.
  - [x] On Windows x86-64 all 20 Python tests run, none skipped, with a 24-megapixel photo that CI now makes as
    well: an interrupt stops a render of 0.53 s at 0.13 s, and other threads wait 13 ms at most.
  - [x] [On GitHub](https://github.com/gregorycarnegie/fcs-raw/actions/runs/52969823032), 31 December 2026: the whole C client on macOS and Linux, x86-64 and
    ARM64 each, and all 20 Python tests on the six platforms, none skipped. The client needs POSIX threads, so on
    Windows a smaller C program tries the library.
- [x] **Acceptance test** — Publish a Rust/C/Python feature matrix with tested versions.
  Compare profiles, masks, scopes, proofs, DNG/HDR export and redaction on x86-64 and ARM64.
  Check decoded samples, tags, error mappings, buffer ownership and cancellation. Compare
  encoded bytes only for deterministic encoders. Run the C client under ASan and TSan on Linux.
  - [x] The [table](docs/BINDINGS.md#what-each-can-do), and all of that on x86-64: Windows, and Linux under both sanitizers.
  - [x] ARM64: Linux and macOS from C, and Windows too from Python, in the run above.

### GPU acceleration (`fcs-raw-gpu`)

- [ ] Verify `fcs-raw-gpu` on **real Apple Metal hardware** and on a **real 4-core machine**
  (not only thread-limited 16-core runs).
- [x] Investigate and mitigate multi-adapter/parallel initialization crashes observed in Linux
  Vulkan loaders during concurrent tests. Keep the serial CI workaround until repeated parallel
  starts pass on affected systems. Record driver and loader versions and failure counts. *Done: with Vulkan
  loader 1.4.341 and Mesa 26.0.3 (llvmpipe) 5 of 100 parallel runs crashed. The crate now opens one card at a time by an instance that
  stays, and 0 of 600 did. A program with an instance of its own beside it can still meet the loader's fault.*
- [x] Extend `edit::stage` and the WGSL shader to cover **output sharpening**, **16-bit /
  float readback**, and **HDR spaces / tone mapping** and report the selected backend
  and fallback reason to the caller. *Done: `Gpu::name`, `Rendered::fallback`, `Editor::stage_as`.*
- [x] Add fuzzing / property tests comparing `stage.wgsl` against CPU `Look` across extreme
  parameter combinations and edge dimensions. *Done: 200 random edits in each run, on an NVIDIA and an AMD card with
  Vulkan and DirectX 12 and on two software renderers; 12,000 on one. They are up to 7 levels
  apart where a hundred-thousandth of a setting changes the editor's own picture too, and else 1. They found, and it is fixed, that the film curve's ends
  and DirectX's angles were off by up to 1 in 10,000.*
- [ ] Validate `fcs-raw-gpu` in a real downstream consumer and **publish `fcs-raw-gpu`** to
  crates.io.
  - [x] [Published](https://crates.io/crates/fcs-raw-gpu) as 0.2.0, 31 December 2026.
  - [ ] A program that uses it. Face Crop Studio's previews do not need it so far: its slow sliders, sharpening and
    fringes, are in a stage that the card does not do (§5, interactive editor).
- [ ] **Acceptance test** — Achieve ≤ 16.7 ms p95 warm 2560px preview latency on discrete GPUs
  (Vulkan, DirectX 12, Metal) with ≤ 1 8-bit LSB (or ≤ 1e-4 linear) error versus CPU `Editor`,
  and clean CPU fallback when no adapter is present or VRAM is exhausted.
  - [x] An RTX 4090 with 32 threads: 5.5–6.8 ms with Vulkan, 5.4–7.4 ms with DirectX 12. At most 1 level and
    7e-6 of light from the editor. Without a card the editor renders, and says so.
  - [ ] With 4 of those threads p95 is up to 21 ms. Metal, a computer of 4 cores and a card whose memory is
    really full: need them.

### Real application workflows

Face Crop Studio exercised batch processing on 351 files. The interactive measurements in
[Editing](docs/EDITING.md#memory-progress-and-stopping) used a separate test program. Rendering
supports cancellation. Inspection, decoding and encoding currently finish once started.

- [ ] **Interactive editor** — Integrate a host that opens a mixed camera folder, changes
  sliders during a full-size export, zooms to a region, saves masks and profiles, then reopens
  the edit. Repeat on 40–106 MP photos with 64 and 512 MiB caches. Record time to first
  preview, p95 input-to-display latency, cancellation time, peak process memory and cache use.
  Require no stale frames, no hangs and the same final pixels at both cache limits.
  - [x] Face Crop Studio has a [Develop tab](https://github.com/gregorycarnegie/face-crop-studio/pull/31) since 1 January 2027: sliders with undo, saved in a sidecar and opened again.
  - [x] Its renders, timed outside the app on a 7950X with photos of 25 to 154 MP: a slider's 2048px picture takes 18 to 21 ms (median of
    11 sliders), sharpening 33 to 73 and fringes 33 to 57. The first picture takes 58 to 92 ms after 59 to 195 of opening, full
    size 0.6 to 2.4 s, and a render that is stopped ends within 90 ms.
  - [x] Zooming in the app renders the part on screen from the full-size photo.
  - [ ] Left: masks and profiles in the app, memory at both cache limits, and the time from input to display.
- [ ] **Batch and portability** — Cancel and resume a multi-file export containing damaged
  images and Nikon HE fallbacks. Compare with an uninterrupted run. Check original bytes,
  output pixels, metadata and temporary files. Move recorded edits to another machine and
  test missing, changed, ambiguous and incompatible resources without overwriting the recipe.
  - [x] 61 real files, 9 of them damaged and 12 with nothing but a JPEG to show, Nikon HE among them: stopped four
    times, within 75 ms, and resumed by [`batch.rs`](examples/batch.rs). The same bytes as in one go, the originals as they were
    and nothing half-written. The test suite repeats it with drawn files.
  - [x] Recipes written on Windows by 0.2.0 and 0.3.0 render the same on Linux; missing, changed, ambiguous and
    incompatible resources are refused, and the recipe is left as it is.
  - [x] Face Crop Studio stops and resumes an export: 80 Nikon raw files, stopped within 0.21 s, gave the same bytes as in one
    go. Its test suite repeats it with a damaged file, video frames and two photos of one name.
  - [ ] The same there with Nikon HE files.
- [ ] **External consumers** — Exercise a packaged C client and a Python wheel in downstream
  applications on real files. Record platform, API gaps and workarounds. Measure time spent
  waiting for non-cancellable stages before deciding whether to extend cancellation.

---

## 6. API stability and release checks

### Before freezing 1.0

- [x] **Public contracts** — Audit public types, feature combinations, minimum Rust version,
  errors, resource limits and threading. Document Rust API, C ABI and Python compatibility
  separately from recipe versions. Identify which sample, render and metadata guarantees
  callers can rely on. Synchronize the README, SDK guide and binding examples. *Done:
  [what stays the same](docs/GUIDE.md#what-stays-the-same). Every type added since 0.3.0 can grow. All 32 combinations of features
  build with Rust 1.100. `Field::ALL` is a slice now, so new fields do not
  change its type.*
- [x] **Migration fixtures** — Open JSON and XMP from 0.2.0, 0.3.0 and each later recipe
  version. Include missing optional fields, recorded profiles, lens data and external masks.
  Compare with saved reference renders at documented tolerances. Reject newer unsupported
  recipes without rewriting them. *Done:
  [`tests/recipes`](tests/recipes) holds what 0.2.0 and 0.3.0 themselves wrote and rendered. All of it comes out within 2 of 65535.*
- [ ] **Downstream sign-off** — Link the interactive, batch and packaged client results (§5).
  List tested platforms, unsupported operations and remaining issues by severity. Resolve
  reproducible data loss, silent metadata corruption and unexplained render regressions
  before freezing the affected API.

### For each release candidate

Copy this checklist into the candidate report and link results to its commit. The next Rust
release compares with **0.4.0** (`4720d88`). The companion baseline is **0.2.0** (`4720d88`).
Advance each baseline only after its release.

- [ ] **Compatibility** — Run `cargo-semver-checks` against the last release. Build external
  clients against the packaged crate with default features, no defaults, individual features
  and all features. Check the minimum supported Rust version and review `cargo package --list`.
- [ ] **Safety and provenance** — Keep `#![forbid(unsafe_code)]` and `MIT OR Apache-2.0` in
  the core. Run `cargo audit` and record new algorithms, tables and dependencies in
  [PROVENANCE.md](docs/PROVENANCE.md). Keep the [Nikon HE boundary](docs/NIKON_HE.md#rules-for-contributors)
  and regression-test the embedded JPEG fallback.
- [ ] **Automated checks** — Link [CI](.github/workflows/ci.yml), including Verus negative
  checks and Lean proofs, [fuzzing](.github/workflows/fuzz.yml) and
  [companion tests](.github/workflows/companions.yml). Extend fuzz coverage for new parsers,
  writers, settings and binding inputs. Review [mutation test](.github/workflows/mutants.yml)
  survivors in changed modules.
- [ ] **Photographs** — Run [the release script](tools/corpus/release.ps1) against the previous
  release's recorded results on the same machine. Supply `FCS_RAW_CORPUS`, `FCS_RAW_SAMPLES`
  and `FCS_RAW_SPECTRA`, with `FCS_RAW_EVERY` unset. Require the full [manifest](tools/corpus/manifest.tsv),
  DNG parity and spectral checks. Record skipped tests separately. A local run that skips
  external fixtures cannot establish release coverage.
- [ ] **Review differences** — Compare source and damage counts, changed samples and renders
  by camera, peak memory and timings. For the next candidate, inspect dim skies affected by
  the white-level fix and verify that opting out of the new skin correction preserves color.
  Explain intentional differences in the [changelog](CHANGELOG.md). Attach only `summary.md`
  from the photo run and keep individual reports and photographs private.

### Rehearsal, 31 December 2026

The checklist above on the unreleased code after `f62a7b9`, on Windows 11 (Ryzen 9 7950X, RTX 4090) and Ubuntu in
WSL. It is to be repeated on the candidate's own commit.

- [x] **Compatibility** — `cargo-semver-checks` asks for no more than a minor version over 0.3.0. The packaged crate (280 files,
  1.49 MB) builds and works in a program of its own with every set of features, and all 32 sets build with Rust 1.100.
- [x] **Safety and provenance** — The core forbids unsafe code. `cargo audit` knows of no vulnerability; two crates have
  no maintainer any more: `chrono`, in tests only, and `paste`, by way of the AVIF encoder.
- [x] **Photographs** — All 1,730 files give the same samples as 0.3.0 and are as the manifest says. The first run
  found one that was not: a Leaf Aptus 22, which names no camera but in Leaf's own data, had begun to open as a finished
  TIFF. That is fixed and has a test. Parity with rawler, the colour charts and skin by its spectra pass, with nothing skipped.
- [x] **Review differences** — 277 pictures changed, 7 by over 1 level of 255 on average and none by over 5. With
  0.3.0's white level put back all 277 come out as they did, to the byte, so nothing else changed them. In the brightest
  twentieth 42 are nearer to the camera's own JPEG and 10 are farther, by at most 0.7 levels. Skin correction is off
  unless asked for, and recipes of 0.3.0 render as they did. Peak memory is 742 MB, for 740. Timed in turns with
  0.3.0, 12 rounds of 63 files, decoding takes 99.8% of the time and developing 99.6%; 0.3.0 against itself gives
  99.8 and 100.6%.
- [x] **Automated checks** — Here 2,579 tests, 9 in the documentation, the companions' own, the lints on Rust 1.100 and 1.101, all Verus
  and Lean proofs with their broken copies, and 5 minutes of fuzzing edits (22,486 inputs) pass. They need `zune-jpeg`
  0.5.17 or later, and 0.5.19 is asked for: 0.5.15 rounds JPEG samples otherwise, and 9 tests fail. Of a sample of 351
  mutants of the changed code, one in 12, the tests catch 92% of those that build; most of the 27 left change nothing
  that shows, or a value that was chosen by eye. All 4,207 would not fit the 180 minutes of the workflow. CI was red
  for a test that did not build without the `edit` feature; that is fixed, and it has passed since, as below.

### Candidate 0.4.0, 31 December 2026

`506648a`, on the same Windows machine as the rehearsal. Only the points repeated on it are listed; it differs from
`8c11a9d` in versions, documents and recipes for the tests, and in no code of the library.

- [x] **Compatibility** — `cargo-semver-checks` passes for 0.4.0 after 0.3.0, and the crate (295 files) packages and builds.
- [x] **Safety and provenance** — `cargo audit` knows of no vulnerability. `chrono`, in tests only, has no maintainer.
- [x] **Photographs** — All 1,730 files give the same samples as 0.3.0, and the same levels in the pictures as in the
  rehearsal. The 30 tests on photos, parity and spectra among them, pass.
- [x] **Review differences** — 81 pictures differ from 0.3.0's by over 0.1 levels of 255 on average, 7 by over 1 and none
  by over 5, for the reason found in the rehearsal. Peak memory is 750 MB, for 740. Timed in turns with 0.3.0, 12 rounds
  of 63 files, decoding takes 100.5% of the time and developing 99.7%; 0.3.0 against itself gives 100.0 and 99.7%. A
  first run of 6 rounds gave 103.8 and 101.4%, with 0.3.0 against itself at 98.8 and 98.5%; the longer run did not repeat it.
- [x] **Automated checks** — 2,584 tests, 9 in the documentation and the companions' 19 pass here. On `8c11a9d`
  [CI](https://github.com/gregorycarnegie/fcs-raw/actions/runs/52972629199) with its proofs,
  [the companions](https://github.com/gregorycarnegie/fcs-raw/actions/runs/52972629161) and
  [fuzzing](https://github.com/gregorycarnegie/fcs-raw/actions/runs/52972629032) pass, on macOS too. They run again on
  the candidate when it is pushed, and have to pass before it is tagged. Mutants were sampled in the rehearsal only.
