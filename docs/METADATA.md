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
the lens number for Sigma and Minolta. For other makers, and for data not listed here, the tags are in
`tags` as they are.

### What the models' table says

[METADATA_MODELS.md](METADATA_MODELS.md) lists what each model's sample files gave. `Firmware` is what
the files state. `Modes` are how the camera wrote them, as [raw.pixls.us](https://raw.pixls.us) names the samples,
and which of them open only as their preview, or not. `Samples` is what the picture is made from: a colour
mosaic, a monochrome sensor, linear colours, or a finished picture. `Colours` is where an editor
takes them from with `Rendering::Calibrated`: a profile or matrix in the file, one measured for the model, the
maker's typical camera, or what the preview shows. `Lens corrected` is whether the file has a correction that the
editor applies. The others are these:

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

- the shutter count of other Canon bodies, which is not where it is published to be, or not published:
  the number that ExifTool names for the R6 Mark III is of images, not of the shutter;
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

1,729 sample files of 989 camera models, read by this crate and by ExifTool 13.71:

| Field | The same | Another of its values | Different | Only here | Only ExifTool |
|---|---|---|---|---|---|
| Model | 1,659 | 0 | 0 | 8 | 0 |
| ISO | 1,640 | 0 | 0 | 0 | 2 |
| Shutter speed | 1,625 | 0 | 10 | 5 | 1 |
| Aperture | 1,584 | 0 | 7 | 7 | 6 |
| Focal length | 1,596 | 0 | 0 | 0 | 1 |
| Focal length, 35 mm | 1,099 | 0 | 0 | 0 | 4 |
| Exposure compensation | 1,530 | 0 | 0 | 0 | 21 |
| Time taken | 1,633 | 1 | 3 | 17 | 2 |
| Its fraction of a second | 763 | 0 | 0 | 42 | 0 |
| Its offset from UTC | 406 | 0 | 0 | 1 | 0 |
| Orientation | 1,577 | 1 | 6 | 145 | 0 |
| Lens name | 559 | 0 | 0 | 180 | 0 |
| Shutter count | 498 | 0 | 1 | 2 | 2 |
| Mechanical shutter count | 63 | 0 | 0 | 4 | 0 |
| Exposure programme | 1,476 | 0 | 0 | 0 | 2 |
| Metering | 1,498 | 0 | 0 | 0 | 19 |
| Flash | 1,491 | 0 | 0 | 0 | 1 |
| Artist | 319 | 0 | 0 | 0 | 0 |
| Copyright | 241 | 0 | 1 | 0 | 0 |
| Body's serial number | 430 | 0 | 0 | 24 | 338 |
| Lens's serial number | 229 | 0 | 0 | 3 | 252 |
| Latitude | 56 | 3 | 0 | 3 | 1 |
| Longitude | 35 | 24 | 0 | 3 | 1 |

ExifTool lists every tag of a name. The first is taken here, EXIF's own directory before others, and a file
where another agrees is counted beside it: those of the places are the sign, which EXIF has in a tag of its
own. Zeros, dashes, places past the poles and clocks that were never set are not counted as values: they are
`None` here, never 0.

What differs was looked at, file by file:

- All 17 exposures are Canon's CRWs. ExifTool gives the measured values, this crate those that were set.
- The six orientations are five files that state 9, which there is not, and are taken as upright; and
  a Phase One H 25, whose own field says that the back was turned where its EXIF does not.
- The three times are two that a camera wrote with spaces or without zeros, and a Pentax K-1 Mark II's DNG
  whose maker note is from three seconds later than its EXIF, and so its shutter count.
- Exposure compensation and metering are missing here where only the maker note has them: Canon's CRWs,
  and Sigma's SD9 and SD10, which have letters for them. Leaf's file states a zero.
- Serial numbers are EXIF's own here, as programs show them. Those that are only in a maker note are left there:
  a redacted copy has no maker note, so they go with it.
- The two shutter counts are those of the EOS-1D and 1Ds Mark III, which are said to be wrong on some.

`examples/fields.rs` and `tools/corpus/fields.py` repeat this for any folder, and list each file that differs.
Lens numbers, focus areas and styles were checked on the sample files when they were added, not in this table.

## Which value counts

The same field can be in several places. The first that says anything wins:

1. a sidecar given to `Metadata::add_sidecar`;
2. XMP inside the file;
3. legacy IPTC records;
4. EXIF, Windows's own tags among them.

`sources` keeps what each place says and `conflicts` lists the fields on which they disagree. Text
that IPTC had to cut short is not a conflict; the whole text is used.

Photoshop keeps a digest of the legacy records beside them, by which a program can tell whether another
one has changed them since. `Metadata::iptc_digest` says whether it still fits, or `None` where there is none.
It does not change which value counts. Whenever this crate writes the records, it writes the digest too.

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
| Releases, artworks, owners, licensors, data mining | IPTC Extension and PLUS | `Artwork`, `Owner` and `Licensor` are the records' fields; a file can hold several |
| Edit settings | `Develop` in this crate's namespace | Only this crate. Adobe's `crs:` settings and darktable's history are kept but not applied, as each program renders in its own way |

Edit settings are stored by `Xmp::set_recipe` as versioned JSON. Settings of a later version are
kept, and `Xmp::recipe` gives an error for them rather than a guess.

## Changing a copy of a file

`metadata::updated` gives a changed copy of a JPEG, TIFF, DNG, PNG or JPEG XL file's bytes; what is done
with them is up to the caller. The picture's bytes stay as they are, and in a TIFF or DNG they and the maker
note stay where they are, so offsets inside the maker note still work. Where a changed field is also
in EXIF, IPTC or Windows's tags, those are changed with it.

| | Read | Sidecar | Changed copy | Redacted copy | Written by an export |
|---|---|---|---|---|---|
| JPEG | EXIF, XMP, IPTC, ICC | yes | yes | yes | EXIF, XMP, ICC |
| TIFF | EXIF, XMP, IPTC, ICC | yes | yes | yes | EXIF, XMP, ICC |
| DNG | EXIF, XMP, IPTC, maker note, private data | yes | yes | yes | EXIF, XMP |
| PNG | EXIF, XMP, ICC | yes | yes | yes | EXIF, XMP, ICC or cICP |
| JPEG XL | EXIF, XMP | yes | yes, but where they are compressed | yes | EXIF, XMP |
| Other raw formats | EXIF, XMP, maker note | yes | no: a sidecar | no | |

It gives an error, and no copy, when that cannot be done safely: for other raw formats, for XMP that does
not read, for a file with values outside itself, and for other layouts it cannot follow. Use a sidecar
for those. `metadata::capabilities` says beforehand which of the two a file needs, and why; and whether what
an edit would start from is the sensor's or a finished picture, as a Nikon High Efficiency file's is.

A JPEG XL file without a container is put in one, as only that has room for metadata. The data by which
some can be turned back into the very JPEG they were made from is taken out, since it would bring back the old
metadata. A PNG's metadata in ImageMagick's own text form (`Raw profile type`) is neither read nor changed,
and a redacted copy has no text but its XMP.

XMP too long for one JPEG segment goes on in others, as the XMP specification's part 3 has it: the
longest properties move there, under the MD5 digest of what they are written as. Segments already
there stay as they are when nothing in them is changed; otherwise they are all written again and the
old ones go. If the old ones do not read whole, a change that needs them written again is refused.

XMP is written again from what it says. The prefix of a namespace this crate does not know can come
out as another, which XML allows, and `rdf:about` as empty. Data that a phone keeps after the end of a
TIFF or DNG stays there, but is no longer the last thing in the file, so Samsung's is not found again.

### The time, the place and the credentials

`Update` changes what is not a text, together with the XMP or by itself:

- `time` shifts, sets or clears when the photo was taken. A shift moves when it was taken and digitized
  by the same seconds, over the ends of days, months and years, and keeps fractions of a second. XMP and IPTC
  move with EXIF where they said the same; where they said something else, or a day alone, they keep it. The maker
  note's own time and those of pictures inside the file stay.
- `offset` states the offset from UTC in minutes. By itself it does not move the clock.
- `gps` sets or clears the whole place: position, height, direction and UTC time.
- `credentials` says what becomes of Content Credentials (C2PA).

`xmp:MetadataDate` is the caller's to set, because the crate does not ask for the time.

**Content Credentials** sign the bytes of a file, so any change to it makes them wrong. A file with some
is refused unless the caller says what is to happen: `Remove` takes them out; `Keep` leaves them in, and a
validator then says that the file was changed since it was signed, which is true. Redaction always takes
them out, as they can hold a thumbnail and a name. `metadata::credentials` finds them in JPEG, PNG, TIFF, DNG,
JPEG XL and CR3 files and gives their bytes; it does not check who signed. An export never takes them along. Credentials
that are only named by a link in the XMP are not looked for. c2pa-python 0.39.2 judged signed files of
four formats so: kept, their data's hash does not match; removed, there are none.

`Xmp::history` reads the steps that programs wrote in `xmpMM:History`, and `Xmp::add_history` adds one. Nothing
adds one by itself.

### Face and other regions

`Regions` are the rectangles that programs draw around faces, pets, bar codes and the focus, with names. They are read
from the Metadata Working Group's schema and from Microsoft's, and written in the first, and in the second too
where the file has it. What else a program said of a region is kept.

Areas are parts of the *stored* picture, before EXIF's orientation turns it, as the Working Group's guidance 2.0
has it (section 5.9). `upright` and `stored` turn them there and back. Some programs write them for the upright
picture; the size they wrote beside them tells, and `fit` compares it with the picture's.

An edit moves them: `Editor::regions` takes a photo's regions through its lens correction, straightening and crop to
where they are in the picture it renders. A region cut by the crop keeps the part inside, and one that is outside
is left out. An export has only the regions it is given, and none with `Redact` or a `Keep` below all. A DNG keeps
the photo's own, as it is not cropped.

digiKam 9.0 was given two of them in eight JPEGs, one for each orientation, a PNG and a TIFF. It had both names and
rectangles to the pixel, and what it wrote into the same pictures without any was read back the same. It has faces
only, so it saves a pet as one.

### Taking out the location and identifiers

`Redact` names what to leave out:

- `location`: GPS, and every XMP and IPTC field for a place.
- `identifiers`: serial numbers, the owner's name, unique IDs and the original file's name.

With either, all maker notes, private data, JPEG comments, unknown XMP namespaces and unused
parts of the file go as well, and so does the metadata of the previews inside it. The copy is then searched
for the serial numbers and the owner's name that were read, and refused if one is still there. If the raw picture
would change, the copy is refused too.

Checked on 1,563 files: every DNG, TIFF and JPEG of the sample files, and the largest JPEG inside each
other one (`tests/corpus.rs`). Each was given a caption in two languages and 70,000 characters of XMP,
with and without redaction. 1,561 were changed and 1,560 redacted. A small PNG and a small JPEG XL were
made of each with its metadata: all of those were changed, and 1,562 of each redacted. Every copy kept its
samples, orientation, shot and profile; the changed ones their maker notes; and no redacted one had a
place, a serial number or a maker note that this crate can read. What was refused: two files of another raw
format, twice each, and one photo, in all three formats, because a serial number was in a part that is not
known. In copies of 139 of the first, ExifTool 13.71 read the same fields and ffmpeg the same pixels. Then
ExifTool wrote marked places and serial numbers into 32 fields of EXIF, GPS, IPTC, XMP and comments of 12
files, and no redacted copy had one left anywhere in its bytes.

Twelve pictures that Pillow, imagecodecs, tifffile and ExifTool made, PNG and JPEG XL among them, were changed
and redacted as well. ExifTool read each changed time, offset, place, region, release and digest as it was set, and
none of the places was left in a redacted copy; the three libraries read the same pixels from all 24.

It does not look at keywords, captions, titles or names of people, and it cannot see what the picture
itself shows. The artist and the copyright notice stay. Face regions go, names and all, with either of the
two: they say who is in the picture, and where.
