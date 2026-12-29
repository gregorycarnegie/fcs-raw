# Colour and lens accuracy

What was measured, on what, and the limits the tests hold it to.

## Colour on test charts

`Rendering::Neutral` on 24 photos of ColorChecker charts from the sample files the decoders are
checked with. No matrix in this crate was fitted to a chart, so all of them are held out. None of
the files carries a colour profile: this first table is by the typical matrix of each maker's cameras
(`Maker`), which is the crate's last resort and so its worst case. A DNG's own profile, a DCP given to
the editor, or the camera's [own measured colours](#cameras-with-measured-colours) replace it.

White is balanced on the chart's N6.5 patch by `grey_card`, brightness is scaled to its N5 patch,
and each patch's middle third is compared with the published Lab values (D50) by CIEDE2000. The
light is the one the white balance stands for; with a maker's matrix it is approximate, the
tint most of all.

| Camera | Colours | Light | Median ΔE00 | Worst (patch) |
|---|---|---|---|---|
| Canon EOS 5D | Maker | 6321 K, -12 | 2.5 | 6.5 (12) |
| Canon EOS-1D X | Maker | 6687 K, -20 | 2.5 | 4.6 (18) |
| Canon PowerShot G6 | Maker | 5558 K, -5 | 3.2 | 6.2 (2) |
| GFX 100 | Maker | 5129 K, +7 | 2.5 | 6.4 (18) |
| GFX 100 | Maker | 5097 K, +7 | 2.7 | 6.3 (18) |
| GFX100 II | Maker | 3898 K, +16 | 2.8 | 8.2 (18) |
| X-T4 | Maker | 4899 K, +29 | 2.1 | 6.3 (18) |
| X100S | Maker | 5657 K, -7 | 2.9 | 5.0 (2) |
| Hasselblad H6D-100cMS | Maker | 9850 K, +77 | 3.3 | 6.8 (7) |
| NIKON D2H | Maker | 7128 K, +13 | 3.8 | 7.2 (12) |
| NIKON D800E | Maker | 6314 K, -17 | 2.3 | 6.1 (18) |
| E-M5MarkII | Maker | 3646 K, +35 | 3.4 | 11.3 (12) |
| E-M5MarkIII | Maker | 4392 K, +53 | 2.5 | 9.7 (18) |
| DC-G9 | Maker | 5828 K, +66 | 2.1 | 8.1 (18) |
| IQ3 100MP Trichr | Maker | 9241 K, +7 | 4.1 | 15.3 (16) |
| NX100 | Maker | 9381 K, -66 | 3.7 | 7.5 (12) |
| DSC-RX100M2 | Maker | 6488 K, +118 | 3.2 | 5.0 (16) |
| DSC-RX100M6 | Maker | 5417 K, +66 | 2.9 | 6.9 (18) |
| DSC-RX1RM2 | Maker | 7715 K, +65 | 3.6 | 6.6 (3) |
| DSC-RX1RM2 | Maker | 7617 K, +65 | 2.5 | 5.6 (18) |
| ILCE-7M2 | Maker | 3091 K, +23 | 5.0 | 7.7 (14) |
| ILCE-7RM3 | Maker | 4057 K, +51 | 2.9 | 9.6 (18) |
| NIKON 1 V3 | Maker | 4946 K, +84 | 3.2 | 5.3 (7) |
| DMC-GH2 | Maker | 6101 K, +49 | 2.4 | 5.4 (2) |

Limits: every photo's median under 5.5 and worst patch under 16; the median of the medians under
3.2 (it is 2.9). Patch 18, cyan, is most often the worst: it is outside sRGB, and one matrix for a
whole make cannot place it and the skin tones both. The charts were photographed by many people in
uneven light, which no correction was made for.

    FCS_RAW_CORPUS=<folder> cargo nextest run --release charts_come --no-capture

### Cameras with measured colours

For 52 cameras, and 11 more with the same sensors, `Rendering::Calibrated` and `Rendering::Neutral` have
a profile of their own (`Measured`) for tungsten light and daylight. It is worked out from the camera's
spectral sensitivities, which the Academy's rawtoaces-data has measured, by `examples/calibrate.rs`: the
matrices with which 190 reflectances come out closest to how they look, white staying white. On those
reflectances the median error is 0.7 to 1.3 in daylight and 1.5 to 3.0 in tungsten light, by a
CIE94-like measure.

Six of the photos are of such cameras. The same photos, with the maker's colours and with their own:

| Camera | Light | Median ΔE00 | Worst (patch) | Mean of the two skin patches |
|---|---|---|---|---|
| Canon EOS 5D | 6321 K, -12 | 2.5 → 1.5 | 6.5 (12) → 3.1 (2) | 1.8 → 1.8 |
| GFX 100 | 5129 K, +7 | 2.5 → 1.9 | 6.4 (18) → 5.5 (15) | 2.9 → 3.0 |
| GFX 100 | 5097 K, +7 | 2.7 → 2.6 | 6.3 (18) → 5.9 (15) | 3.3 → 3.8 |
| X-T4 | 4899 K, +29 | 2.1 → 1.9 | 6.3 (18) → 4.4 (2) | 2.3 → 2.3 |
| NIKON D800E | 6314 K, -17 | 2.3 → 1.7 | 6.1 (18) → 5.1 (19) | 2.1 → 2.9 |
| ILCE-7RM3 | 4057 K, +51 | 2.9 → 2.2 | 9.6 (18) → 6.9 (12) | 3.5 → 4.4 |

The median of the medians goes from 2.5 to 1.9, and the worst patch from 9.6 to 6.9; the test holds
them under 2.0 and 8.0. Cyan gains most. Skin is a little further off, 3.0 for 2.6. None of the six was
taken in tungsten light, so nothing here checks that half of the profiles on a photo. The other 18 photos
are of cameras without measurements, and are as in the first table.

## Profiles, compared with Adobe's DNG SDK

`dng_validate` of the DNG SDK 1.7.1 was built and run, not read, on made-up DNGs with every part of
a profile (two and three lights, hue/saturation maps, look table, tone curve, gain table maps) and
on 44 DNGs from cameras. The made-up ones agree within 0.003 of full scale, and those numbers are in
the tests (`whole_profiles_give_what_adobes_sdk_does`). On the cameras' the median ΔE00 is mostly
0.4 to 1.6. Known differences, all choices of the renderer that the DNG specification leaves open:

- Between three lights, how their matrices are blended. At one of the lights the two agree to 0.07.
- Adobe's renderer sets black by itself where a file asks for no black rendering; this one does
  not (up to 2.1 on Samsung's phones).
- Highlights over white are rolled off here and cut there.
- `ProfileGainTableMap` is applied by the `Editor` alone. `Raw::develop` leaves it out.

## ICC transforms, compared with LittleCMS

Eighteen profiles, in the four intents, as a device, a proof and a proof with paper white, against
`transicc` of LittleCMS 2.17: 416 colours each, median ΔE94 0.2 to 0.4 for the printers' tables and
0.0 for matrix and grey profiles. Profiles of version 5 (iccMAX) and those that only describe a
scanner are refused.

## Lenses

### Made-up lens

On a made-up lens with 6% barrel distortion, 0.3% of lateral colour either way and 60% of the light
gone at the corners, through the whole editor:

| Test | Before | After | Limit |
|---|---|---|---|
| A grid's lines, farthest from straight, in pixels of 360 | 1.4 | 0.08 | 0.1 |
| A flat field, brightest over darkest | 148% | 0.3% | 0.4% |
| An edge near the side, red from blue, in pixels | 0.42 | 0.02 | 0.1 |

### The cameras' own lens data, against their own JPEGs

Patches of each file's JPEG were looked for in the picture rendered here, without the lens data and
with it. The numbers are how far off the detail is, in ten thousandths of its distance from the middle
and apart from the picture's scale: 10 is one pixel in the corner of a 1,600 pixel wide picture.

| Camera | Without | With |
|---|---|---|
| Olympus E-P7, E-PL5, SH-2 | 187, 130, 264 | 12, 11, 5 |
| OM System OM-1 | 35 | 7 |
| Panasonic FZ1000 II, S1R II, TZ71 | 352, 136, 400 | 17, 14, 19 |
| Panasonic FZ300, G10, GX80 | 154, 163, 128 | 8, 10, 9 |
| Panasonic GH5, GX800, GF6 (little to correct) | 13, 23, 29 | 12, 16, 26 |
| Nikon Z 6, Z 6II, Z 7, Z 7II | 116, 105, 78, 88 | 12, 10, 7, 9 |
| Nikon Z 5, Z 30 | 20, 49 | 12, 13 |
| Fujifilm X-T3, X-T4 (read since 0.2) | 173, 215 | 18, 30 |

Olympus's TG-5 (162 to 92) and E-M1 Mark II (210 to 205) have few patches that are found again, and say
little. This compares with what each camera did, not with a ruler: nobody photographed a grid or an
evenly lit wall for it. Files whose picture is the camera's own JPEG are left as they are.

    cargo run --release --example lens -- <file>...
