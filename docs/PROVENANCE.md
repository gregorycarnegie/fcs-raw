# Where the code and its data come from

fcs-raw is MIT OR Apache-2.0. The formats' decoders are in the
[README](../README.md#licence-and-provenance); this page has the rest: editing, colour, metadata and
export. Whoever adds an algorithm, a table, a test file or a dependency adds a line here.

## Algorithms

Each is written from the publication, not from another program's code.

| What | From |
|---|---|
| Quality demosaic for Bayer | L. Zhang and X. Wu, directional LMMSE, 2005 |
| Quality demosaic for X-Trans | K. Hirakawa and T. Parks, 2005, for choosing by homogeneity; the four directions and repeated passes are F. Markesteijn's idea |
| Noise and sharpness | J.-L. Starck and F. Murtagh's à trous wavelets, 1994 |
| Shadows, highlights, clarity | K. He, J. Sun and X. Tang's guided filter, 2013, and its fast version, 2015 |
| Dehaze | The dark channel prior, He, Sun and Tang, 2009 |
| Fingerprints of what an edit was made with | FNV-1a, G. Fowler, L. C. Noll and K.-P. Vo, public domain |
| Spots fitted to their surroundings | P. Pérez, M. Gangnet and A. Blake's guided interpolation, 2003, solved for a disc by S. D. Poisson's integral |
| Curves | F. Fritsch and R. Carlson's monotone cubics, 1980 |
| Colour mixer, black and white | Oklab, B. Ottosson, 2020 |
| Lookup tables | The Cube LUT Specification 1.0, Adobe, 2013, and Resolve's written form of it; between entries, J. Kasson, W. Plouffe and S. Nin's tetrahedra, 1993 |
| Grain | M. Jarzynski and M. Olano's hash `pcg2d`, "Hash Functions for GPU Rendering", 2020, made smooth |
| `Display::Hdr` | E. Reinhard's curve with a white of its own, 2002 (equation 4) |
| Fisheyes | The projections' geometry, M. Thoby's measured one, and the models Lensfun and Adobe document for their profiles |
| Lateral colour and leaning lines from the picture | This crate's own least squares |
| `Display::Agx` | After T. Sobotka's AgX; checked against the figures of B. Wrensch's published fit |
| `Display::Aces` | K. Narkowicz's published fit, 2015; compared with S. Hill's |
| Colour differences | CIEDE2000, as G. Sharma, W. Wu and E. Dalal give it, 2005 |
| Colour temperature | The CIE's daylight, A. Robertson's method and the published approximations named in `develop/color.rs` and `edit/white.rs` |
| Colour spaces | IEC 61966-2-1, ITU-R BT.2020 and BT.2087, the ACES project's documents, CSS Color 4, Adobe RGB (1998) |
| DNG's opcodes, profiles and gain tables | The DNG specification |
| Lossless JPEG for DNG (`export/ljpeg.rs`) | ITU-T T.81: predictor 1, and Huffman codes by its annex K.2 |
| PQ and HLG (`develop/hdr.rs`) | ITU-R BT.2100 and SMPTE ST 2084; white from ITU-R BT.2408; their numbers in files from ITU-T H.273 |
| Gain maps (`export/gain_map.rs`) | ISO 21496-1, Google's published Ultra HDR 1.0 format, and CIPA DC-007 for two pictures in a file |
| XMP, IPTC, EXIF, ICC, PNG, TIFF (with LZW and PackBits), JPEG XL's container | Their published standards |

## Tables and names

| What | From |
|---|---|
| Splitting long XMP, and MD5 for its name (`metadata/extended.rs`) | Part 3 of Adobe's XMP specification, and RFC 1321's description of the digest, with its test values. Its table of sines is computed. None of RFC 1321's code was used |
| Face regions, licences and releases, Content Credentials (`metadata/regions.rs`, `editorial.rs`, `credentials.rs`) | The Metadata Working Group's guidance 2.0, IPTC's Photo Metadata Standard, PLUS's licence data format and the C2PA specification's list of where each format keeps them |
| Maker note tag numbers and meanings | Facts from ExifTool's published tag documentation, each checked on sample files. No code of ExifTool's was read or used |
| Nikon's two 256-byte key tables | dcraw 9.28, D. Coffin, whose terms leave all but its Foveon code free for all uses |
| Sony's cipher | Arithmetic: the cube of the byte, modulo 249 |
| Camera colours (`dng/measured.rs`) | Worked out by `examples/calibrate.rs` from the sensitivities and training reflectances of [rawtoaces-data](https://github.com/AcademySoftwareFoundation/rawtoaces-data) (commit e9b8503, each file Apache-2.0, 44 cameras by Wētā Digital, 7 by the Academy's SciTech Council, 1 by the National Physical Laboratory) and its copy of the CIE 1931 observer (CC BY 4.0). Which cameras share a sensor: its `aliases.json`. The daylight components and illuminant A are the CIE's. Only the matrices are in the crate. Jiang's and Zhao's databases were not used, as their licences do not allow it or are not stated |
| Skin in warm light (`SKIN` in `dng/measured.rs`) | Four numbers, worked out by `examples/calibrate.rs` from the same sensitivities and NIST's [Reference Data Set of Human Skin Reflectance](https://doi.org/10.18434/M38597) (Cooksey, Allen and Tsai, 2017): created by employees of the National Institute of Standards and Technology, not subject to copyright in the United States, and provided "as is", without warranty. The spectra it was only checked against, among them the International Skin Spectra Archive's, whose data states no licence, are named in [COLOR.md](COLOR.md#skin-in-warm-light). None of them is in the crate or was fitted to |
| Lens names (`metadata/maker/lenses.rs`) | Made from the names that cameras wrote beside each number, in the sample files. For 39 numbers without one, the name in ExifTool's published tag documentation, where it has only one and a sample file's focal length fits it |
| ARRI's and Light's shot data | Worked out from sample files |
| Lens data of Olympus, Panasonic and Nikon Z | Where it is: ExifTool's published tag documentation. What its numbers mean: fitted here to how sample files' own JPEGs differ from their raw images (`examples/lens.rs`) |
| ColorChecker values (`edit/charts.rs`, a test) | BabelColor's published averages for charts made before November 2014 |

**Lens databases are not included.** Lensfun's is CC BY-SA 3.0 and Adobe's lens and camera profiles are
Adobe's. The crate reads both kinds of file, so an application can let its user name one that is on their
computer.

## Tests

- Test files are made by the tests themselves, but for `testdata/grey16.jpg`, a grey square. No
  photograph is in the repository. Tests over photographs take a folder from the person who runs them.
- Expected values of some opcode and profile tests are the output of Adobe's DNG SDK 1.7.1, whose
  `dng_validate` was built and run. Of its source only the header of build flags was read, to build it.
- Pillow, imagecodecs, tifffile and c2pa-python made and checked pictures, and signed them with a key made
  for the purpose. None of them, nor a picture of theirs, is in the repository.
- LittleCMS 2.17's `transicc`, ExifTool 13.71, ffmpeg with libjxl, Google's libultrahdr, Chromium and
  Windows' imaging component were run to compare with, and nothing of theirs is included.
- Nikon High Efficiency tests use the codestream's four marker bytes and zeros:
  [the rules](NIKON_HE.md#rules-for-contributors).

## Dependencies

| Crate | For | Licence |
|---|---|---|
| `rayon`, `wide` | Threads, SIMD | MIT OR Apache-2.0 (`wide` also Zlib) |
| `zune-jpeg`, `zune-jpegxl` | Reading JPEG, writing JPEG XL | MIT OR Apache-2.0 OR Zlib |
| `jxl-oxide` | Reading JPEG XL | MIT OR Apache-2.0 |
| `jpeg-encoder` | Writing JPEG | (MIT OR Apache-2.0) AND IJG |
| `miniz_oxide` | Writing deflate | MIT OR Zlib OR Apache-2.0 |
| `moxcms` | ICC profiles | BSD-3-Clause OR Apache-2.0 |
| `quick-xml` | XMP and lens profiles | MIT |
| `serde`, `serde_json` | Recipes | MIT OR Apache-2.0 |
| `vstd` | Proof annotations, erased in a build | MIT |

The companions in `crates/`, which this crate does not depend on:

| Crate | For | Licence |
|---|---|---|
| `wgpu`, `pollster`, `bytemuck` | The graphics card | MIT OR Apache-2.0 (`bytemuck` also Zlib) |
| `pyo3` | Python | MIT OR Apache-2.0 |
| `rav1e` | Writing AVIF | BSD-2-Clause |
| `jixel` | Writing JPEG XL with losses | BSD-3-Clause OR Apache-2.0 |
| `webp`, with libwebp | Writing WebP | MIT OR Apache-2.0, libwebp BSD-3-Clause |
| `image-webp` | Reading WebP | MIT OR Apache-2.0 |
| `re_rav1d` | Reading AVIF, in a test alone | BSD-2-Clause |
| `cbindgen` | Making the C header, in a test alone | MPL-2.0 |

Their shader, `edit/stage.wgsl`, is `edit/look.rs` written again in WGSL.

What these depend on in turn is under MIT, Apache-2.0, BSD-2-Clause, BSD-3-Clause, 0BSD, ISC, Zlib or Unicode-3.0. The IJG
licence asks a program's documentation to say that it is based in part on the work of the Independent
JPEG Group. `rawler` (LGPL-2.1) is used by tests alone and is never linked into the library.

None of them decodes TicoRAW or JPEG XS.
