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

### Skin in warm light

A matrix leaves skin too pink in the light of a bulb: by 4 to 7 degrees of hue on these cameras, and its
colour a little weak. `DevelopParams::measured_colors` at 2 puts that right. New edits have 1, without the
correction, until it has been looked at on portraits of many complexions in such light, which has not
been done.

**What it does.** A hue/saturation map, blended with one that changes nothing by the light's temperature
as a DCP's two are: all of it at 2856 K and warmer, half at about 3950 K, none at 6500 K. Pale skin is
turned 3.9 degrees from pink and gets 17% more saturated, deep skin 2.1 degrees and 10%, in the hue and
saturation of linear ProPhoto RGB. Which is which goes by saturation and not by brightness, so that a
dark photo of a pale face is not taken for a deep one. Hues past 0 and 45 degrees and saturations over
3/4 stay as they are, and so do greys.

**How it was found.** By `examples/calibrate.rs`, from the reflectance of 100 people's forearms that NIST
measured (<https://doi.org/10.18434/M38597>) and the cameras' sensitivities: for each camera, what brings
their skin closest to how a person sees it in illuminant A, eyes used to that light (Bradford). It is the
middle one of the 52 cameras' for all of them: under most LEDs that does better than each camera's own.

**How it was checked.** From spectra alone, each camera by the way the editor takes its colours, in 22
kinds of light. Skin is NIST's and, not fitted to, the cheeks and foreheads of 2102 people in the
International Skin Spectra Archive (<https://doi.org/10.6084/m9.figshare.28228571>). What is not skin:
the 190 training reflectances, 307 flowers, fruits, leaves, barks and stones
(<https://doi.org/10.5281/zenodo.5217752>), and 74 bricks, tiles, roofs and pavings
(<https://doi.org/10.5281/zenodo.4263842>); 51 of them have the colours of skin. The lamps are the CIE's.
ΔE00 from version 1 to version 2: of the middle spectrum and the 95th of 100, on the middle camera and
lamp; of the worst spectrum on the worst camera; and of the middle one from its daylight colour instead
of what is seen in that light.

| Light | | Middle | 95th of 100 | Worst | Middle, from daylight's |
|---|---|---|---|---|---|
| Bulbs, 2200 to 3200 K | Pale skin | 2.3 → 0.8 | 2.7 → 1.5 | 5.8 → 5.2 | 3.7 → 2.6 |
|  | Medium skin | 2.3 → 0.8 | 2.7 → 1.4 | 7.3 → 6.0 | 3.7 → 2.5 |
|  | Deep skin | 1.8 → 0.7 | 2.2 → 1.0 | 7.1 → 5.4 | 2.6 → 1.9 |
|  | Skin-coloured things | 1.2 → 0.9 | 2.4 → 1.9 | 16.4 → 16.4 | 0.9 → 1.3 |
|  | Other things | 1.6 → 1.6 | 4.6 → 4.5 | 19.1 → 19.1 | 1.6 → 1.6 |
| LEDs under 3500 K | Pale skin | 1.7 → 1.4 | 2.2 → 2.0 | 5.9 → 5.7 | 1.9 → 2.2 |
|  | Medium skin | 1.7 → 1.2 | 2.2 → 1.8 | 6.1 → 5.3 | 1.5 → 1.9 |
|  | Deep skin | 1.2 → 1.0 | 1.6 → 1.4 | 4.8 → 4.2 | 1.2 → 1.8 |
|  | Skin-coloured things | 1.0 → 1.1 | 2.0 → 2.1 | 5.9 → 5.8 | 1.6 → 1.9 |
|  | Other things | 1.7 → 1.7 | 4.2 → 4.1 | 15.5 → 12.0 | 1.9 → 1.9 |
| Fluorescent, under 3500 K | Pale skin | 1.8 → 1.0 | 2.4 → 1.7 | 5.2 → 4.0 | 2.0 → 3.1 |
|  | Medium skin | 1.7 → 1.0 | 2.3 → 1.5 | 5.3 → 4.6 | 1.9 → 2.7 |
|  | Deep skin | 1.2 → 0.8 | 1.7 → 1.2 | 4.0 → 3.2 | 1.5 → 2.6 |
|  | Skin-coloured things | 1.0 → 1.1 | 1.9 → 1.9 | 6.3 → 5.9 | 1.8 → 2.5 |
|  | Other things | 1.8 → 1.8 | 4.1 → 4.0 | 15.7 → 11.1 | 2.5 → 2.5 |
| Half bulb, half daylight | Pale skin | 1.0 → 0.8 | 1.3 → 1.0 | 3.4 → 3.0 | 1.5 → 1.5 |
|  | Medium skin | 0.9 → 0.7 | 1.2 → 0.9 | 3.2 → 2.7 | 1.5 → 1.4 |
|  | Deep skin | 0.6 → 0.5 | 0.9 → 0.8 | 2.4 → 2.0 | 1.2 → 1.2 |
|  | Skin-coloured things | 0.4 → 0.6 | 1.1 → 1.1 | 3.5 → 3.4 | 0.6 → 0.9 |
|  | Other things | 0.8 → 0.8 | 2.7 → 2.6 | 11.4 → 8.4 | 1.0 → 1.0 |
| Daylight | Pale skin | 1.3 → 1.2 | 1.5 → 1.4 | 4.2 → 4.2 | 1.1 → 1.1 |
|  | Medium skin | 1.2 → 1.1 | 1.5 → 1.3 | 3.9 → 3.9 | 1.0 → 1.0 |
|  | Deep skin | 0.9 → 0.9 | 1.2 → 1.1 | 3.1 → 3.1 | 0.7 → 0.6 |
|  | Skin-coloured things | 0.6 → 0.6 | 1.3 → 1.3 | 3.6 → 3.6 | 0.4 → 0.5 |
|  | Other things | 0.9 → 0.9 | 2.4 → 2.4 | 8.8 → 7.5 | 0.8 → 0.8 |

The test fails if skin gets worse by more than 0.1 anywhere, or other things by more than 0.05 (0.3 if they
have the colours of skin). The largest loss of skin is deep skin's in cool white fluorescent light, 0.99
to 1.05.

    python tools/spectra/convert.py <sources> <folder>
    FCS_RAW_SPECTRA=<folder> cargo nextest run --release skin_comes_out --no-capture

**What is not known.**

- Whether portraits look better: see above. Spectra leave out make-up, shine and light from the walls.
- Cloth, leather and cut wood. No open spectra of them were found, and in photos they change slightly
  where they have the colours of skin.
- Printed skin is not skin. A chart's dark skin patch goes further from its published colour in tungsten
  light, by about 0.9, and its light skin patch comes about 1 closer.
- Under fluorescent lamps and LEDs skin gets closer to how it looks there, but further from how it looks
  in daylight.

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
