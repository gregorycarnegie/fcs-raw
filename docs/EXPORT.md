# Export

`fcs_raw::export` writes finished pictures (`Export`) and raw images (`Dng`). This page says what goes
in each file, and how the files were checked with other programs.

## Finished pictures

| | JPEG | PNG | TIFF | JPEG XL |
|---|---|---|---|---|
| Bits | 8 | 8, 16 | 8, 16 | 8, 16 |
| Colours | Grey, RGB | Grey, RGB | Grey, RGB, four inks | RGB |
| Losses | Yes, by `quality` | No | No | No |
| Colour profile | ICC | ICC | ICC | Named by its primaries and curve |
| EXIF and XMP | Yes | Yes | Yes | Yes |
| Thumbnail | Yes | No | No | No |
| HDR | A gain map | PQ, HLG | PQ, HLG | PQ, HLG |

- **Depth** is that of the samples given: nothing is widened or narrowed on the way. A JPEG is refused
  16 bits.
- **Orientation** is applied once, to the pixels. The file then says it is upright, whatever the raw
  file or its XMP said; its size and thumbnail are the new picture's.
- **Metadata** is what `keep` says: `All`, the photographer's `Rights` alone, or `Nothing`. `redact`
  leaves out the place, or serial numbers and the like. EXIF is copied tag by tag from a list of those
  that are still true of the new picture. The maker note, places in the old file, and settings other
  programs made for the raw file are not copied.

## HDR

- **PQ and HLG** (ITU-R BT.2100) are colour spaces, `Rec2100Pq` and `Rec2100Hlg`, for 16-bit PNG, TIFF and
  JPEG XL; 8 bits are refused. White, light of 1, is 203 cd/m², as BT.2408 has it. PQ goes to 10,000 cd/m²
  and HLG to 1,000 on its display. PNG says so in `cICP` and `cLLI`, JPEG XL by its own names, and all but
  JPEG XL in the ICC profile, whose `cicp` tag names the curve.
- **A gain map** makes a JPEG HDR: `Picture::hdr`. The file is the ordinary picture, and beside it a smaller
  one of how much brighter each place is. It is described both by ISO 21496-1 and by Ultra HDR 1.0's XMP.
  Programs that know neither show the ordinary picture. The map is in colour, of half the size, and adds
  about a third to the file.
- **How bright** is up to you: `Editor::render_linear` gives light without a tone curve, so its exposure sets
  the HDR picture's. There is no tone curve made for HDR displays yet.
- `metadata::updated` keeps a gain map, and a redacted copy leaves it out.

[The module's documentation](../src/export/mod.rs) has the code.

## Lossy JPEG XL and AVIF

Neither is written. Measured in December 2026 on one 24 MP photo in Display P3, 16 bits in, on 16 cores,
each file read back by ffmpeg:

| Encoder | Quality | Size | PSNR | SSIM | Time |
|---|---|---|---|---|---|
| JPEG, `jpeg-encoder` | 80 / 90 / 95 | 1.28 / 3.07 / 5.29 MB | 43.5 / 45.8 / 46.9 dB | 0.974 / 0.982 / 0.986 | 0.2 to 0.3 s |
| AVIF, 10 bits, `ravif` 0.13 at speed 6 | 80 / 90 | 0.34 / 0.75 MB | 44.1 / 46.2 dB | 0.974 / 0.981 | 1.0 s at speed 10 to 8.6 s at 4 |
| JPEG XL, `jixel` 0.6 without SIMD | 80 / 90 / 95 | 0.31 / 0.69 / 2.34 MB | 41.8 / 44.5 / 47.2 dB | 0.966 / 0.975 / 0.984 | 0.5 to 0.6 s |

Quality is not on one scale: compare sizes at the same error. There both newer formats are a quarter to
under a half of a JPEG's size. What stands in the way is this crate's rule that a codec forbids `unsafe` code:

- **AVIF.** `rav1e`, the only encoder in Rust, has `unsafe` code in 50 files and brings about 60 crates.
  `ravif` tags files as sRGB alone; wide gamut and PQ need `rav1e` and a container written for them. For wide
  gamut on the web it is the better of the two, as browsers open it.
- **JPEG XL.** `jixel` reads slices unchecked, also without SIMD. `jpxl-encode` has no `unsafe` of its own, but
  what it is built on has, and it was months old. Others are AGPL or GPL, or wrap the C++ library.

An application can give either encoder what `render_rgb16` returns.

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
| A lens profile from another camera's maker note | Not kept: DNG has no tag for it |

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
