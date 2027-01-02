# Changelog

Notable changes to fcs-raw, newest first, in the format of
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Changed

- Removing colour fringes (`optics.defringe`) takes about a third less time in previews. The pictures are the same.

### Fixed

- A damaged JPEG XL file with an empty colour profile is now an error. It used to panic.
- ICC profiles with a tone curve that climbs past the brightest value and falls back are refused. Setting up a transform
  for one took up to 0.2 s.
- Builds with overflow checks, as debug builds are, no longer panic on a large JPEG with many restart markers,
  such as the Pentax K-S2's preview. Release builds read it correctly before too.

## [0.4.0] - 2026-12-31

### Added

- `DevelopParams::measured_colors` can be 2: `Rendering::Calibrated` and `Rendering::Neutral` then turn skin
  from the pink that tungsten light gives it on the 63 cameras with measured colours. By the spectra of
  2202 people its error there goes from about 2.3 to 0.8 (ΔE00). New edits still have 1, until it has been
  judged on portraits, and saved ones do not change.
- PNG, TIFF and JPEG XL pictures open in `decode`, `inspect` and an `Editor` as JPEGs do, with 8 or 16 bits or
  floats, in the colours their ICC profile says. `Format::Png` and `Format::Jxl` name them, and
  `metadata::read` reads their EXIF and XMP.
- `Denoiser`, `Editor::set_denoiser` and `DetailParams::denoiser`: a program's own noise reduction, such as a neural
  network, run and kept as a stage of the editor.
- Lookup tables: `Lut::from_cube`, `Editor::set_lut` and `ColorParams::lut`.
- `ColorParams::black_and_white`, lighter or darker by hue, and `ColorParams::calibration`, which turns and
  strengthens the primaries.
- `DevelopParams::effects`: a vignette of the crop, and grain.
- `Sharpen::masking` keeps sharpening to edges, off skin and skies.
- `Display::Hdr`, for displays that show brighter than white.
- Local edits have a curve, hue, sharpness, noise reduction and defringing.
- `DevelopParams::strokes` takes out wires, hairs and scratches, and `Editor::find_source` finds where to
  copy from for them and for spots.
- `Kind::Polygon` and `Kind::Airbrush`, and `Editor::render_mask`, which shows where a local edit is.
- Fisheyes: `LensProfile::straight_from_lensfun`, `LensProfile::straightened` and `Projection`.
- `metadata::updated` changes and redacts PNG and JPEG XL files too, and `metadata::Update` sets, shifts or
  clears the time, its offset from UTC and the GPS place in a copy.
- `Regions`: faces and other areas with names, read from and written to XMP as the Metadata Working Group and
  Microsoft have them. `Editor::regions` moves them with an edit, and `Export::regions` saves them.
- `metadata::credentials` finds Content Credentials (C2PA), and `Update::credentials` says what becomes of them.
- `Xmp::history` and `Xmp::add_history`, for the steps in `xmpMM:History`.
- `metadata::capabilities` says what can be done with a file: what an edit starts from, whether it can be saved
  as DNG, and whether changes to its metadata go in a copy or a sidecar.
- 11 more `Field`s: releases, models, artworks, owners, licensors, data mining and other constraints.
- `Metadata::iptc_digest` says whether the legacy IPTC records are as they were when their digest was made.
- `Export::chroma` and `Export::progressive`: how finely a JPEG keeps colour, and whether it comes coarse first.
- `Picture::linear` saves linear light as it is, in a TIFF of 32-bit floats or as OpenEXR (`Codec::OpenExr`).
- `Export::parts` gives what goes in a file, for an encoder of a program's own, and `ColorSpace::cicp` a space's numbers
  in H.273. `fcs-raw-codecs`, a crate beside this one, uses them to write AVIF, lossy JPEG XL and WebP.
- `Dng::lens` writes a camera's own lens data into a DNG as opcodes, so that other programs correct its
  distortion, lateral colour and vignetting too; `Dng::keeps_lens` says whether they can be written.
- `Editor::find_red_blue_scale` finds the lens's colour fringes from the picture, and `Editor::find_upright` the
  frame that makes drawn lines upright and level.
- `Editor::stage_as` gives light for a graphics card to make besides bytes, so that output sharpening, 16 bits, floats
  and the HDR spaces can start there, and says what a card cannot do (`Beyond`). `Display::Hdr` is in the shader.

Edits that use none of these are saved as before, and version 0.3 still opens them.

### Changed

- `LensProfile::from_lcp` straightens the picture of a fisheye, whose distortion it left out before.
  `Editor::problems` tells of it for edits saved with such a profile.
- `metadata::updated` refuses a file with Content Credentials, which a changed copy would not agree with, unless
  something is to be redacted: then they are taken out. `metadata::Update` can remove or keep them.
- Copies with changed IPTC records have the records' digest changed with them.
- **Breaking**: `Field::ALL` is a slice, so that a new field no longer changes its type. It has 45 fields, for 34.
  Go through them with `Field::ALL.iter().copied()`.
- zune-jpeg 0.5.19 is the least taken. With 0.5.15, JPEG samples, those in lossy DNGs too, came out rounded
  a little differently.

### Fixed

- Dim photos no longer lose colour in their brightest parts, as a blue sky that turned teal did, when the
  file does not state its white level (most Canon, Nikon, Fujifilm, Olympus and Panasonic files). The
  brightest sample was taken for white even where nothing had clipped. `Raw::white` is now the most the
  file's bits hold for such photos, and `Raw::exposure` is higher to match, so they stay as bright.

## [0.3.0] - 2026-12-29

### Added

- `Editor::recorded` puts in an edit what it was made with besides the photo: fingerprints of the
  camera and lens profiles, and the colours that were looked up. Such an edit gives the same picture
  on another computer, or an error that `Editor::problems` explains.
- `Resource::find_profile`, `Resource::find_lens` and `find_named` say which of a program's profiles
  an edit needs.
- The lens data in Olympus, OM System, Panasonic and Nikon Z files is read and applied: distortion, and
  Olympus's lateral colour. `OpticsParams::lens_data` says which cameras' to go by, and edits saved by
  version 0.2 keep to what that version could read.
- `CameraNotes::shutter_count` for 14 Canon and 28 more Sony models, and `LensId::names` for 39 more lenses.
- `ColorSource::Measured`: `Rendering::Calibrated` and `Rendering::Neutral` have two-light profiles of their
  own for 52 cameras and 11 more with the same sensors, where neither the file nor the editor has one.
  On photos of test charts their median error is 1.9, for 2.5 with the maker's typical colours.
  `DevelopParams::measured_colors` turns them off, as it is in edits saved by version 0.2.
- `DevelopParams::spots`: dust and blemishes healed or cloned over.
- `Kind::Alpha` and `Editor::set_alpha`: local edits by a mask that another program made.
- `Editor::render_scopes`: histogram, brightness, RGB parade and masks of what the display and the
  sensor clipped, with the picture.
- `Editor::render_proof`: the picture through an `IccTransform`, with a mask of what is out of gamut.
- `ColorSpace::Rec2100Pq` and `Rec2100Hlg`, for HDR displays, in 16-bit PNG, TIFF and JPEG XL.
- `Picture::hdr`: a JPEG with a gain map (ISO 21496-1 and Ultra HDR), HDR where it can be shown.
- `Editor::stage` and `edit::stage`: what a graphics card needs to finish a picture, with a shader for
  it. `Ticket` turns into a number and back, for other languages, and `Editor::check` says whether a
  picture that is finished outside the editor is still wanted.
- `Dng::compressed`: samples in tiles of lossless JPEG, and floats in deflate. Half the size at the median.

### Changed

- **Breaking**: `ToneParams`, `Sharpen` and `WhiteBalance` are `#[non_exhaustive]`, as the other settings
  that may grow are. Set their fields one by one, and give a `match` a `_` arm.
- Photos of those cameras come out straight from an `Editor` where they had their lens's distortion.
- Noise reduction is three to five times as fast on small previews, and up to five times on larger ones.
  In small pictures it is also nearer to what it does at full size: edits saved by version 0.2 keep
  their look by `DetailParams::coarse_previews`. Pictures of full size do not change.
- `PARAMS_VERSION` is 2. Version 0.2 does not open edits saved from now on.
- XMP too long for one segment of a JPEG goes on in further ones, in `metadata::updated` and in exports.
  It was an error, or left out of a redacted copy.

### Fixed

- Rendering tiles of one `Editor` from rayon's own threads could wait for itself forever.
- Of many renders with tickets, begun faster than they were done, one that was overtaken could take seconds
  to stop. They go one after the other now, and it takes milliseconds.
- `metadata::read` and `read_from` refuse a file that is no photo with `Unrecognized`, as documented. They
  gave metadata with nothing in it.
- A redacted DNG keeps its other camera profiles, and `Redact::identifiers` also takes out XMP's
  `Identifier` and `HostComputer`.
- `Raw::shot` of a DNG without a maker, such as Blackmagic's, no longer goes blank when it is given XMP.
- The focal length of Canon CRW files, and the shutter speed of the Sigma SD10, which was 15 ms too long.
- `Dng::encode` no longer panics on a picture whose crop is empty.
- The `cicp` tag of the Display P3 profile named BT.709's matrix and limited range, for a picture that is
  RGB in full range.
- A TIFF saved without metadata has the resolution that TIFF asks for.

## [0.2.0] - 2026-12-28

Not on crates.io: its changes came there with 0.3.0.

### Added

- `edit`: an editor. `DevelopParams` are the settings, saved as versioned JSON; `Editor` renders
  them whole, in part or small, on a worker that can be stopped. White balance, exposure, tone,
  curves, colour, detail, noise, lens corrections, crop, perspective, masks, and two demosaics of
  higher quality.
- `metadata`: EXIF, IPTC, XMP and eight makers' notes; `Sidecar` for settings, rating and keywords
  beside a photo; and `updated`, a copy of a JPEG, TIFF or DNG with its XMP changed, or without its
  place and serial numbers.
- `export`: JPEG, PNG, TIFF and JPEG XL with colour profile, metadata and thumbnail; and `Dng`, a raw
  image saved as DNG.
- `inspect`: what a file holds, and its previews, without decoding it.
- `IccProfile` and `IccTransform`: any device's colours, soft proofs and out-of-gamut warnings.
- `ColorProfile`: camera profiles, a DNG's own or a DCP file, with a third light and gain tables.
- `Raw::floats`: the samples of floating-point DNGs as they are, not rounded to 16 bits.
- All 14 DNG opcodes. Those that were missing stopped a file from opening.
- Adobe RGB, BT.2020, ACES AP1 and linear sRGB, beside the spaces there were.
- `Raw::shot`: the camera's make and model, the lens, ISO, shutter speed, aperture and when
  the photo was taken, as far as the file says.
- `Raw::develop16_in`: 16-bit development into Display P3 or linear ProPhoto RGB, which keep
  colours sRGB clips.
- `Raw::recover_highlights`: set it to develop highlights where one or two colours clipped
  from what the others measured. Off by default.

- Features `edit`, `export`, `icc`, `jxl` and `metadata`, all on by default. With
  `default-features = false` the crate only decodes and develops, and brings 28 crates, not 61.

### Changed

- Reading DNGs compressed with JPEG XL is now the feature `jxl`. Programs that turn default features
  off need to name it.
- Bayer files develop with a better demosaic: edges keep their colour, with less zipper pattern
  and coloured noise. Developing takes about a quarter longer.
- Samsung SRW, Canon CR3 and Nikon NEF files and uncompressed 10-, 12- and 14-bit samples
  decode faster, and every camera format's colour is fitted faster. SRW, CR3 and NEF colour is
  now fitted to a smaller preview in the file, which changes it slightly; the raw samples are
  the same.
- Canon's C-RAW files, the smaller of the two kinds of CR3, decode up to a fifth faster on all
  cores.
- Canon, Nikon, Sony, Fujifilm and Panasonic files' colour leans on their own maker's sensors
  as measured in a laboratory. On photos of colour charts the median error falls by a sixth.
- Colour of camera formats is closer to calibrated. Files without a preview (many CRW, FFF,
  MRW, MOS and DCR) are no longer washed out, Hasselblad's 3FR and FFF use the white balance
  and matrix they hold, and scenes of few colours skew the rest less.

### Fixed

- DNGs that say version 1.0 and hold 16-bit lossless JPEG, as Xiaoyi's YIAC 3 writes, decode without
  broken tiles. The bits of their largest differences were skipped.
- DNG opcodes are applied in the order the file lists them. Files with several kinds in one list, as
  DJI's Osmo Action writes, develop differently.
- DNG profiles whose hue map or look table works on sRGB-encoded brightness develop with the right
  brightness. Its scale was applied to linear light.
- Linear DNGs with a look table and no tone curve get Adobe's usual one, which that table is made for.
- DNGs whose two calibrations are far apart no longer get the colours of a wrong light, when the search
  for the shot's light swung between two.
- Compressed Fujifilm RAF files decode on rayon's current pool, so they keep to its number of
  threads. They started one of their own for each stripe of the image.
- Sony ARW files from before about 2017 and the DSC-R1's SR2, the Hasselblad Lunar and Nikon
  Coolpix NRW files develop with their own black level. It was read as 0, which left a purple
  or grey veil over the shadows.
- Most Panasonic RW2 and Leica RWL files develop with the right black level, so dark photos keep
  their colour. It was read 15 levels low, which greyed them, and in some files was measured from
  the edge of the picture, which tinted them.
- Pentax PEF, Samsung NX1 and NX500, Epson R-D1, Kodak DCS 520 and 560 and Canon EOS D2000 files
  develop with their own black level. It was read as 0, which left a purple or grey veil.
- Photos taken with the camera set to black and white develop in colour by the white balance
  the file states, as most makers' do. Their preview is grey, which left them tinted or with
  red and blue swapped.
- Samsung NX300, NX300M, NX2000 and Galaxy NX files no longer come out green and purple: they
  state another sensor's colour filter, which is now checked against the photo.
- Fujifilm's EXR compacts (F550 to F900, HS20 to HS33, X10, X-S1, XF1), the X100, and X-T5 and
  X-M5 files cropped to 16:9 develop with the black level they state. It was read from outside
  the picture, which left them washed out in the wrong colours. X-Pro1 files no longer come out
  pale and banded: how their samples are packed is read from the file.
- Sony ARQ files, which merge four pixel-shift photos, decode to three-colour linear RGB. They
  were read as a mosaic and came out as noise.
- Kodak DCS 520 and 560 and Canon EOS D2000 files are no longer pale with lavender whites:
  their samples are stored compressed in tone, and are now expanded by the curve in the file.
- Nikon small RAW (sNEF) files, as the D4S and D810 write them, decode to three-colour linear
  RGB. They were read as a mosaic and came out as noise.

## [0.1.0] - 2026-12-25

First release.

### Added

- `decode`, and `decode_within` with a size limit, for DNG and the camera makers' own
  formats. The [README](https://github.com/gregorycarnegie/fcs-raw#what-it-decodes) lists them.
- `Raw::develop` to 8-bit sRGB and `Raw::develop16` to 16-bit sRGB.
- Damaged files open with what survives, flagged by `Raw::partial`.
- `Error`, which tells an unrecognized file from an unsupported, oversized or damaged one.

[Unreleased]: https://github.com/gregorycarnegie/fcs-raw/compare/v0.4.0...HEAD
[0.4.0]: https://crates.io/crates/fcs-raw/0.4.0
[0.3.0]: https://crates.io/crates/fcs-raw/0.3.0
[0.2.0]: https://github.com/gregorycarnegie/fcs-raw/tree/85e0812db659507195fb33e0226811acd33c63b5
[0.1.0]: https://crates.io/crates/fcs-raw/0.1.0
