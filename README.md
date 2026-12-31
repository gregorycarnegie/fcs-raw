<div align="center">

<img src="https://raw.githubusercontent.com/gregorycarnegie/fcs-raw/main/assets/logo.svg" alt="Face Crop Studio logo" width="160">

# fcs-raw

[![crates.io](https://img.shields.io/crates/v/fcs-raw.svg)](https://crates.io/crates/fcs-raw)
[![docs.rs](https://docs.rs/fcs-raw/badge.svg)](https://docs.rs/fcs-raw)
[![CI](https://github.com/gregorycarnegie/fcs-raw/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/gregorycarnegie/fcs-raw/actions/workflows/ci.yml)
[![Fuzz](https://github.com/gregorycarnegie/fcs-raw/actions/workflows/fuzz.yml/badge.svg?branch=main)](https://github.com/gregorycarnegie/fcs-raw/actions/workflows/fuzz.yml)
[![MSRV](https://img.shields.io/crates/msrv/fcs-raw.svg)](https://github.com/gregorycarnegie/fcs-raw/blob/main/Cargo.toml)
[![Licence](https://img.shields.io/crates/l/fcs-raw.svg)](#licence-and-provenance)

</div>

Camera RAW decoding, editing, metadata and export in safe Rust, with the decoders' code that
touches untrusted bytes machine-checked. It reads DNG and the camera makers' own formats.
[Face Crop Studio](https://github.com/gregorycarnegie/face-crop-studio) opens every RAW file
with it.

```rust
let bytes = std::fs::read("photo.dng")?;    // or .CR3, .NEF, .ARW, .RAF, ...
let mut raw = fcs_raw::decode(&bytes)?; // samples, levels, colour filter, colour matrices
let image = raw.develop()?;          // 8-bit sRGB; rotate by raw.orientation to display
let fine = raw.develop16()?;         // the same picture in 16-bit sRGB, for editing
raw.recover_highlights = true;       // optional: bring back what clipped in one or two colours
let wide = raw.develop16_in(fcs_raw::ColorSpace::DisplayP3)?; // or LinearProPhoto
let taken = &raw.shot;               // make, model, lens, ISO, shutter, aperture, date
```

An edit is settings, kept apart from the photo, and rendered at any size:

```rust
use fcs_raw::edit::{Control, DevelopParams, Editor, View};
use fcs_raw::export::{Codec, Export, Picture};

let editor = Editor::new(raw);
let mut edit = DevelopParams::default();
edit.exposure = 0.5;
let view = View::fit(2048);
let image = editor.render_rgb8(&edit, &view, &Control::default())?;
let about = fcs_raw::metadata::read(&bytes)?;
let jpeg = Export::new(Codec::Jpeg { quality: 90 })
    .metadata(&about)
    .encode(&Picture::rgb8(&image, view.space))?;
```

| To | Read |
|---|---|
| Build an application: examples, limits, errors, threads, what stays the same | [GUIDE.md](https://github.com/gregorycarnegie/fcs-raw/blob/main/docs/GUIDE.md) |
| Edit: coordinates, previews, speed, demosaics | [EDITING.md](https://github.com/gregorycarnegie/fcs-raw/blob/main/docs/EDITING.md) |
| Read and write metadata and sidecars | [METADATA.md](https://github.com/gregorycarnegie/fcs-raw/blob/main/docs/METADATA.md) |
| Export JPEG, PNG, TIFF, JPEG XL and DNG | [EXPORT.md](https://github.com/gregorycarnegie/fcs-raw/blob/main/docs/EXPORT.md) |
| See how accurate colour and lens corrections are | [COLOR.md](https://github.com/gregorycarnegie/fcs-raw/blob/main/docs/COLOR.md) |
| Call it from C or Python, use a graphics card, or save AVIF and WebP | [BINDINGS.md](https://github.com/gregorycarnegie/fcs-raw/blob/main/docs/BINDINGS.md) |

## Features

Decoding and developing are always there. The rest is on by default, and a program can leave it
out, with the crates it needs:

| Feature | What it adds | Crates |
|---|---|---|
| `edit` | `edit`: the editor and its saved settings | serde, serde_json |
| `metadata` | `metadata`: EXIF, IPTC, XMP, makers' notes and sidecars, read and written | none |
| `icc` | `IccProfile` and `IccTransform`: device colours and soft proofs | moxcms |
| `export` | `export`: JPEG, PNG, TIFF, JPEG XL and DNG files; turns on `metadata` and `icc` | jpeg-encoder, miniz_oxide, zune-jpegxl |
| `jxl` | Reading JPEG XL, alone and in DNGs, which are `Unsupported` without it | jxl-oxide |

```toml
fcs-raw = "0.3"                                                         # all of it
fcs-raw = { version = "0.3", default-features = false }                 # decode and develop
fcs-raw = { version = "0.3", default-features = false, features = ["edit", "jxl"] }
```

All of it is 61 crates; decoding and developing alone, 28.

## What it decodes

DNG, colour-filter (Bayer and X-Trans) and linear (demosaiced) images:

- uncompressed samples of 1 to 16 bits, lossless-JPEG tiles of 2 to 16 bits (8-bit
  included, which rawler 0.8 refuses; restart intervals of whole rows, as Samsung phones
  write them; DNG 1.0's own coding of 16-bit differences), lossy-JPEG tiles, and DNG
  1.7's JPEG XL tiles (through jxl-oxide), and GoPro's VC-5 wavelet tiles (GPR), in
  tiles or strips; deflate tiles, and floating-point samples (TIFF predictors 3, 34894 and
  34895);
- linearization tables, black-level patterns with row and column deltas, white levels,
  the active area and the default crop;
- colour as chapter 6 of the DNG specification maps it: the two or three calibrations blended
  by the shot's colour temperature, analog balance and camera calibration, forward matrices,
  the profile's hue/saturation maps, look table and tone curve, the as-shot neutral or
  white point, and the baseline exposure (highlights rolled off, not clipped, when it
  lifts; set `raw.exposure` before developing to cap or ignore it);
- Fujifilm's older sensors as Adobe's converter writes them: SuperCCD's staggered filter,
  turned upright, and the two photodiodes a site of SuperCCD SR and EXR, joined into one;
- all 14 opcodes of the specification: gain maps, map tables and polynomials, deltas and
  scales by row or column, radial vignetting, bad-pixel fixes, trimmed bounds, and
  rectilinear (both kinds) and fisheye warps.

An opcode in a list where it cannot be applied, or one of a later specification, fails with an
error that names it if it is marked required, never a wrong image; opcodes marked optional are
skipped, as the DNG specification allows. JPEG XL tiles of
floating-point samples are refused too.

Camera makers' formats, each read from its own container and coding: Canon CR2, CR3 and
CRW; Nikon NEF (small RAW included) and NRW; Sony ARW (ARW6 "Compressed RAW 2" included),
SR2, ARQ and the F828's encrypted SRF; Fujifilm RAF, compressed or not, Bayer, X-Trans and SuperCCD (the
F700's second photodiodes extend its highlights, which LibRaw drops); Panasonic RW2 and
Leica RWL; Olympus and OM System ORF and ORI; Pentax PEF; Samsung SRW; Minolta MRW and MDC; Phase One
and Leaf IIQ (L, S, Sv2 and format 8) and MOS; Hasselblad 3FR and FFF; Kodak DCR and KDC
(the DC50's RADC included); Epson ERF; Mamiya MEF; Sinar STI; ARRI ARI; Sigma X3F; GoPro
GPR; Light's L16 (LRI, its first camera module in its own daylight calibration; worked out
from a sample file, its colour experimental); and headerless sensor
dumps (CHDK, Raspberry Pi and others). Four-colour filters
(CMYG, and Sony's red, green, blue and emerald) are developed to RGB before the colour fit.
These files' colour is fitted to the preview inside them, held near a typical camera's
matrix, which also serves files without a preview: the median of 169 DNGs' own, for Canon,
Nikon, Sony, Fujifilm and Panasonic averaged with one from their sensors' measured
sensitivities. A photo taken in black and white has a grey preview, so it is balanced by what
the file states instead, or by its average where it states nothing.
Hasselblad's own white balance and matrix are used where its files give them.
Nikon High Efficiency NEFs (HE and HE*) open as the full-size JPEG the camera stores in
them (8256x5504 on a Z8 or Z9), a finished 8-bit picture; their sensor data is not decoded
(see the patent note below).

Other pictures open too, as finished images: a JPEG under any name (phones have saved them
as `.dng`), PNG, TIFF and JPEG XL of 8 or 16 bits or floats, with the colours of their ICC
profile ([what of them is read](docs/EDITING.md#finished-pictures)), Casio's CAM files (the
QV-10 series' own coding and the QV-5000SX's JPEG), and any file compressed with bzip2. They
come back as linear RGB with no colour matrix, which develops back to the same picture.

`raw.shot` says how the photo was taken: the camera's make and model as it writes them, the
lens, ISO, shutter speed, aperture and date, each `None` where the file does not say. They
come from EXIF or the format's own records (CRW, X3F), and the lens and ISO from Nikon's,
Canon's, Olympus's, Panasonic's and Phase One's own tags where EXIF lacks them. A lens given
only by its range reads `18-55mm f/3.5-5.6`, which is all most Nikon DSLRs give besides a
number. `fcs_raw::metadata::read` gives everything else.

Damaged files cost only what the damage touches, where a format's pieces decode on their
own (RW2 strips, compressed RAF stripes, CR3 tiles and planes; a compressed NEF up to its
damage): the image comes back with
`raw.partial` set and zeros, black once developed, where data was lost. A piece the end of
the file cuts short keeps the rows read before; damage inside the data is found where the
coding breaks its own rules, which can be some rows after it began. When none of the
picture survives, decoding fails.

When decoding fails, `fcs_raw::Error` says which way, each with a message for people:
`Unrecognized` (not a RAW file it knows), `Unsupported` (a known format, written in a way it
does not read), `TooLarge` (over the limit given to `decode_within`) or `Damaged`.
`Inconsistent` comes only from `develop`, for a `Raw` whose fields were changed to disagree.

## How it is laid out

| Folder in `src/` | Holds |
|---|---|
| `tiff/` | The TIFF directories most formats are built on, and their tags |
| `bits/` | Bit readers, Huffman tables, unpackers, and the parallel readers of serial streams |
| `codecs/` | Compressions that belong to no one maker: JPEG, VC-5, deflate, bzip2 |
| `dng/` | DNG: its layout, colour and opcodes |
| `camera/` | One module per maker; those with codecs of their own have a folder |
| `develop/` | Samples to a picture in one go: demosaic, colour, tone |
| `edit/` | The editor: settings, and the stages that render them |
| `metadata/` | EXIF, IPTC, XMP, maker notes, sidecars and changed copies |
| `export/` | JPEG, PNG, TIFF, JPEG XL and DNG |

Beside them, `inspect.rs` says what a file holds without decoding it, and `icc.rs` has colour
profiles.

Loops driven by the file's bytes sit in `lines.rs` or `*_lines.rs` beside the format that
calls them, apart from the code around them, because Verus checks those files.

## How it is checked

- **Verus** proves the readers, inline in the source:
  - `tiff/reads.rs`: TIFF integer reads;
  - `jpeg_segments.rs`: the walk over a JPEG's segments, on which reading, changing and redacting
    its metadata rest: up to the picture's end none is left out;
  - `metadata/`: what a redacted JPEG keeps (`jpeg_parts.rs`): from its scan on, and in the pictures
    inside a file, no segment but the picture's own and those for its colours, and nothing after its
    end; changes to a TIFF in place (`spans.rs`), which leave every other part that is known as it
    was; and the walks over IPTC records and Photoshop's blocks (`iptc_places.rs`);
  - `bits/`: the JPEG bit reader and canonical Huffman decode (`huffman.rs`), the bit
    reader Nikon, Panasonic, Olympus, Sony and Pentax share (`msb.rs`), the one Sigma and
    VC-5 share (`cursor.rs`), the word reader Phase One, Hasselblad and Samsung share
    (`words.rs`), the bit unpacker (`packed.rs`) and the bulk decoder (`chain_runs.rs`);
  - `codecs/`: tile placement and lossless-JPEG reconstruction (`tiles.rs`), lossless
    JPEG's differences and line loops, subsampled scans included (`jpeg_lines.rs`), VC-5's
    codebook, bands and inverse wavelet (`vc5_lines.rs`, `vc5_wavelet.rs`), and bzip2's
    inverse Burrows-Wheeler transform (`bwt.rs`);
  - `camera/`: the line loops of Canon CR3 and CRW, Fujifilm, Kodak, Nikon, Olympus,
    Panasonic, Pentax, Phase One, Samsung, Sigma and Sony, CR3's 5/3 synthesis, and the walk over
    the records of its timed metadata (`timed_records.rs`).

  Every read stays in bounds, nothing overflows, and where a file states a specification
  (the readers, Huffman decode, tile placement), every output equals it. For each file,
  deliberately broken copies must fail verification.
- **Lean** proves the geometry (`geometry.rs`): an accepted active area or default crop
  lies inside the image, one is refused only when it doesn't fit, a crop trimmed by an opcode
  stays inside both, a packed row's byte length is exact, and turning a picture upright takes every
  stored pixel once (`verification/`, translated by Charon and Aeneas). Of straightening
  (`edit/frame.rs`) it proves the formulas, over real numbers and copied by hand: the way back that
  healing uses undoes the way there.
- **Tests**: rstest cases, googletest matchers and proptest properties, including
  round trips of the lossless-JPEG and bit-packing paths against independent encoders,
  and every truncation of sample files decoding or erroring without a panic. That the
  CR3 and ARW6 inverse wavelets invert their forward transforms is tested by
  round trips, not proved (VC-5's only by a flat-band property and the sample files): the
  Verus proofs above cover bounds and overflow.
- **Reviewed, not proved**: ARW6's inverse wavelet (`camera/sony/llvc.rs`) indexes nothing directly
  (bounded `get`s and zipped iterators) and filters in 64-bit with saturating narrowing;
  a property test feeds it hostile bands (any sizes, any phase, `i32` extremes) under
  overflow checks.
- **Tested and fuzzed, not proved**: all else in `metadata/` (which tags and fields name a place or a
  camera, and what a redacted EXIF, XMP or IPTC still says), `edit/`, `export/`, `icc.rs`,
  `xml.rs` and `inspect.rs`, and what is above `tiff/reads.rs` in the TIFF directories: following
  and writing them, and the maker notes. Those reads are bounded `get`s, sizes and counts have
  [limits](https://github.com/gregorycarnegie/fcs-raw/blob/main/docs/GUIDE.md#limits), and a directory that
  leads back to itself is read once. Nor are the crates it builds on proved. The exporters but
  DNG's are fuzzed with any metadata, but with pictures of 2 x 3 pixels, and the C and Python interfaces and the graphics
  card's shader are not fuzzed.
- **Parity**: `FCS_RAW_SAMPLES=<dir> cargo test --release --test rawler_parity` decodes
  every DNG under a folder with fcs-raw and rawler. Colour-filter DNGs must match rawler
  sample for sample, before the opcodes rawler does not apply. Of the
  corpus's 241 DNGs, 217 match exactly, 6 of them in floats, and 11 within the dither rawler adds
  to a linearization table. rawler reads 4 not at all and 9 wrongly: of those 9 Adobe's DNG SDK
  makes the same picture as of fcs-raw's samples.
- **Other programs**: DNG colour and opcodes against Adobe's DNG SDK, ICC transforms against
  LittleCMS, metadata against ExifTool, exported files in ffmpeg, Windows and Adobe's
  validator, and colour on photos of test charts. [COLOR.md](https://github.com/gregorycarnegie/fcs-raw/blob/main/docs/COLOR.md)
  and [EXPORT.md](https://github.com/gregorycarnegie/fcs-raw/blob/main/docs/EXPORT.md) have the figures.
- **Corpus**: every file of the raw.pixls.us archive (1729 files, December 2026) was
  decoded in its own process, beside LibRaw 0.22.3, rawler 0.8 and FlashRaw as black-box
  oracles. fcs-raw opens 1726 with no crash or hang, 6 of them damaged and flagged
  `raw.partial`; LibRaw opens 1670 and rawler 1602. Of the 3 it refuses, two are damaged
  past use (an EOS R6 Mark III CR3 and a DC-S1RM2 RW2) and one holds no raw image (a DP2
  Merrill X3F). Vendor codecs worked out from an oracle's output match it sample for
  sample on every undamaged corpus file.
- **Fuzzing**: the `fuzz/` crate has four targets. `metadata` takes photos, XMP, camera profiles
  and ICC profiles, writes what it read in every export format, some with a gain map, and reads that
  again. `edit` takes settings and a raw file, renders it, with a mask from elsewhere and its scopes, and
  saves it as a DNG, compressed or not, that must open again. `capi` calls each function of the C interface but the sidecars'. `raw` fuzzes
  decode and develop together, from one small file per decoder. Fuzzing builds cut streams into pieces of 256 bytes, so small
  inputs reach the parallel readers too, and every input is also decoded in one pass: the
  two must give the same samples or the same error.
- `#![forbid(unsafe_code)]`.

## Speed

`cargo run --release --example compare -- <files>` times decode plus develop, best of
five, against rawler 0.8. Medians of four runs on one Windows x86-64 machine, December 2026,
built with `-C target-cpu=x86-64-v3` (fcs-raw took up to 30% longer in a default build):

| File | fcs-raw | rawler, all threads | rawler, 1 thread |
|---|---|---|---|
| Fujifilm GFX 50R, 51 MP Bayer DNG | 101 ms | 701 ms | 2824 ms |
| Nikon D810, 36 MP NEF | 45 ms | 717 ms | 1977 ms |
| Canon EOS 7D, 19 MP Bayer DNG | 20 ms | 316 ms | 1068 ms |
| Lossy linear DNG, 4.4 MP | 17 ms | 71 ms | 145 ms |
| 8-bit lossless linear DNG, 11 MP | 19 ms | fails | fails |

Against LibRaw 0.22.3, in default builds, as how many times faster fcs-raw is (the geometric
mean of each format's files):

| Format | Files | Decode + develop, all cores | Decode + develop, 1 thread | Decode, all cores | Decode, 1 thread |
|---|---|---|---|---|---|
| IIQ | 4 | 24.5x | 2.08x | 15.9x | 1.55x |
| NEF | 5 | 20.1x | 1.85x | 19.0x | 2.22x |
| 3FR | 2 | 17.4x | 1.70x | 14.1x | 1.83x |
| RW2 | 6 | 17.9x | 2.04x | 10.1x | 2.31x |
| PEF | 4 | 15.5x | 1.52x | 13.1x | 1.67x |
| CR2 | 6 | 14.3x | 1.60x | 10.8x | 1.55x |
| ARW | 6 | 13.0x | 1.56x | 6.4x | 1.31x |
| DNG | 6 | 12.8x | 1.15x | 9.4x | 1.66x |
| SRW | 4 | 12.4x | 1.63x | 7.0x | 1.83x |
| RAF | 6 | 10.1x | 1.29x | 2.9x | 0.71x |
| ORF | 4 | 9.6x | 1.88x | 6.5x | 2.26x |
| CR3 | 6 | 9.4x | 1.35x | 2.4x | 0.98x |
| **All** | **59** | **13.8x** | **1.59x** | **7.8x** | **1.52x** |

On all cores fcs-raw is faster on every file. On one thread LibRaw decodes 7 of the 59
faster: three of the six CR3s, by up to 12%, and three uncompressed X-Trans RAFs and a DJI
DNG, by 2.9 to 7.5 times. fcs-raw's decode of a file that is not a DNG includes fitting its
colour to the embedded JPEG, which LibRaw has no need of. Decode and develop
together, LibRaw is faster on 4 on one thread. Times on all cores vary between sessions, the
short decodes by up to 1.6 times, with where Windows places the threads.

The files are a random draw from [raw.pixls.us](https://raw.pixls.us) of 10 MP and over that
both programs open, a camera at most once a format, on a Ryzen 9 7950X (16 cores) under
Windows. LibRaw develops with its fastest demosaic, bilinear; fcs-raw with its own. LibRaw's
release uses one thread, so on all cores it is given the better, file by file, of that and a
build with OpenMP. The [files and LibRaw's timer](tools/libraw) are in the repository;
fcs-raw's is `examples/bench.rs`.

fcs-raw spreads both steps over rayon's current pool, and vectorises the develop with
`wide`. Streams with no restart points are read in pieces at once: a piece starts at a
guessed place, and is kept only where the piece before it arrives at the same state.

## Licence and provenance

MIT OR Apache-2.0. fcs-raw is a clean-room implementation: written from the DNG, TIFF and
JPEG specifications and the published demosaicing literature (Hamilton and Adams, 1997;
Pekkucuksen and Altunbasak, 2010). The VC-5 decoder is ported from GoPro's GPR SDK
(<https://github.com/gopro/gpr>, copyright 2018 GoPro Inc, Apache-2.0 OR MIT), its codebook included. The X3F (Sigma
Foveon) decoder is ported from the Kalpanika X3F tools (<https://github.com/Kalpanika/x3f>,
copyright 2015 Roland Karlsson, Erik Karlsson and Mark Roden, BSD-style licence, its
notice kept in `src/camera/sigma/mod.rs`). The CR3 (Canon CRX) decoder is written from the libcrx format
description (`SPEC.md` of <https://github.com/kamenlevi/libcrx>, Apache-2.0); its author
consulted LibRaw's source to understand behaviour, so we read only that description, never
libcrx's code. The compressed RAF (Fujifilm) decoder is ported from craft-libs
(<https://github.com/storytold/craft-libs>, copyright 2026 ArtCraft Team and the craft-libs
contributors, MIT OR Apache-2.0, its MIT notice kept in `src/camera/fuji/rafc.rs`), itself a clean-room
work from Fabian's prose description of the format and black-box comparisons; so is Sony's
ARW6 ("Compressed RAW 2", `arw6.rs`, `arw6_curve.rs` and `llvc.rs` in `src/camera/sony/`), written there
from SMPTE RDD 34 and black-box inspection. Kodak's RADC (the DC40 and DC50, `src/camera/kodak/radc.rs`)
and Sony's SRF (`src/camera/sony/srf.rs`) are written from `kodak_radc_load_raw`, `sony_decrypt` and
`sony_load_raw` of dcraw 9.28 (Dave Coffin, copyright 1997-2018,
<https://www.dechifro.org/dcraw/>), whose terms restrict only its Foveon code and leave the
rest "free for all uses"; both give the same samples as those functions.
Panasonic's RW2 format 8 and Phase One's IIQ Sv2 and
format 8 were worked out from LibRaw's decoded output alone, and Nikon's small RAW from its
files and rawler's decoded output. The makers' matrices in `src/develop/fit.rs` and
the cameras' profiles in `src/dng/measured.rs` are computed from the camera sensitivities of rawtoaces-data
(<https://github.com/AcademySoftwareFoundation/rawtoaces-data>, Apache-2.0). LibRaw, rawloader and rawler
(all LGPL) are consulted for facts about file formats, never copied, and no camera tables
are taken from them. rawler is a dev-dependency used
only as a test oracle; the library never links it. Editing, colour, metadata, export, test data
and dependencies are in
[PROVENANCE.md](https://github.com/gregorycarnegie/fcs-raw/blob/main/docs/PROVENANCE.md). JPEG export
is based in part on the work of the Independent JPEG Group.

**Patents.** The sensor data in Nikon's High Efficiency files is TicoRAW, a form of JPEG XS
(ISO/IEC 21122), and both are patented. fcs-raw holds no decoder for either: it recognises
the codestream by its first four bytes and opens the baseline JPEG stored beside it. See
[Nikon High Efficiency NEFs](https://github.com/gregorycarnegie/fcs-raw/blob/main/docs/NIKON_HE.md)
for how and why.

## Releases

A tag `v<version>` that matches `Cargo.toml` publishes that version to crates.io, once the
tests and both provers pass. Move the changelog's Unreleased entries under the new version
first: [CHANGELOG.md](https://github.com/gregorycarnegie/fcs-raw/blob/main/CHANGELOG.md).

It also needs the `Photos` check: a computer with photographs, set up as a self-hosted runner as
[photos.yml](https://github.com/gregorycarnegie/fcs-raw/blob/main/.github/workflows/photos.yml) says,
compares the candidate with the last release on every photo of
[the manifest](https://github.com/gregorycarnegie/fcs-raw/blob/main/tools/corpus/manifest.tsv). The same by hand:

```text
tools/corpus/release.ps1 -Record -Out <folder for the last release's results>
tools/corpus/release.ps1 -Baseline <that folder>
```

Both take the photos from `FCS_RAW_CORPUS` and `FCS_RAW_SAMPLES`, and the spectra of skin that colours are
checked with from `FCS_RAW_SPECTRA`, which `tools/spectra/convert.py` makes. A missing or empty folder, a missing
photo or `FCS_RAW_EVERY` is an error there, where the tests alone would skip.

The first two say how many files they compared, or that they were skipped. The last two list full
sensor decodes, linear raws, finished pictures, damaged files and refusals apart, with their times,
and the files whose samples or picture changed since the release `old.tsv` was made with.
