# Export

`fcs_raw::export` writes finished pictures (`Export`) and raw images (`Dng`). This page says what goes
in each file, and how the files were checked with other programs.

## Finished pictures

| | JPEG | PNG | TIFF | JPEG XL | OpenEXR |
|---|---|---|---|---|---|
| Bits | 8 | 8, 16 | 8, 16, 32 (floats) | 8, 16 | 16, 32 (floats) |
| Colours | Grey, RGB | Grey, RGB | Grey, RGB, four inks | RGB | RGB |
| Losses | Yes, by `quality` and `Export::chroma` | No | No | No | Those of rounding to 16 bits |
| Colour profile | ICC | ICC | ICC | Named by its primaries and curve | Its primaries; always linear |
| EXIF and XMP | Yes | Yes | Yes | Yes | No |
| Thumbnail | Yes | No | No | No | No |
| HDR | A gain map | PQ, HLG | PQ, HLG, linear light | PQ, HLG | Linear light |

- **Depth** is that of the samples given: nothing is widened or narrowed on the way. A JPEG is refused
  16 bits.
- **Orientation** is applied once, to the pixels. The file then says it is upright, whatever the raw
  file or its XMP said; its size and thumbnail are the new picture's.
- **Metadata** is what `keep` says: `All`, the photographer's `Rights` alone, or `Nothing`. `redact`
  leaves out the place, or serial numbers and the like. EXIF is copied tag by tag from a list of those
  that are still true of the new picture. The maker note, places in the old file, and settings other
  programs made for the raw file are not copied.

- **A JPEG's colour** is kept for every pixel from quality 90 on and for every four under it, unless
  `Export::chroma` says otherwise. `Export::progressive` stores the picture coarse first. For one 24 MP photo, by
  Pillow:

  | Quality | 4:2:0 | 4:2:2 | 4:4:4 | Progressive |
  |---|---|---|---|---|
  | 80 | 2.66 MB, 37.6 dB | 2.97 MB, 38.6 dB | 3.59 MB, 39.3 dB | The same picture in 14% to 19% more |
  | 95 | 6.54 MB, 40.1 dB | 7.39 MB, 41.6 dB | 9.18 MB, 42.8 dB | The same picture in 4% to 6% more |

## Linear light

`Picture::linear` saves an `RgbF32` as it is, for programs that compose or grade pictures: in a TIFF of 32-bit
floats, or in OpenEXR (`Codec::OpenExr`), of 16 bits or 32. Values over white and below 0 are kept, and no curve is applied.
`Editor::render_linear` gives the scene's light before any tone curve; `LinearRec2020`, `AcesCg` and
`Aces2065_1` are the spaces such programs work in.

- The TIFF has the ICC profile of the linear space, EXIF and XMP. Compressed, it has the predictor for floats.
- The EXR is one part of three channels in lines, with ZIP compression, and names its primaries in
  `chromaticities`. The writer is this crate's own, a hundred lines around the deflate that is here already, so
  no codec is added; the `exr` crate (BSD, no `unsafe`) is the one to take for reading them or for more kinds.
  No metadata goes in: OpenEXR has no agreed place for EXIF.

OpenEXR 3.5.5, tifffile 2026.12 and ffmpeg read files of one 24 MP photo; the first two gave back every
sample to the bit, the 16-bit ones as NumPy rounds them.

## HDR

- **PQ and HLG** (ITU-R BT.2100) are colour spaces, `Rec2100Pq` and `Rec2100Hlg`, for 16-bit PNG, TIFF and
  JPEG XL; 8 bits are refused. White, light of 1, is 203 cd/m², as BT.2408 has it. PQ goes to 10,000 cd/m²
  and HLG to 1,000 on its display. PNG says so in `cICP` and `cLLI`, JPEG XL by its own names, and all but
  JPEG XL in the ICC profile, whose `cicp` tag names the curve.
- **A gain map** makes a JPEG HDR: `Picture::hdr`. The file is the ordinary picture, and beside it a smaller
  one of how much brighter each place is. It is described both by ISO 21496-1 and by Ultra HDR 1.0's XMP.
  Programs that know neither show the ordinary picture. The map is in colour, of half the size, and adds
  about a third to the file.
- **How bright**: `Display::Hdr` renders for a display so much brighter than white (`HdrDisplay::from_nits`).
  Up to half of white it is the ordinary picture exactly, so the two go together as a gain map's.
  `Editor::render_linear` gives light without any tone curve, for a program that has its own.
- `metadata::updated` keeps a gain map, and a redacted copy leaves it out.

[The module's documentation](../src/export/mod.rs) has the code.

## Lossy JPEG XL, AVIF and WebP

These need encoders with `unsafe` code or C, which this crate's rules leave out. So they are in a crate of their own,
[`fcs-raw-codecs`](https://github.com/gregorycarnegie/fcs-raw/tree/main/crates/fcs-raw-codecs), which is given an
`Export` and a `Picture` as this one's exporter is: `Export::keep`, `Export::redact` and the colour space have the same
meaning there. It is not published yet. For an encoder of your own, `Export::parts` gives what goes in a file: size, samples, colour space,
ICC profile, EXIF and XMP.

One 24 MP photo at full size in Display P3, December 2026, on 16 cores: AVIF of 10 bits at speed 6 without `rav1e`'s
assembly, JPEG XL from 16 bits, WebP and JPEG from 8. Read back by libavif 1.4.2, libjxl 0.13.0, libwebp 1.6.0 and
libjpeg-turbo 3.2.1, and compared with the picture in 16 bits:

| Quality | | AVIF | JPEG XL | WebP | JPEG |
|---|---|---|---|---|---|
| 80 | Size | 2.88 MB | 2.44 MB | 5.54 MB | 5.87 MB |
| | PSNR, SSIM | 32.0 dB, 0.955 | 30.6 dB, 0.939 | 33.8 dB, 0.973 | 32.9 dB, 0.974 |
| 90 | Size | 7.90 MB | 5.15 MB | 8.97 MB | 11.23 MB |
| | PSNR, SSIM | 38.6 dB, 0.990 | 34.2 dB, 0.980 | 36.5 dB, 0.988 | 37.2 dB, 0.987 |
| 95 | Size | 13.67 MB | 11.55 MB | 11.57 MB | 16.51 MB |
| | PSNR, SSIM | 43.4 dB, 0.997 | 39.3 dB, 0.996 | 37.8 dB, 0.993 | 40.2 dB, 0.993 |
| Time | | 6 to 15 s | 0.5 to 0.7 s | 7 to 8 s | 0.3 s |

- **Quality is not on one scale**: compare sizes at the same error. By that a JPEG XL is about three quarters of the size of a
  JPEG, and an AVIF about three fifths.
- **Take JPEG XL** for speed, and **AVIF** where a browser is to open the picture. WebP is for programs that open neither.

## How each format was read back

By programs that share no code with this crate, in December 2026: photos of 24 and 22 MP, whole or reduced.

| Format | Read by | Samples |
|---|---|---|
| PNG, 8 and 16 bits | libpng 1.6.59 | The same |
| TIFF, 8 and 16 bits, with and without compression | libtiff 4.7.2, tifffile 2026.12.12 | The same |
| TIFF, 32-bit floats | tifffile 2026.12.12 | The same, those over white too |
| OpenEXR, 16 and 32 bits | OpenEXR 3.5.5 | The same |
| JPEG XL without losses, 8 and 16 bits | libjxl 0.13.0 | The same |
| JPEG | libjpeg-turbo 3.2.1, Pillow | As lossy as above |
| JPEG XL with losses, in sRGB, Display P3, PQ and HLG | libjxl 0.13.0, ffmpeg 9.1 | As lossy as above |
| AVIF, 10 and 12 bits, in the same and Adobe RGB | libavif 1.4.2, ffmpeg 9.1 | As lossy as above |
| WebP, with and without losses | libwebp 1.6.0 | As lossy as above; without losses, the 8 bits given |
| DNG | Adobe's `dng_validate`, ExifTool | [See below](#dng) |

ExifTool 13.71 found camera, exposure, place, serial numbers and rating in each but OpenEXR, which has none, and the colour space
as it is named above. With `redact`, neither it nor a search of the files' bytes found the place, the town or a serial number.

**Refused**, with `Error::Unsupported` or `Error::Inconsistent`: 16 bits in a JPEG or WebP; PQ and HLG in 8 bits, so in those two; four inks in anything
but TIFF; a device's profile in JPEG XL, and Adobe RGB in one with losses; grey in a WebP; floats in anything but TIFF and OpenEXR, and all else
in OpenEXR.

**What it adds to a program.** This crate's own dependencies are those of 0.3.0. `fcs-raw-codecs` brings 36 more crates for AVIF, 2 for JPEG
XL and 5 for WebP, with a C compiler for that one.

## DNG

`Dng` saves a decoded `Raw`: the mosaic of a Bayer, X-Trans or other filter of up to 6 x 6, a monochrome
sensor's samples, or linear light in three colours. Whole samples are written in 16 bits, and
`Raw::floats` in 32-bit floats, in strips without compression, or compressed: see below. A finished
picture, such as the JPEG a High Efficiency NEF opens as, is refused, and so is a damaged file.

| Kept | How |
|---|---|
| Samples, areas, levels, black patterns and their row and column deltas | Exactly; linearized already |
| White balance, exposure, noise | As the `Raw` has them |
| Colour profile: lights, matrices, maps, look, tone curve, gain tables | All. A file with no curve of its own is saved without one, so that each program uses its default |
| Opcodes before the demosaic (gain maps, bad pixels) | Applied to the samples already |
| Lens corrections and opcodes after the demosaic | Written as opcodes |
| A camera's own lens data, in its maker note | Only with `Dng::lens(true)`, as opcodes: see below |

`encode` decodes what it has made and compares every sample, and returns an error rather than a file that
differs.

A Blackmagic camera's DNG says +1.7 to +4 EV over data already well exposed. This crate limits it to +1,
and the DNG saved says that. To save what the file states, put it back first:

```rust,ignore
let about = fcs_raw::metadata::read(&bytes)?;
let stated = about.tags.iter().find(|tag| tag.id == 0xC62A); // BaselineExposure
if let Some(Value::SignedRational(ev)) = stated.map(|tag| &tag.value) {
    raw.exposure = ev[0].0 as f32 / ev[0].1 as f32;
}
```

### The camera's lens data

Sony, Fujifilm, Olympus, Panasonic and Nikon Z files say what the lens did to the picture, each in the maker's
own way ([METADATA.md](METADATA.md#lens-corrections)). `Dng::lens(true)` writes that as DNG's opcodes, which
Adobe's programs and others then apply to every picture they make of the file:

- distortion and lateral colour as WarpRectilinear2, a polynomial of the eighth power for each colour, and as the
  WarpRectilinear that programs older than DNG 1.6 go by, which has even powers up to the sixth;
- vignetting as FixVignetteRadial. That is 1 in the middle, so a camera's light there is added to the exposure.

It is off unless asked for, because a user of such programs cannot turn it off. Corrections that the samples have
had already are left out, and a DNG's own opcodes are always kept and never joined by others. The preview in the
file is not corrected. All 669 sample files with such data could be written. How far the opcodes are from it at
worst, within the picture, by file:

| Maker | Files | WarpRectilinear2, median and worst | WarpRectilinear | Light |
|---|---|---|---|---|
| Sony | 126 | 0.28, 1.6 pixels | 0.30, 4.2 pixels | 0.1%, 0.9% |
| Fujifilm | 121 | 0.43, 2.7 pixels | 0.83, 7.4 pixels | 0.4%, 2.1% |
| Panasonic, and Leica's of its make | 335 | under 0.05 pixels | 0.05, 2.7 pixels | |
| Nikon Z | 38 | under 0.05 pixels | 0.41, 1.0 pixels | |
| Olympus, OM System | 49 | under 0.05 pixels | under 0.05 pixels | |

The worst are of a GFX100RF, of 100 megapixels. Sony's and Fujifilm's data is a few points joined by straight lines,
whose corners no polynomial follows.

Adobe's `dng_validate` (DNG SDK 1.7.1) finds no fault in the DNGs of 15 cameras, plain, compressed and with lens data,
and ExifTool 13.71 none in those looked at. What it makes of the plain and the compressed ones is the same to the bit. For
seven of them with lens data, its corrected picture is on average 0.02% to 0.25% of white from the uncorrected one
bent and lit by the camera's own numbers, where the uncorrected one is 0.1% to 7.6% away.

### Compressed samples

`Dng::compressed(true)` loses nothing and is off unless asked for.

| Samples | Stored as | Told from |
|---|---|---|
| 16-bit mosaic, Bayer | Lossless JPEG (compression 7), tiles of 480 x 480, two components | The one two to the left, of the same colour |
| 16-bit mosaic, X-Trans | The same, three components | The one three to the left. Six would be nearer the same colour, and make files about a tenth smaller, but not every reader takes what that needs |
| 16-bit, monochrome or linear light | The same, a component for each of a pixel's samples | The pixel to the left |
| 32-bit floats | Deflate (8) after TIFF's predictor for floats: 34894 for Bayer, else 3 | The one two to the left, or one |

Each tile has Huffman codes of its own. JPEG XL is not written, as only readers of DNG 1.7 open it.

Size of the uncompressed DNG over that of the compressed one, for the 1,704 sensor images of a corpus of
1,730 files; all came back to the bit:

| Sensor | Files | Median | Least | ISO to 200 | 201 to 800 | 801 to 3200 | Above |
|---|---|---|---|---|---|---|---|
| Bayer | 1,525 | 2.03 | 1.12 | 2.03 | 2.04 | 1.87 | 1.55 (12 files) |
| X-Trans | 67 | 1.65 | 1.39 | 1.66 | 1.62 | | 1.80 (2 files) |
| Bayer and X-Trans | 1,592 | 2.01 | 1.12 | | | | |
| Linear light | 101 | 2.12 | 1.15 | 2.16 | 2.12 | 2.04 | 1.41 (1 file) |
| Monochrome | 5 | 1.69 | 1.38 | | | | |
| Floats | 6 | 3.45 | 1.70 | | | | |

A median file is 0.83 of the size of the camera's own, and takes the same 0.2 s to save as an uncompressed
one on 16 cores.

## Checked with other programs

December 2026, on Windows 11 unless it says otherwise.

| Reader | Files | Result |
|---|---|---|
| ffmpeg, with libjxl | 4 photos, 3 of them turned, in 11 colour spaces, all lossless formats and depths: 240 files | Every sample the same, upright |
| ffmpeg | The same in JPEG at quality 92, 9 spaces: 36 files | 34.6 to 47.9 dB from the original |
| Windows' imaging component | PNG and TIFF of one of them in 9 spaces in 8 bits, 5 in 16; it has no JPEG XL | Every sample the same |
| ExifTool 13.71, `-validate` | All formats and DNG, with all metadata, rights alone, none, and redacted | No errors; minor warnings on TIFF. Orientation is 1 in all; place, serial numbers and rights are where they were asked for and nowhere else; each profile has its name |
| ffmpeg | PQ and HLG in PNG and JPEG XL, of one photo | The same samples; BT.2020, PQ or HLG named; at most 687 cd/m² and 78 on average, for a peak of 3.39 times white |
| libultrahdr, on Linux | A gain map, by its ISO description and by XMP alone | HDR light 0.03 stops off on average; peak 3.30 times white of 3.40 |
| Chromium, on a display without HDR | The same: gain map, PQ, HLG | All open rightly. The JPEG with a gain map looks as the one without: 1.1 of 255 apart on average |
| Adobe DNG SDK 1.7.1, `dng_validate` on Linux | 239 DNGs saved again and 26 other cameras' files, compressed, with metadata | All 265 are valid. Told to write a DNG of its own as well, it crashes on 19: see below |
| The same, its first stage written out | 33 of them, compressed and not | The same samples from both |
| rawler 0.8 | The same 33, floats and X-Trans among them | Every sample the same as here |
| ffmpeg | The same 33 | It opens 16 of the 19 Bayer ones and none of the other kinds. The 3 have a step of just 32,768, after whose code T.81 has no more bits, and ffmpeg reads 16 |

No display with HDR was at hand, so nobody has looked at these files on one.

`dng_validate` also renders. Its picture of the original DNG against that of the one saved here, in 16
bits, for 34 files saved by version 0.2: the same to the last bit for 21, 48 dB or more apart for 12, and
16 dB for the Blackmagic camera. That is the exposure and nothing else: of five Blackmagic files saved as
they open, its pictures are 8 to 25 dB apart, and with the stated exposure put back all five are the same to
the last bit.

**The validator's crashes** are its own. They come with `-dng`, as it writes the EXIF of its output (a
buffer overflow that glibc stops in `exif_tag_set`), for files with an ImageUniqueID, whose 32 characters
are what EXIF asks for. 17 of the 239 original DNGs crash it, and 19 of the files saved here, which carry
that tag over. The same files saved without metadata do not crash it.

`tests/corpus.rs` does the same with this crate's own `develop`, for every file of a folder: see
[how to run it](#running-the-checks).

## Running the checks

```text
cargo test --test end_to_end
FCS_RAW_CORPUS=<folder of raw files> FCS_RAW_EVERY=10 cargo test --release --test corpus
```
