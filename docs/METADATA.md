# Metadata: what is read, which value counts, and what is written

`fcs_raw::metadata::read` (or `read_from`, for a file on disk) gives a `Metadata`: typed fields,
the camera's own data in `camera`, what people wrote in `editorial`, and every tag of the file in
`tags`, known or not, with its exact type and values.

```rust
let info = fcs_raw::metadata::read(&bytes)?;
println!("{:?} {:?}", info.focal_length, info.taken);
println!("{:?}", info.editorial.text(fcs_raw::metadata::Field::Caption));
```

A field is `None` when the file does not say. A zero is never used for "unknown", and what a
camera writes for "not known" (65535, dashes, a date of zeros) is `None` too.

## The camera's own data

Maker notes are read for Canon, Fujifilm, Nikon, Olympus/OM System, Panasonic, Pentax and Sony, and
the lens number for Sigma and Minolta. [METADATA_MODELS.md](METADATA_MODELS.md) lists what each
model's sample files gave, with their firmware. For other makers, and for data not listed here, the
tags are in `tags` as they are.

| Column | Field | Notes |
|---|---|---|
| Shutter count | `shutter_count`, `mechanical_count` | Nikon, Pentax, Fujifilm (15 bits: it starts again after 32,767); Canon's R3, R5, R6, R6 Mark II, R7, R8, R10, R50, R100, RP, G5 X Mark II and first 1D bodies; most of Sony's DSLR, SLT, NEX and Alpha bodies |
| Lens number | `lens_id` | The numbers as the camera writes them. `LensId::names` gives the names that cameras wrote beside the same numbers in the sample files, and for 39 more the one that ExifTool lists; several names mean that the number does not tell the lenses apart |
| Focus mode | `focus.mode` | |
| Focus areas | `focus.areas` | Middle and size, as parts of the picture's width and height from its top left, before it is turned upright |
| Focus point | `focus.point` | The maker's number for the point, where its place is not known |
| Style | `style` | Picture Style, Picture Control, film simulation, Creative Look or Style, Photo Style, Picture Mode, Custom Image |
| Tone | `tone` | Active D-Lighting, D-Range Optimizer, Highlight Tone Priority, Auto Lighting Optimizer, dynamic range, i.Dynamic, gradation and highlight correction |
| Lens correction | `correction` | Sony, Fujifilm, Olympus, Panasonic and Nikon Z; see below |

Not read:

- the shutter count of other Canon bodies, which is not where it is published to be, or not published;
  of Sony's DSLR-A100, A200, A300, A350, A700 and A900 and its compact cameras, which have something
  else there; and of the 1D and 1Ds Mark III, where it is said to be wrong on some;
- the firmware of Nikon cameras, which is only in an encrypted part whose layout changes with it;
- where the focus points are on Nikon DSLRs, but for those in live view, and on Pentax bodies: only the
  point's number. The files do not say, and no published source gives their places;
- the lens corrections of Canon cameras, whose layout nobody has published;
- the vignetting of Nikon Z, Panasonic and Olympus cameras, and the lateral colour of the first two.

### Lens corrections

`Correction` holds pairs of a radius and a factor. The radius is 0 in the middle of the picture and
1 at its corner. `distortion` says how much farther out, or in, the lens put what belongs at that
radius; `red` and `blue` say the same of their colour against green; `vignetting` is the light that
reached that radius, 1 for all of it. Sony's vignetting is left out when the camera's shading
compensation was on, as its raw samples have been brightened already.

| Maker | Distortion | Lateral colour | Vignetting |
|---|---|---|---|
| Sony, Fujifilm | Tables | Tables | Tables |
| Olympus, OM System | Polynomial | Polynomial | Not read |
| Panasonic, Leica's of its make | Polynomial, where the camera's correction was on | Not read | Not read |
| Nikon Z | Polynomial, where the whole sensor was used | Not read | Not read |

No maker says what its numbers mean. The polynomials were found by trying forms against how far the
cameras' own JPEGs had moved the raw image's detail, which [COLOR.md](COLOR.md#lenses) has the result
of. With `r` from 0 in the middle to 1 in the corner, `distortion` is

- Olympus: `s * (1 + a r^2 + b r^4 + c r^6)`, and each side's colour `1 + a + b r^2 + c r^4`;
- Nikon: `(1 - s) * (1 + a r + b r^2 + c r^3)`;
- Panasonic: the other way about, `r = q * (1 + a q^2 + b q^4 + c q^6)` for the lens's radius `q`, and
  1 at the corner of the whole sensor even in a file cut to a square.

Nikon's block has more numbers that look to be of vignetting and lateral colour. Of the readings tried
none matched the JPEGs' corners, and several matched their fringes equally, so they are left alone.

`fcs_raw::edit::Editor` applies these unless the caller sets another lens profile, and applies only
one: a DNG's own opcodes come first, then the caller's profile, then the camera's.

### Noise

A DNG's `NoiseProfile` is read into `Raw::noise`: for each colour, `[s, o]`, where the variance of a
sample `x` between black (0) and white (1) is `s * x + o`. No camera maker's file is known to
state its noise in a way that could be checked, so for other files the editor measures it in the
picture's even parts, and falls back to an estimate from the ISO.

## Compared with ExifTool

1,723 sample files of 988 camera models, read by this crate and by ExifTool 13.71:

| Field | The same | Different | Only here | Only ExifTool |
|---|---|---|---|---|
| Model | 1,657 | 1 | 6 | 0 |
| ISO | 1,563 | 76 | 0 | 2 |
| Shutter speed | 1,617 | 17 | 4 | 1 |
| Aperture | 1,580 | 11 | 7 | 1 |
| Focal length | 1,596 | 0 | 0 | 1 |
| Time taken | 1,632 | 4 | 15 | 0 |
| Orientation | 1,576 | 6 | 141 | 0 |
| Lens name | 559 | 0 | 180 | 0 |
| Shutter count | 415 | 0 | 86 | 2 |
| Mechanical shutter count | 67 | 0 | 0 | 0 |

Zeros, dashes and clocks that were never set are not counted as values: they are `None` here, never 0.
Nearly all the differences are two tags of one file that disagree. ExifTool gives Pentax's ISO as the
maker note's code number, which is 61 of the 76, and takes the exposure of Canon's CRWs from measured
values where this crate takes the ones set. The two shutter counts missing here are of the EOS-1D and
1Ds Mark III; Fujifilm's 86 are images, which ExifTool lists by another name. All lens numbers, focus
areas and styles were checked on the sample files when they were added, not in this table.

## Which value counts

The same field can be in several places. The first that says anything wins:

1. a sidecar given to `Metadata::add_sidecar`;
2. XMP inside the file;
3. legacy IPTC records;
4. EXIF, Windows's own tags among them.

`sources` keeps what each place says and `conflicts` lists the fields on which they disagree. Text
that IPTC had to cut short is not a conflict; the whole text is used. IPTC's digest, which some
programs use to see whether the legacy records were changed later, is not checked.

## Sidecars

`Sidecar::find` gives the sidecar's path: `photo.xmp` as Adobe names it, or `photo.nef.xmp` as
darktable and digiKam do, whichever exists. Everything in the file that this crate does not know is
kept as it was: other programs' namespaces, the order of arrays, and all languages of a text.

Saving writes a new file beside the old one, then renames it into place, so an interrupted write
leaves the old file whole. If another program has changed or removed the sidecar since it was
opened, saving gives `Error::Changed` and writes nothing. RAW files are never written.

| Field | XMP property | Other programs |
|---|---|---|
| `Rating` | `xmp:Rating` | All |
| `Pick` | `xmpDM:pick`, `digiKam:PickLabel`, `xmp:Rating` of -1 | Lightroom does not write its flags to XMP. Bridge writes a reject as a rating of -1. digiKam's "pending" is not a pick |
| `Label` | `xmp:Label` | The colour's name in the program's language, so a label can be unknown to another program |
| `Keywords` | `dc:subject` | All |
| `Hierarchies` | `lr:hierarchicalSubject` | Lightroom, darktable and digiKam, with a bar between levels. digiKam's own `TagsList` is read when there is no other, and removed when the hierarchies are changed |
| `Caption`, `Title`, `Rights` | `dc:description`, `dc:title`, `dc:rights` | All, by language |
| Places, credit, people, events | IPTC Core and Extension | `Field` names each property |
| Edit settings | `Develop` in this crate's namespace | Only this crate. Adobe's `crs:` settings and darktable's history are kept but not applied, as each program renders in its own way |

Edit settings are stored by `Xmp::set_recipe` as versioned JSON. Settings of a later version are
kept, and `Xmp::recipe` gives an error for them rather than a guess.

`xmp:MetadataDate` is not updated, because the crate does not ask for the time.

## Changing a copy of a file

`metadata::updated` gives a changed copy of a JPEG, TIFF or DNG file's bytes; what is done with
them is up to the caller. The picture's bytes stay as they are, and in a TIFF or DNG they and the maker
note stay where they are, so offsets inside the maker note still work. Where a changed field is also
in EXIF, IPTC or Windows's tags, those are changed with it.

It gives an error, and no copy, when that cannot be done safely: for other raw formats, for XMP that does
not read, for a file with values outside itself, and for other layouts it cannot follow. Use a sidecar
for those.

XMP too long for one JPEG segment goes on in others, as the XMP specification's part 3 has it: the
longest properties move there, under the MD5 digest of what they are written as. Segments already
there stay as they are when nothing in them is changed; otherwise they are all written again and the
old ones go. If the old ones do not read whole, a change that needs them written again is refused.

XMP is written again from what it says. The prefix of a namespace this crate does not know can come
out as another, which XML allows, and `rdf:about` as empty. Data that a phone keeps after the end of a
TIFF or DNG stays there, but is no longer the last thing in the file, so Samsung's is not found again.

### Taking out the location and identifiers

`Redact` names what to leave out:

- `location`: GPS, and every XMP and IPTC field for a place.
- `identifiers`: serial numbers, the owner's name, unique IDs and the original file's name.

With either, all maker notes, private data, JPEG comments, unknown XMP namespaces and unused
parts of the file go as well, and so does the metadata of the previews inside it. The copy is then searched
for the serial numbers and the owner's name that were read, and refused if one is still there. If the raw picture
would change, the copy is refused too.

Checked on 1,564 files: every DNG, TIFF and JPEG of the sample files, and the largest JPEG inside each
other one (`tests/corpus.rs`). Each was given a caption in two languages and 70,000 characters of XMP,
with and without redaction. 1,560 were changed and 1,559 redacted. All of those kept their samples,
orientation, shot and profile; the changed ones their maker notes; and no redacted one had a place, a
serial number or a maker note that this crate can read. Four were refused as another raw format, and one
because a serial number was in a part that is not known. In copies of 139 of them, ExifTool 13.71 read the
same fields and ffmpeg the same pixels. Then ExifTool wrote marked places and serial numbers into 32
fields of EXIF, GPS, IPTC, XMP and comments of 12 files, and no redacted copy had one left anywhere in
its bytes.

It does not look at keywords, captions, titles or names of people, and it cannot see what the picture
itself shows. The artist and the copyright notice stay.
