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

- **Depth** is that of the samples given: nothing is widened or narrowed on the way. A JPEG is refused
  16 bits.
- **Orientation** is applied once, to the pixels. The file then says it is upright, whatever the raw
  file or its XMP said; its size and thumbnail are the new picture's.
- **Metadata** is what `keep` says: `All`, the photographer's `Rights` alone, or `Nothing`. `redact`
  leaves out the place, or serial numbers and the like. EXIF is copied tag by tag from a list of those
  that are still true of the new picture. The maker note, places in the old file, and settings other
  programs made for the raw file are not copied.

## DNG

`Dng` saves a decoded `Raw`: the mosaic of a Bayer, X-Trans or other filter of up to 6 x 6, a monochrome
sensor's samples, or linear light in three colours. Whole samples are written in 16 bits, and
`Raw::floats` in 32-bit floats, in strips without compression. A finished picture, such as the JPEG a
High Efficiency NEF opens as, is refused, and so is a damaged file.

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

A Blackmagic camera's DNG says +2 to +4 EV over data already well exposed. This crate limits it to +1,
and the DNG saved says that.

## Checked with other programs

December 2026, on Windows 11 unless it says otherwise.

| Reader | Files | Result |
|---|---|---|
| ffmpeg, with libjxl | 3 photos in 7 colour spaces, all lossless formats and depths: 126 files | Every sample the same |
| ffmpeg | The same in JPEG at quality 92: 21 files | 40.1 to 44.3 dB from the original |
| Windows' imaging component | JPEG, PNG and TIFF; it has no JPEG XL | PNG and TIFF samples the same; profile, orientation and camera read |
| ExifTool 13.71, `-validate` | All formats and DNG | No errors; minor warnings on TIFF, and its table does not have deflate's number 8 |
| Adobe DNG SDK 1.7.1, `dng_validate` on Linux | 36 DNGs saved again, 36 other cameras' files saved as DNG | 34 and 35 are valid. On the other three it crashes as it writes its own output; two of the originals crash it as well |

`dng_validate` also renders. Its picture of the original DNG against that of the one saved here, in 16
bits, for the 34 it can render: the same to the last bit for 21, 48 dB or more apart for 12, and 16 dB for
the Blackmagic camera, for the reason above.

`tests/corpus.rs` does the same with this crate's own `develop`, for every file of a folder: see
[how to run it](#running-the-checks).

## Running the checks

```text
cargo test --test end_to_end
FCS_RAW_CORPUS=<folder of raw files> FCS_RAW_EVERY=10 cargo test --release --test corpus
```
