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
| Curves | F. Fritsch and R. Carlson's monotone cubics, 1980 |
| Colour mixer | Oklab, B. Ottosson, 2020 |
| `Display::Agx` | After T. Sobotka's AgX; checked against the figures of B. Wrensch's published fit |
| `Display::Aces` | K. Narkowicz's published fit, 2015; compared with S. Hill's |
| Colour differences | CIEDE2000, as G. Sharma, W. Wu and E. Dalal give it, 2005 |
| Colour temperature | The CIE's daylight, A. Robertson's method and the published approximations named in `develop/color.rs` and `edit/white.rs` |
| Colour spaces | IEC 61966-2-1, ITU-R BT.2020 and BT.2087, the ACES project's documents, CSS Color 4, Adobe RGB (1998) |
| DNG's opcodes, profiles and gain tables | The DNG specification |
| XMP, IPTC, EXIF, ICC, PNG, TIFF, JPEG XL's container | Their published standards |

## Tables and names

| What | From |
|---|---|
| Maker note tag numbers and meanings | Facts from ExifTool's published tag documentation, each checked on sample files. No code of ExifTool's was read or used |
| Nikon's two 256-byte key tables | dcraw 9.28, D. Coffin, whose terms leave all but its Foveon code free for all uses |
| Sony's cipher | Arithmetic: the cube of the byte, modulo 249 |
| Lens names (`metadata/maker/lenses.rs`) | Made from the names that cameras wrote beside each number, in the sample files |
| ARRI's and Light's shot data | Worked out from sample files |
| ColorChecker values (`edit/charts.rs`, a test) | BabelColor's published averages for charts made before November 2014 |

**Lens databases are not included.** Lensfun's is CC BY-SA 3.0 and Adobe's lens and camera profiles are
Adobe's. The crate reads both kinds of file, so an application can let its user name one that is on their
computer.

## Tests

- Test files are made by the tests themselves, but for `testdata/grey16.jpg`, a grey square. No
  photograph is in the repository. Tests over photographs take a folder from the person who runs them.
- Expected values of some opcode and profile tests are the output of Adobe's DNG SDK 1.7.1, whose
  `dng_validate` was built and run. Its source was not read.
- LittleCMS 2.17's `transicc`, ExifTool 13.71, ffmpeg with libjxl and Windows' imaging component were
  run to compare with, and nothing of theirs is included.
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

What these depend on in turn is under MIT, Apache-2.0, BSD-3-Clause, 0BSD, Zlib or Unicode-3.0. The IJG
licence asks a program's documentation to say that it is based in part on the work of the Independent
JPEG Group. `rawler` (LGPL-2.1) is used by tests alone and is never linked into the library.

None of them decodes TicoRAW or JPEG XS.
