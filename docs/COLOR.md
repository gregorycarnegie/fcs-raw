# Colour and lens accuracy

What was measured, on what, and the limits the tests hold it to.

## Colour on test charts

`Rendering::Neutral` on 24 photos of ColorChecker charts from the sample files the decoders are
checked with. No matrix in this crate was fitted to a chart, so all of them are held out. None of
the files carries a colour profile: each uses the typical matrix of its maker's cameras (`Maker`),
which is the crate's fallback and so its worst case. A DNG's own profile, or a DCP given to the
editor, replaces it.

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

On a made-up lens with 6% barrel distortion, 0.3% of lateral colour either way and 60% of the light
gone at the corners, through the whole editor:

| Test | Before | After | Limit |
|---|---|---|---|
| A grid's lines, farthest from straight, in pixels of 360 | 1.4 | 0.08 | 0.1 |
| A flat field, brightest over darkest | 148% | 0.3% | 0.4% |
| An edge near the side, red from blue, in pixels | 0.42 | 0.02 | 0.1 |
