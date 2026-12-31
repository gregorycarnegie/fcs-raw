use super::*;
use crate::codecs::inflate;
use crate::metadata::{self, Editorial, Field, FieldValue, Xmp, xmp::ns};
use crate::{RgbF32, jpeg_file, tiff::Tiff};
use googletest::prelude::*;
use rstest::rstest;

const JPEG: Codec = Codec::Jpeg { quality: 95 };
const TIFF: Codec = Codec::Tiff { compress: true };

/// A smooth picture with some noise, its corners unlike each other.
fn sixteen(width: usize, height: usize) -> Rgb16 {
    let mut seed = 1u32;
    let pixel = |i: usize| {
        let (x, y) = (i % width * 60000 / width, i / width * 60000 / height);
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let noise = (seed >> 22) as usize;
        [x + noise, y + noise, (x + y) / 2 + noise].map(|v| v as u16)
    };
    Rgb16 {
        width,
        height,
        pixels: (0..width * height).flat_map(pixel).collect(),
    }
}

fn eight(width: usize, height: usize) -> Rgb8 {
    let of = sixteen(width, height);
    Rgb8 {
        width,
        height,
        pixels: of.pixels.iter().map(|v| (v >> 8) as u8).collect(),
    }
}

/// The chunks of a PNG, each checked against its sum by a slower way to get it.
fn chunks(png: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut rest = &png[8..];
    let mut out = Vec::new();
    while let Some((len, more)) = rest.split_first_chunk::<4>() {
        let len = u32::from_be_bytes(*len) as usize;
        let (body, more) = more.split_at(len + 4);
        let mut crc = u32::MAX;
        for b in body {
            crc ^= u32::from(*b);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xEDB8_8320 * (crc & 1));
            }
        }
        let (sum, more) = more.split_first_chunk::<4>().unwrap();
        assert_eq!(u32::from_be_bytes(*sum), !crc);
        let name = String::from_utf8(body[..4].to_vec()).unwrap();
        out.push((name, body[4..].to_vec()));
        rest = more;
    }
    out
}

/// The samples of a PNG as bytes, by the standard's own words.
fn read_png(png: &[u8], row: usize, step: usize) -> Vec<u8> {
    let all: Vec<u8> = (chunks(png).into_iter())
        .filter(|c| c.0 == "IDAT")
        .flat_map(|c| c.1)
        .collect();
    let lines = inflate::zlib(&all, 1 << 30).unwrap();
    let mut out: Vec<u8> = Vec::new();
    for (y, line) in lines.chunks_exact(row + 1).enumerate() {
        for x in 0..row {
            let at = y * row + x;
            let left = if x >= step { out[at - step] } else { 0 };
            let up = if y > 0 { out[at - row] } else { 0 };
            let corner = if x >= step && y > 0 {
                out[at - row - step]
            } else {
                0
            };
            let guess = match line[0] {
                0 => 0,
                1 => left,
                2 => up,
                3 => ((u16::from(left) + u16::from(up)) / 2) as u8,
                4 => paeth(left, up, corner),
                other => panic!("filter {other}"),
            };
            out.push(line[1 + x].wrapping_add(guess));
        }
    }
    // The stream's own sum, over all of its runs.
    let mut sums = (1u64, 0u64);
    for b in &lines {
        sums.0 = (sums.0 + u64::from(*b)) % 65521;
        sums.1 = (sums.1 + sums.0) % 65521;
    }
    let stated = u32::from_be_bytes(*all.last_chunk().unwrap());
    assert_eq!(u64::from(stated), sums.1 << 16 | sums.0);
    out
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = i32::from(a) + i32::from(b) - i32::from(c);
    let all = [a, b, c];
    let near = all.iter().min_by_key(|&&v| (p - i32::from(v)).abs());
    *near.unwrap()
}

/// The samples of a TIFF this crate wrote, as little-endian bytes.
fn read_tiff(bytes: &[u8]) -> Vec<u8> {
    let tiff = Tiff::new(bytes).unwrap();
    let ifd = tiff.ifd(tiff.first_ifd).unwrap();
    let all = |tag| -> Vec<usize> {
        let values = tiff.need(&ifd, tag).unwrap();
        values.into_iter().map(|v| v as usize).collect()
    };
    let (width, bits, channels) = (all(256)[0], all(258), all(277)[0]);
    let mut out = Vec::new();
    for (at, len) in all(273).into_iter().zip(all(279)) {
        let strip = &bytes[at..at + len];
        if all(259) == [1] {
            out.extend_from_slice(strip);
            continue;
        }
        let strip = inflate::zlib(strip, 1 << 30).unwrap();
        for row in strip.chunks(width * channels * bits[0] / 8) {
            let start = out.len();
            for (i, v) in row.iter().enumerate() {
                if bits[0] == 8 {
                    let last = if i >= channels {
                        out[start + i - channels]
                    } else {
                        0
                    };
                    out.push(v.wrapping_add(last));
                } else if i % 2 == 1 {
                    let less = u16::from_le_bytes([row[i - 1], *v]);
                    let at = start + i - 1;
                    let last = match i > channels * 2 {
                        true => {
                            u16::from_le_bytes([out[at - channels * 2], out[at - channels * 2 + 1]])
                        }
                        false => 0,
                    };
                    out.extend(less.wrapping_add(last).to_le_bytes());
                }
            }
        }
    }
    out
}

fn read_jxl(bytes: &[u8]) -> (jxl_oxide::JxlImage, Vec<f32>) {
    let image = jxl_oxide::JxlImage::builder().read(bytes).unwrap();
    let samples = image.render_frame(0).unwrap().image_all_channels();
    let samples = samples.buf().to_vec();
    (image, samples)
}

/// Sizes about a run's and a group's, and a single row.
#[rstest]
fn lossless_files_give_back_every_sample(
    #[values((3, 2), (300, 257), (700, 900), (1500, 1))] (w, h): (usize, usize),
) {
    let (fine, coarse) = (sixteen(w, h), eight(w, h));
    let fine_file = |codec| {
        let picture = Picture::rgb16(&fine, ColorSpace::Srgb);
        Export::new(codec).encode(&picture).unwrap()
    };
    let coarse_file = |codec| {
        let picture = Picture::rgb8(&coarse, ColorSpace::Srgb);
        Export::new(codec).encode(&picture).unwrap()
    };
    let big: Vec<u8> = fine.pixels.iter().flat_map(|v| v.to_be_bytes()).collect();
    let little: Vec<u8> = fine.pixels.iter().flat_map(|v| v.to_le_bytes()).collect();
    assert!(read_png(&fine_file(Codec::Png), w * 6, 6) == big);
    assert!(read_png(&coarse_file(Codec::Png), w * 3, 3) == coarse.pixels);
    for compress in [false, true] {
        let codec = Codec::Tiff { compress };
        assert!(read_tiff(&fine_file(codec)) == little);
        assert!(read_tiff(&coarse_file(codec)) == coarse.pixels);
    }
    if h > 1 {
        let (_, samples) = read_jxl(&fine_file(Codec::JpegXl));
        let whole = samples.iter().map(|v| (v * 65535.0).round() as u16);
        assert!(whole.eq(fine.pixels.iter().copied()));
        let (_, samples) = read_jxl(&coarse_file(Codec::JpegXl));
        let whole = samples.iter().map(|v| (v * 255.0).round() as u8);
        assert!(whole.eq(coarse.pixels.iter().copied()));
    }
}

#[googletest::test]
fn a_jpeg_is_near_what_it_was_made_of() {
    let image = eight(300, 200);
    let picture = Picture::rgb8(&image, ColorSpace::DisplayP3);
    let file = Export::new(JPEG).encode(&picture).unwrap();
    let mut decoder = zune_jpeg::JpegDecoder::new(std::io::Cursor::new(&file));
    let back = decoder.decode().unwrap();
    let off = |(a, b): (&u8, &u8)| f64::from(a.abs_diff(*b));
    let mean = back.iter().zip(&image.pixels).map(off).sum::<f64>() / back.len() as f64;
    expect_that!(back.len(), eq(image.pixels.len()));
    expect_that!(mean, lt(2.0));
    let profile = IccProfile::of(ColorSpace::DisplayP3);
    expect_eq!(jpeg_file::icc(&file).unwrap(), profile.bytes());
}

/// A photo taken sideways, with things in its metadata that are not so of a new picture.
fn photo() -> Metadata {
    let mut photo = Metadata::default();
    photo.shot.make = Some("Acme".into());
    photo.shot.model = Some("One".into());
    photo.shot.shutter = Some(1.0 / 250.0);
    photo.shot.aperture = Some(5.6);
    photo.shot.iso = Some(400);
    photo.shot.taken = Some("2026-05-04T03:02:01".into());
    photo.body_serial = Some("SN-1234567".into());
    let mut said = Editorial::default();
    said.set(Field::Rating, 4);
    said.set(Field::Creators, vec!["Ann".to_owned(), "Bo".to_owned()]);
    said.set(Field::Rights, "© Ann");
    said.set(Field::Keywords, vec!["sea".to_owned()]);
    said.set(Field::City, "Oslo");
    said.set(Field::Position, FieldValue::Point(-33.856_78, 151.215_3));
    photo.editorial = said;
    let mut xmp = Xmp::default();
    for (space, name, text) in [
        (ns::TIFF, "Orientation", "6"),
        (ns::TIFF, "Model", "One"),
        (ns::EXIF, "PixelXDimension", "6000"),
        (ns::CAMERA_RAW, "Exposure2012", "+1.00"),
        ("http://example.com/depth/", "Map", "elsewhere"),
    ] {
        xmp.set(metadata::xmp::Property::text(space, name, text));
    }
    photo.xmp = Some(xmp);
    // Places in the old file.
    for id in [0x8769, 0x8825, 0x927C, 0xA005, 0x0111, 0x014A] {
        photo.tags.push(metadata::Tag {
            directory: "IFD0/Exif".into(),
            namespace: metadata::Namespace::Tiff,
            id,
            name: None,
            kind: 4,
            count: 1,
            value: Value::Long(vec![0xDEAD]),
            offset: 0,
        });
    }
    photo
}

#[gtest]
fn xmp_too_long_for_a_segment_goes_in_a_jpeg_whole() {
    let mut photo = photo();
    let long = "x".repeat(150_000);
    let mut xmp = photo.xmp.take().unwrap();
    xmp.set(metadata::xmp::Property::text(ns::DC, "source", &long));
    photo.xmp = Some(xmp);
    let image = Rgb8 {
        width: 2,
        height: 1,
        pixels: vec![9; 6],
    };
    let export = Export::new(Codec::Jpeg { quality: 80 }).metadata(&photo);
    let file = export.encode(&Picture::rgb8(&image, ColorSpace::Srgb));
    let xmp = about(&file.unwrap()).xmp.unwrap();
    expect_that!(xmp.text(ns::DC, "source"), some(eq(long.as_str())));
}

/// What an encoder of another crate is given is what a file made here has in it.
#[gtest]
fn parts_are_what_a_file_has() {
    let (image, photo) = (sixteen(3, 2), photo());
    let picture = Picture::rgb16(&image, ColorSpace::DisplayP3).orientation(6);
    let export = Export::new(TIFF).metadata(&photo);
    let parts = export.parts(&picture).unwrap();
    expect_eq!((parts.size(), parts.channels()), ((2, 3), 3));
    let Samples::Sixteen(all) = parts.samples() else {
        panic!("not 16 bits");
    };
    // Turned a quarter to the right, the lower left pixel comes first.
    expect_eq!((all.len(), &all[..3]), (18, &image.pixels[9..12]));
    expect_eq!(parts.space(), Some(ColorSpace::DisplayP3));
    let profile = IccProfile::of(ColorSpace::DisplayP3);
    expect_eq!(parts.icc(), Some(profile.bytes()));
    let mut held = metadata::read(parts.exif().unwrap()).unwrap();
    expect_eq!(held.shot.model.as_deref(), Some("One"));
    held.add_sidecar(&Xmp::parse(parts.xmp().unwrap().as_bytes()).unwrap());
    let saved = about(&export.encode(&picture).unwrap());
    expect_eq!(held.editorial, saved.editorial);
    expect_true!(parts.chroma().is_none() && parts.brightness().is_none());
    let bare = Export::new(TIFF).profile(false).chroma(Chroma::Full);
    let parts = bare.parts(&picture).unwrap();
    expect_true!(parts.icc().is_none() && parts.exif().is_none() && parts.xmp().is_none());
    expect_eq!(parts.chroma(), Some(Chroma::Full));
    // The top of PQ is 10,000 cd/m², here of one pixel in two.
    let bright = Rgb16 {
        width: 2,
        height: 1,
        pixels: vec![0, 0, 0, 0, 65535, 0],
    };
    let bright = Picture::rgb16(&bright, ColorSpace::Rec2100Pq);
    let (most, mean) = export.parts(&bright).unwrap().brightness().unwrap();
    expect_that!(most, near(10_000.0, 1.0));
    expect_that!(mean, near(5_000.0, 1.0));
}

/// The EXIF and XMP in a file of any kind, as those of a TIFF.
fn about(file: &[u8]) -> Metadata {
    if file.starts_with(b"\x89PNG") {
        let all = chunks(file);
        let get = |name: &str| all.iter().find(|c| c.0 == name).map(|c| c.1.clone());
        let mut out = metadata::read(&get("eXIf").unwrap()).unwrap();
        let text = get("iTXt").unwrap();
        out.add_sidecar(&Xmp::parse(&text[22..]).unwrap());
        out
    } else if file.starts_with(b"\0\0\0\x0CJXL") {
        let mut at = 32;
        let mut out = None;
        while at < file.len() {
            let len = u64::from_be_bytes(*file[at + 8..].first_chunk().unwrap()) as usize;
            let body = &file[at + 16..at + len];
            match &file[at + 4..at + 8] {
                b"Exif" => out = Some(metadata::read(&body[4..]).unwrap()),
                b"xml " => {
                    let sidecar = Xmp::parse(body).unwrap();
                    out.as_mut().unwrap().add_sidecar(&sidecar);
                }
                _ => {}
            }
            at += len;
        }
        out.unwrap()
    } else {
        metadata::read(file).unwrap()
    }
}

#[rstest]
#[case(JPEG)]
#[case(Codec::Png)]
#[case(TIFF)]
#[case(Codec::JpegXl)]
#[googletest::test]
fn a_file_says_what_is_so_of_the_new_picture(#[case] codec: Codec) {
    let photo = photo();
    let image = eight(40, 30);
    // Sideways: the file is 30 wide and 40 high, and says it is upright.
    let picture = Picture::rgb8(&image, ColorSpace::AdobeRgb).orientation(6);
    let file = Export::new(codec).metadata(&photo).encode(&picture);
    let file = file.unwrap();
    let all = about(&file);
    let number = |id: u32| {
        let tag = all.tags.iter().find(|t| t.id == id);
        tag.and_then(|t| t.numbers()).map(|n| n[0])
    };
    expect_eq!(number(274), Some(1.0));
    expect_eq!(number(0xA002), Some(30.0));
    expect_eq!(number(0xA003), Some(40.0));
    expect_eq!(number(0xA001), Some(65535.0));
    expect_eq!(all.shot.model.as_deref(), Some("One"));
    expect_eq!(all.shot.shutter, Some(1.0 / 250.0));
    expect_eq!(all.shot.aperture, Some(5.6));
    expect_eq!(all.shot.iso, Some(400));
    expect_eq!(all.shot.taken.as_deref(), Some("2026-05-04T03:02:01"));
    expect_eq!(all.body_serial.as_deref(), Some("SN-1234567"));
    expect_eq!(all.editorial.number(Field::Rating), Some(4));
    expect_eq!(all.editorial.list(Field::Creators), vec!["Ann", "Bo"]);
    expect_eq!(all.copyright.as_deref(), Some("© Ann"));
    expect_eq!(all.editorial.text(Field::City), Some("Oslo"));
    let old = |t: &metadata::Tag| t.value == Value::Long(vec![0xDEAD]);
    expect_eq!(all.tags.iter().find(|t| old(t)), None);
    let gps = all.gps.unwrap();
    expect_that!(gps.latitude, some(near(-33.856_78, 1e-7)));
    expect_that!(gps.longitude, some(near(151.215_3, 1e-7)));
    let holds = |text: &str| file.windows(text.len()).any(|w| w == text.as_bytes());
    for gone in [
        "PixelXDimension",
        "Exposure2012",
        "example.com",
        "tiff:Orientation",
    ] {
        expect_false!(holds(gone), "{gone}");
    }
    if codec == JPEG {
        // The thumbnail is the new picture's too: upright.
        let small = metadata_thumbnail(&file);
        expect_eq!(jpeg_file::size(&small), Some((30, 40)));
    }
}

fn metadata_thumbnail(file: &[u8]) -> Vec<u8> {
    let tiff = Tiff::of_jpeg(file).unwrap();
    let second = tiff.next_ifd(tiff.first_ifd).unwrap();
    let ifd = tiff.ifd(second).unwrap();
    let get = |tag| tiff.uint(&ifd, tag).unwrap() as usize;
    let exif = jpeg_file::named(file, jpeg_file::APP1, jpeg_file::EXIF)[0];
    exif[get(0x201)..][..get(0x202)].to_vec()
}

#[googletest::test]
fn only_what_is_asked_for_is_kept() {
    let photo = photo();
    let image = eight(40, 30);
    let picture = Picture::rgb8(&image, ColorSpace::Srgb);
    let export = Export::new(JPEG).metadata(&photo);
    let holds = |file: &[u8], text: &str| file.windows(text.len()).any(|w| w == text.as_bytes());

    let rights = export.clone().keep(Keep::Rights).encode(&picture).unwrap();
    let said = about(&rights);
    expect_eq!(said.editorial.list(Field::Creators), vec!["Ann", "Bo"]);
    expect_eq!(said.copyright.as_deref(), Some("© Ann"));
    for gone in ["SN-1234567", "Oslo", "Acme", "sea"] {
        expect_false!(holds(&rights, gone), "{gone}");
    }
    expect_eq!(said.gps, None);

    let clean = export.clone().redact(Redact::ALL).encode(&picture).unwrap();
    let said = about(&clean);
    expect_eq!(said.shot.model.as_deref(), Some("One"));
    expect_eq!(said.gps, None);
    for gone in ["SN-1234567", "Oslo"] {
        expect_false!(holds(&clean, gone), "{gone}");
    }

    let mut dark = photo.clone();
    dark.shot.iso = Some(204_800);
    let file = Export::new(JPEG).metadata(&dark).encode(&picture).unwrap();
    expect_eq!(about(&file).shot.iso, Some(204_800));

    let bare = export
        .keep(Keep::Nothing)
        .profile(false)
        .encode(&picture)
        .unwrap();
    expect_eq!(jpeg_file::named(&bare, jpeg_file::APP1, b"").len(), 0);
    expect_eq!(jpeg_file::icc(&bare), None);

    let bare = Export::new(Codec::Tiff { compress: false }).encode(&picture);
    let bare = bare.unwrap();
    let tiff = Tiff::new(&bare).unwrap();
    let ifd = tiff.ifd(tiff.first_ifd).unwrap();
    expect_eq!(tiff.need(&ifd, 0x0128).unwrap(), [2.0], "resolution");
}

/// The names JPEG XL has for colours mean what this crate's do: `jxl-oxide` makes the same sRGB
/// of the file as this crate does of the samples.
#[rstest]
#[case(ColorSpace::DisplayP3)]
#[case(ColorSpace::AdobeRgb)]
#[case(ColorSpace::LinearProPhoto)]
#[case(ColorSpace::LinearRec2020)]
#[case(ColorSpace::AcesCg)]
#[case(ColorSpace::Aces2065_1)]
#[googletest::test]
fn jpeg_xl_names_its_colours(#[case] space: ColorSpace) {
    // Colours sRGB has, so that nothing is clipped.
    let colours = [
        [0.5, 0.5, 0.5],
        [0.6, 0.3, 0.2],
        [0.2, 0.5, 0.3],
        [0.2, 0.3, 0.6],
    ];
    let light = RgbF32 {
        width: 2,
        height: 2,
        pixels: colours.concat(),
        space: ColorSpace::LinearSrgb,
    };
    let image = light.clone().into_space(space).to_rgb16();
    let file = Export::new(Codec::JpegXl);
    let file = file.encode(&Picture::rgb16(&image, space)).unwrap();
    let mut decoded = jxl_oxide::JxlImage::builder().read(&file[..]).unwrap();
    decoded.request_color_encoding(jxl_oxide::EnumColourEncoding::srgb_linear(
        jxl_oxide::RenderingIntent::Relative,
    ));
    let samples = decoded.render_frame(0).unwrap().image_all_channels();
    for (got, wanted) in samples.buf().iter().zip(&light.pixels) {
        expect_that!(*got, near(*wanted, 2e-3));
    }
}

#[googletest::test]
fn what_a_codec_cannot_hold_is_refused() {
    let (fine, coarse) = (sixteen(4, 4), eight(4, 4));
    let of = |codec, picture: &Picture| Export::new(codec).encode(picture);
    let deep = Picture::rgb16(&fine, ColorSpace::Srgb);
    expect_that!(of(JPEG, &deep), err(anything()));
    let plain = Picture::rgb8(&coarse, ColorSpace::Srgb);
    expect_that!(of(Codec::Jpeg { quality: 0 }, &plain), err(anything()));
    let printer = IccProfile::of(ColorSpace::Srgb);
    let samples = Samples::Eight(&coarse.pixels);
    let device = Picture::device(4, 4, samples, &printer);
    expect_that!(of(Codec::JpegXl, &device), err(anything()));
    expect_that!(of(TIFF, &device), ok(anything()));
    for codec in [JPEG, Codec::Png, TIFF, Codec::JpegXl] {
        for (w, h) in [(5, 4), (0, 0), (usize::MAX, 2)] {
            let bad = Picture {
                width: w,
                height: h,
                ..plain.clone()
            };
            expect_that!(of(codec, &bad), err(anything()));
        }
    }
}

/// A thumbnail is the mean of the light, in sRGB, whatever the picture's bits and colours.
#[googletest::test]
fn a_thumbnail_is_the_light_in_small() {
    // Left: columns of black and white. Right: one colour above another.
    let (w, h) = (640, 320);
    let level = |i: usize| match (i % w, i / w) {
        (x, _) if x < w / 2 => [x as u16 % 2 * 65535; 3],
        (_, y) if y < h / 2 => [40000, 30000, 20000],
        _ => [10000, 20000, 30000],
    };
    let sixteen: Vec<u16> = (0..w * h).flat_map(level).collect();
    let eight: Vec<u8> = sixteen.iter().map(|v| (v >> 8) as u8).collect();
    let small = |samples, space| {
        let picture = Picture::of((w, h), samples, space);
        let (jpeg, w, h) = super::small(&turned(&picture, 3).unwrap(), 160, 98).unwrap();
        let mut decoder = zune_jpeg::JpegDecoder::new(std::io::Cursor::new(&jpeg));
        (decoder.decode().unwrap(), w, h)
    };
    for space in [ColorSpace::Srgb, ColorSpace::LinearDisplayP3] {
        let back = color::inverse(&space.srgb_to()).unwrap();
        for samples in [Samples::Sixteen(&sixteen), Samples::Eight(&eight)] {
            let (pixels, w, h) = small(samples, space);
            expect_that!((w, h), eq((160, 80)));
            let at = |x: usize, y: usize| &pixels[(y * w + x) * 3..][..3];
            let want = |level: [f32; 3]| {
                let light = color::apply(&back, level.map(|v| space.decode(v / 65535.0)));
                light.map(|v| color::srgb_encode(v.clamp(0.0, 1.0)) * 255.0)
            };
            let half = color::srgb_encode(0.5) * 255.0;
            for ((x, y), want) in [
                ((40, 40), [half; 3]),
                ((120, 20), want([40000.0, 30000.0, 20000.0])),
                ((120, 60), want([10000.0, 20000.0, 30000.0])),
            ] {
                for (got, want) in at(x, y).iter().zip(want) {
                    expect_that!(f32::from(*got), near(want, 3.0), "{space:?} {x} {y}");
                }
            }
        }
    }
    // No side is of no pixels, and a small picture is not made larger.
    let thin = [255u8; 1000 * 3];
    let picture = Picture::of((1000, 1), Samples::Eight(&thin), ColorSpace::Srgb);
    let (_, w, h) = super::small(&turned(&picture, 3).unwrap(), 160, 98).unwrap();
    expect_that!((w, h), eq((160, 1)));
    let picture = Picture::of((20, 10), Samples::Eight(&thin[..600]), ColorSpace::Srgb);
    let (_, w, h) = super::small(&turned(&picture, 3).unwrap(), 160, 98).unwrap();
    expect_that!((w, h), eq((20, 10)));
}

/// Light under black, over white and between any two whole numbers.
fn light(width: usize, height: usize, space: ColorSpace) -> RgbF32 {
    let of = |i: usize| (i as f32 * 0.37).sin() * 2f32.powi((i % 23) as i32 - 9);
    RgbF32 {
        width,
        height,
        pixels: (0..width * height * 3).map(of).collect(),
        space,
    }
}

/// Floats come back to the bit, turned upright, and are taken for the light of their space.
#[rstest]
#[googletest::test]
fn light_is_saved_as_it_is(
    #[values(true, false)] compress: bool,
    #[values(1, 6)] orientation: u16,
    #[values(ColorSpace::AcesCg, ColorSpace::Srgb)] space: ColorSpace,
) {
    let light = light(31, 700, space);
    let picture = Picture::linear(&light).orientation(orientation);
    let about = photo();
    let export = Export::new(Codec::Tiff { compress }).metadata(&about);
    let file = export.encode(&picture).unwrap();
    let raw = crate::decode(&file).unwrap();
    let (w, h, own) = turn((31, 700), orientation, 3, &light.pixels).unwrap();
    expect_that!((raw.width, raw.height), eq((w, h)));
    let info = super::super::metadata::read(&file).unwrap();
    expect_that!(info.shot.iso, eq(about.shot.iso));
    let profile = IccProfile::new(info.icc.as_deref().unwrap()).unwrap();
    let name = if space == ColorSpace::Srgb {
        "Linear sRGB"
    } else {
        "ACEScg"
    };
    expect_that!(profile.name(), some(eq(name)));
    let tiff = crate::tiff::Tiff::new(&file).unwrap();
    let ifd = tiff.ifd(tiff.first_ifd).unwrap();
    let get = |t: u16| tiff.get(&ifd, t).unwrap().unwrap();
    expect_that!(get(339), eq(&vec![3.0; 3]));
    let parts = get(tag::STRIP_OFFSETS)
        .into_iter()
        .zip(get(tag::STRIP_BYTE_COUNTS));
    let run = w * 3;
    let bytes: Vec<u8> = parts
        .flat_map(|(at, len)| {
            let part = &file[at as usize..][..len as usize];
            if !compress {
                return part.to_vec();
            }
            let mut part = miniz_oxide::inflate::decompress_to_vec_zlib(part).unwrap();
            for row in part.chunks_mut(run * 4) {
                (3..row.len()).for_each(|i| row[i] = row[i].wrapping_add(row[i - 3]));
                let planes = row.to_vec();
                for i in 0..run {
                    (0..4).for_each(|b| row[i * 4 + 3 - b] = planes[b * run + i]);
                }
            }
            part
        })
        .collect();
    let back: Vec<f32> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect();
    expect_true!(back == own.as_ref());
}

/// An EXR's lines, blue, green and red after another, and its attributes by name.
fn read_exr(file: &[u8], width: usize, height: usize) -> (Vec<u8>, Vec<(String, Vec<u8>)>) {
    let (mut at, mut told) = (8, Vec::new());
    let text = |at: &mut usize| {
        let len = file[*at..].iter().position(|&b| b == 0).unwrap();
        let text = String::from_utf8(file[*at..][..len].to_vec()).unwrap();
        *at += len + 1;
        text
    };
    loop {
        let name = text(&mut at);
        if name.is_empty() {
            break;
        }
        text(&mut at);
        let len = u32::from_le_bytes(file[at..][..4].try_into().unwrap()) as usize;
        told.push((name, file[at + 4..][..len].to_vec()));
        at += 4 + len;
    }
    let step = if told[0].1[2] == 1 { 2 } else { 4 };
    let mut out = Vec::new();
    for k in 0..height.div_ceil(16) {
        let from = u64::from_le_bytes(file[at + k * 8..][..8].try_into().unwrap()) as usize;
        let word =
            |i: usize| u32::from_le_bytes(file[from + i..][..4].try_into().unwrap()) as usize;
        assert_eq!(word(0), k * 16);
        let part = &file[from + 8..][..word(4)];
        let len = (height - k * 16).min(16) * width * 3 * step;
        if part.len() == len {
            out.extend(part);
            continue;
        }
        let mut part = miniz_oxide::inflate::decompress_to_vec_zlib(part).unwrap();
        assert_eq!(part.len(), len);
        (1..len).for_each(|i| part[i] = part[i].wrapping_add(part[i - 1]).wrapping_sub(128));
        let half = len.div_ceil(2);
        out.extend((0..len).map(|i| part[if i % 2 == 0 { i / 2 } else { half + i / 2 }]));
    }
    (out, told)
}

#[googletest::test]
fn an_exr_has_every_sample_in_its_place() {
    let light = light(37, 50, ColorSpace::AcesCg);
    let file = |half| {
        Export::new(Codec::OpenExr { half })
            .encode(&Picture::linear(&light))
            .unwrap()
    };
    let (bytes, told) = read_exr(&file(false), 37, 50);
    let at = |x: usize, y: usize, c: usize| (y * 3 + 2 - c) * 37 + x;
    let floats = bytes.as_chunks::<4>().0;
    let (halves, _) = read_exr(&file(true), 37, 50);
    let halves = halves.as_chunks::<2>().0;
    for (i, v) in light.pixels.iter().enumerate() {
        let at = at(i / 3 % 37, i / 111, i % 3);
        assert_eq!(f32::from_le_bytes(floats[at]), *v);
        // Of 11 bits: the first bits of the float but for its larger exponent.
        let bits = u32::from(u16::from_le_bytes(halves[at]) & 0x7FFF);
        let back = f32::from_bits((bits << 13) + (112 << 23));
        assert!(
            bits < 1024 || (back / v.abs() - 1.0).abs() <= 0.0005,
            "{v} {back}"
        );
    }
    let of = |name: &str| told.iter().find(|t| t.0 == name).unwrap().1.clone();
    expect_that!(of("dataWindow")[8..], eq([36, 0, 0, 0, 49, 0, 0, 0]));
    let red = of("chromaticities")[..4].try_into().unwrap();
    expect_that!(
        f32::from_le_bytes(red),
        eq(ColorSpace::AcesCg.primaries()[0][0])
    );
    // What it does not hold.
    let eight = eight(8, 8);
    let whole = Picture::rgb8(&eight, ColorSpace::Srgb);
    expect_true!(
        Export::new(Codec::OpenExr { half: true })
            .encode(&whole)
            .is_err()
    );
    for codec in [Codec::Png, Codec::JpegXl, Codec::Jpeg { quality: 90 }] {
        expect_true!(Export::new(codec).encode(&Picture::linear(&light)).is_err());
    }
    let mut none = light.clone();
    none.pixels[5] = f32::NAN;
    expect_true!(Export::new(TIFF).encode(&Picture::linear(&none)).is_err());
}

/// The frame's header says how finely colour is kept and whether it comes in passes; the picture is the
/// same with passes as without.
#[rstest]
#[case::by_quality(80, None, 0x22)]
#[case::by_high_quality(90, None, 0x11)]
#[case::full(80, Some(Chroma::Full), 0x11)]
#[case::half_width(95, Some(Chroma::HalfWidth), 0x21)]
#[case::half(95, Some(Chroma::Half), 0x22)]
#[googletest::test]
fn a_jpeg_keeps_colour_as_finely_as_told(
    #[case] quality: u8,
    #[case] chroma: Option<Chroma>,
    #[case] sampling: u8,
) {
    let image = eight(70, 50);
    let picture = Picture::rgb8(&image, ColorSpace::Srgb);
    let pictures = [false, true].map(|progressive| {
        let mut export = Export::new(Codec::Jpeg { quality }).progressive(progressive);
        if let Some(chroma) = chroma {
            export = export.chroma(chroma);
        }
        let file = export.encode(&picture).unwrap();
        // The segment of the frame, past the profile's.
        let (mut at, frame) = (2, if progressive { 0xC2 } else { 0xC0 });
        while file[at + 1] != frame {
            at += 2 + usize::from(u16::from_be_bytes([file[at + 2], file[at + 3]]));
        }
        expect_that!(file[at + 11], eq(sampling));
        crate::decode(&file).unwrap().data
    });
    expect_true!(pictures[0] == pictures[1]);
}

/// Rows go in runs of about a megabyte, all of them once.
#[googletest::test]
fn rows_go_in_runs() {
    let runs = |w: usize, h: usize, sixteen: bool| {
        let n = w * h * 3;
        let data = match sixteen {
            true => Data::Sixteen(vec![0; n].into()),
            false => Data::Eight(vec![0; n].into()),
        };
        let space = None;
        Upright {
            width: w,
            height: h,
            channels: 3,
            data,
            space,
        }
        .runs()
    };
    expect_that!(
        runs(1024, 700, false),
        eq(&vec![0..341, 341..682, 682..700])
    );
    expect_that!(runs(1024, 200, true), eq(&vec![0..170, 170..200]));
    expect_that!(runs(400_000, 2, false), eq(&vec![0..1, 1..2]));
}

/// A grey device's picture has one sample to a pixel, in the files that can hold one.
#[googletest::test]
fn grey_devices_get_grey_files() {
    let grey = moxcms::ColorProfile::new_gray_with_gamma(2.2).encode();
    let grey = IccProfile::new(&grey.unwrap()).unwrap();
    let to = crate::IccTransform::new(&grey, crate::Intent::Relative, false).unwrap();
    let light = RgbF32 {
        width: 16,
        height: 8,
        pixels: vec![0.5f32.powf(2.2); 16 * 8 * 3],
        space: ColorSpace::LinearSrgb,
    };
    let eight = to.to_8(&light).unwrap();
    let sixteen = to.to_16(&light).unwrap();
    expect_that!(eight, len(eq(16 * 8)));
    expect_that!(eight, each(all![ge(127), le(128)]));
    expect_that!(sixteen, each(all![ge(32700), le(32835)]));
    let picture = Picture::device(16, 8, Samples::Eight(&eight), &grey);
    let file = |codec| Export::new(codec).encode(&picture).unwrap();

    let mut decoder = zune_jpeg::JpegDecoder::new(std::io::Cursor::new(file(JPEG)));
    decoder.decode_headers().unwrap();
    expect_that!(decoder.info().map(|i| i.components), some(eq(1)));
    let png = chunks(&file(Codec::Png));
    expect_that!((png[0].1[8], png[0].1[9]), eq((8, 0)));
    let tiff = file(TIFF);
    expect_that!(read_tiff(&tiff), eq(&eight));
    let tiff = Tiff::new(&tiff).unwrap();
    let ifd = tiff.ifd(tiff.first_ifd).unwrap();
    expect_that!(tiff.uint(&ifd, 0x0106), ok(eq(1)));
}

/// A decoder is told when it needs more than 16 bits to undo the coding.
#[googletest::test]
fn deep_jpeg_xl_says_its_level() {
    let (fine, coarse) = (sixteen(8, 8), eight(8, 8));
    let file = |picture: &Picture| Export::new(Codec::JpegXl).encode(picture).unwrap();
    let has = |file: &[u8]| file.windows(4).any(|w| w == b"jxll");
    expect_true!(has(&file(&Picture::rgb16(&fine, ColorSpace::Srgb))));
    expect_false!(has(&file(&Picture::rgb8(&coarse, ColorSpace::Srgb))));
}

/// A flat picture's thumbnail is as flat, and colours are named as such.
#[googletest::test]
fn a_flat_picture_stays_what_it_is() {
    let flat = [200u8; 16 * 16 * 3];
    let picture = Picture::of((16, 16), Samples::Eight(&flat), ColorSpace::Srgb);
    let (jpeg, _, _) = super::small(&turned(&picture, 3).unwrap(), 160, 98).unwrap();
    let mut decoder = zune_jpeg::JpegDecoder::new(std::io::Cursor::new(&jpeg));
    expect_that!(decoder.decode().unwrap(), each(eq(&200)));
    let file = Export::new(TIFF).encode(&picture).unwrap();
    let tiff = Tiff::new(&file).unwrap();
    let ifd = tiff.ifd(tiff.first_ifd).unwrap();
    expect_that!(tiff.need(&ifd, 262).unwrap(), eq(&vec![2.0]));
}

/// A tenth of white's light is as bright in the thumbnail, whatever counts it in the picture.
#[rstest]
#[case(ColorSpace::Rec2100Pq)]
#[case(ColorSpace::Rec2100Hlg)]
#[case(ColorSpace::LinearRec2020)]
fn a_thumbnail_has_the_pictures_light(#[case] space: ColorSpace) {
    let light = RgbF32 {
        width: 16,
        height: 16,
        pixels: vec![0.1; 16 * 16 * 3],
        space,
    };
    let image = light.to_rgb16();
    let picture = turned(&Picture::rgb16(&image, space), 3).unwrap();
    let (jpeg, _, _) = super::small(&picture, 160, 98).unwrap();
    let mut decoder = zune_jpeg::JpegDecoder::new(std::io::Cursor::new(&jpeg));
    // sRGB's 89 of 255 is a tenth of the light.
    let near = |v: &u8| v.abs_diff(89) <= 1;
    assert!(decoder.decode().unwrap().iter().all(near));
}

/// The thumbnail of a picture saved as light is in its colours: green on the left, blue on the right.
#[googletest::test]
fn lights_thumbnail_has_its_colours() {
    let of = |i: usize| f32::from(u8::from(i % 3 == 1 + usize::from(i / 3 % 32 >= 16)));
    let light = RgbF32 {
        width: 32,
        height: 32,
        pixels: (0..32 * 32 * 3).map(of).collect(),
        space: ColorSpace::LinearSrgb,
    };
    let picture = turned(&Picture::linear(&light), 3).unwrap();
    let (jpeg, _, _) = super::small(&picture, 160, 98).unwrap();
    let mut decoder = zune_jpeg::JpegDecoder::new(std::io::Cursor::new(&jpeg));
    let made = decoder.decode().unwrap();
    let row = made.len() / 2;
    let (left, right) = (&made[row..row + 3], &made[made.len() - 3..]);
    expect_true!(left[1] > 230 && left[0] < 25 && left[2] < 25, "{left:?}");
    expect_true!(
        right[2] > 230 && right[0] < 25 && right[1] < 25,
        "{right:?}"
    );
}

#[googletest::test]
fn nothing_has_no_thumbnail() {
    for (width, height) in [(0, 2), (2, 0), (0, 0)] {
        let nothing = Upright {
            width,
            height,
            channels: 3,
            data: Data::Eight(Vec::new().into()),
            space: Some(ColorSpace::Srgb),
        };
        expect_that!(super::small(&nothing, 160, 80), none(), "{width}x{height}");
    }
}

/// A tenth of the picture four times as bright as white, coloured, and the rest as it was.
fn brighter(picture: &Rgb8, space: ColorSpace) -> RgbF32 {
    let light = picture
        .pixels
        .iter()
        .map(|&v| space.decode(f32::from(v) / 255.0));
    let mut hdr = RgbF32 {
        width: picture.width,
        height: picture.height,
        pixels: light.collect(),
        space,
    };
    for row in hdr.pixels.chunks_mut(picture.width * 3) {
        for p in row[..picture.width / 10 * 3].as_chunks_mut::<3>().0 {
            *p = [4.0, 3.0, 2.0];
        }
    }
    hdr
}

/// What an HDR display shows of a JPEG with a gain map, by ISO 21496-1's own reading of it: light
/// of `space`, for a display with all the headroom the map wants, and that in stops.
fn shown(file: &[u8], space: ColorSpace) -> (Vec<f32>, usize, f32) {
    let iso = b"urn:iso:std:iso:ts:21496:-1\0";
    let mpf = jpeg_file::named(file, jpeg_file::APP2, b"MPF\0")[0];
    let tiff = crate::tiff::Tiff::new(mpf).unwrap();
    let ifd = tiff.ifd(tiff.first_ifd).unwrap();
    let entries = tiff.bytes_of(&ifd, 0xB002).unwrap().unwrap();
    let word = |i: usize| u32::from_le_bytes(entries[i..i + 4].try_into().unwrap()) as usize;
    let from = file.windows(4).position(|w| w == b"MPF\0").unwrap() + 4;
    assert_eq!((word(4), word(24)), (from + word(24), word(4) - from));
    let (first, second) = file.split_at(word(4));
    assert_eq!(second.len(), word(20));
    // Older readers go by XMP, where changed metadata has elements for attributes.
    let says = |file: &[u8], what: &str| file.windows(what.len()).any(|w| w == what.as_bytes());
    let long = second.len();
    let lengths = [format!("Length=\"{long}\""), format!("Length>{long}<")];
    assert!(lengths.iter().any(|v| says(first, v)));
    assert!(says(second, r#"hdrgm:OffsetSDR="0.015625""#));
    assert_eq!(jpeg_file::named(first, jpeg_file::APP2, iso), [&[0; 4]]);
    let said = jpeg_file::named(second, jpeg_file::APP2, iso)[0];
    assert_eq!(said[..5], [0, 0, 0, 0, 0xC0]);
    let numbers: Vec<f32> = said[5..]
        .as_chunks::<8>()
        .0
        .iter()
        .map(|b| {
            let [above, below] =
                [0, 4].map(|i| i32::from_be_bytes(b[i..i + 4].try_into().unwrap()));
            above as f32 / below as f32
        })
        .collect();
    let decode = |file: &[u8]| {
        let mut decoder = zune_jpeg::JpegDecoder::new(std::io::Cursor::new(file));
        let pixels = decoder.decode().unwrap();
        (pixels, decoder.dimensions().unwrap())
    };
    let ((base, (w, h)), (map, (mw, _))) = (decode(first), decode(second));
    let mut out = Vec::new();
    for (i, v) in base.iter().enumerate() {
        let (x, y, c) = (i / 3 % w, i / 3 / w, i % 3);
        let [least, most, gamma, below, above] = numbers[2 + c * 5..][..5].try_into().unwrap();
        let level = f32::from(map[(y / 2 * mw + x / 2) * 3 + c]) / 255.0;
        let stops = least + (most - least) * level.powf(1.0 / gamma);
        out.push((space.decode(f32::from(*v) / 255.0) + below) * stops.exp2() - above);
    }
    assert_eq!(out.len(), w * h * 3);
    (out, w, numbers[1])
}

#[rstest]
#[case::plain(1, ColorSpace::Srgb)]
#[case::sideways(6, ColorSpace::DisplayP3)]
#[googletest::test]
fn a_gain_map_gives_the_bright_picture_back(#[case] orientation: u16, #[case] space: ColorSpace) {
    let image = eight(301, 200);
    // In other colours than the picture, which the map is for.
    let hdr = brighter(&image, space).into_space(ColorSpace::LinearRec2020);
    let picture = Picture::rgb8(&image, space)
        .orientation(orientation)
        .hdr(&hdr);
    let codec = Codec::Jpeg { quality: 98 };
    let about = photo();
    let file = Export::new(codec)
        .metadata(&about)
        .encode(&picture)
        .unwrap();
    let (light, width, headroom) = shown(&file, space);
    expect_that!(headroom, near(2.0, 0.02));
    let want = hdr.into_space(space);
    let want = orient::upright(301, 200, 3, want.pixels, orientation);
    expect_that!(width, eq(want.0));
    // Small steps apart to the eye: by the cube root, as lightness goes.
    let off = |(a, b): (&f32, &f32)| (a.max(0.0).cbrt() - b.max(0.0).cbrt()).abs();
    let mean = light.iter().zip(&want.2).map(off).sum::<f32>() / light.len() as f32;
    expect_that!(mean, lt(0.02));

    // As it opens without HDR, but for what says there is more.
    let plain = Picture::rgb8(&image, space).orientation(orientation);
    let plain = Export::new(codec).encode(&plain).unwrap();
    let pixels = |file: &[u8]| zune_jpeg::JpegDecoder::new(std::io::Cursor::new(file)).decode();
    expect_true!(pixels(&file).unwrap() == pixels(&plain).unwrap());
    let said = metadata::read(&file).unwrap();
    expect_that!(said.shot.iso, some(eq(400)));

    // Its places stay right when the metadata is changed.
    let change = |xmp: &mut Xmp| {
        xmp.set(metadata::xmp::Property::text(ns::DC, "source", "Elsewhere"));
        Ok(())
    };
    let changed = metadata::updated(&file, change, Redact::default());
    expect_true!(shown(&changed.unwrap(), space).0 == light);
    // A redacted copy is the ordinary picture, and says nothing of another.
    let bare = metadata::updated(&file, |_| Ok(()), Redact::ALL).unwrap();
    expect_true!(pixels(&bare).unwrap() == pixels(&plain).unwrap());
    for gone in ["hdrgm", "GainMap", "21496", "MPF"] {
        let there = bare.windows(gone.len()).any(|w| w == gone.as_bytes());
        expect_false!(there, "{gone}");
    }
}

/// A picture no brighter than the other has a map too, which does nothing.
#[googletest::test]
fn a_gain_map_of_nothing_is_nothing() {
    let image = eight(40, 30);
    let mut same = brighter(&image, ColorSpace::Srgb);
    let light = image.pixels.iter();
    same.pixels = light
        .map(|&v| ColorSpace::Srgb.decode(f32::from(v) / 255.0))
        .collect();
    let picture = Picture::rgb8(&image, ColorSpace::Srgb).hdr(&same);
    let file = Export::new(Codec::Jpeg { quality: 100 })
        .encode(&picture)
        .unwrap();
    let (light, _, headroom) = shown(&file, ColorSpace::Srgb);
    expect_that!(headroom, eq(0.0625));
    for (got, want) in light.iter().zip(&same.pixels) {
        expect_that!(*got, near(*want, 0.05));
    }
    // Numbers that are none do no harm.
    same.pixels.fill(f32::NAN);
    let picture = Picture::rgb8(&image, ColorSpace::Srgb).hdr(&same);
    expect_that!(Export::new(JPEG).encode(&picture), ok(anything()));
}

#[googletest::test]
fn what_a_gain_map_cannot_go_with_is_refused() {
    let (image, small, fine) = (eight(16, 16), eight(16, 8), sixteen(16, 16));
    let hdr = brighter(&image, ColorSpace::Srgb);
    let short = brighter(&small, ColorSpace::Srgb);
    let refused = |codec, picture: Picture| Export::new(codec).encode(&picture).is_err();
    let srgb = Picture::rgb8(&image, ColorSpace::Srgb);
    expect_false!(refused(JPEG, srgb.clone().hdr(&hdr)));
    expect_true!(refused(JPEG, srgb.clone().hdr(&short)));
    expect_true!(refused(Codec::Png, srgb.hdr(&hdr)));
    expect_true!(refused(
        JPEG,
        Picture::rgb16(&fine, ColorSpace::Srgb).hdr(&hdr)
    ));
    let profile = IccProfile::of(ColorSpace::Srgb);
    let device = Picture::device(16, 16, Samples::Eight(&image.pixels), &profile);
    expect_true!(refused(JPEG, device.hdr(&hdr)));
}

/// PQ and HLG say what they are in every format that has 16 bits, which 8 are too few for.
#[rstest]
#[case(ColorSpace::Rec2100Pq, 16)]
#[case(ColorSpace::Rec2100Hlg, 18)]
#[googletest::test]
fn hdr_files_name_their_curve(#[case] space: ColorSpace, #[case] curve: u8) {
    let light = RgbF32 {
        width: 2,
        height: 2,
        pixels: [[1.0; 3], [4.0, 4.0, 4.0], [0.2, 0.1, 0.05], [2.0, 1.0, 0.5]].concat(),
        space,
    };
    let image = light.to_rgb16();
    let picture = Picture::rgb16(&image, space);
    let file = |codec| Export::new(codec).encode(&picture).unwrap();
    let png = file(Codec::Png);
    let after = |name: &[u8; 4]| {
        let at = png.windows(4).position(|w| w == name)?;
        Some(&png[at + 4..at + 12])
    };
    expect_that!(after(b"cICP").unwrap()[..4], eq([9, curve, 0, 1]));
    match space {
        ColorSpace::Rec2100Pq => {
            let word = |at: usize| {
                u32::from_be_bytes(*after(b"cLLI").unwrap()[at..].first_chunk().unwrap())
            };
            // 4 times 203, and the mean of 1, 4, 0.2 and 2 times.
            expect_that!(f64::from(word(0)) / 1e4, near(812.0, 0.2));
            expect_that!(f64::from(word(4)) / 1e4, near(365.4, 0.2));
        }
        _ => expect_that!(after(b"cLLI"), none()),
    }
    let tiff = file(Codec::Tiff { compress: false });
    let cicp = [b"cicp\0\0\0\0", &[9, curve, 0, 1][..]].concat();
    expect_true!(tiff.windows(12).any(|w| w == cicp));

    let decoded = jxl_oxide::JxlImage::builder()
        .read(&file(Codec::JpegXl)[..])
        .unwrap();
    let header = &decoded.image_header().metadata;
    let want = if curve == 16 { 10_000.0 } else { 1000.0 };
    expect_that!(header.tone_mapping.intensity_target, eq(want));
    use jxl_oxide::color::{ColourEncoding, TransferFunction};
    let ColourEncoding::Enum(named) = &header.colour_encoding else {
        panic!("{:?}", header.colour_encoding);
    };
    let is = match space {
        ColorSpace::Rec2100Pq => matches!(named.tf, TransferFunction::Pq),
        _ => matches!(named.tf, TransferFunction::Hlg),
    };
    expect_true!(is, "{:?}", named.tf);
    let samples = decoded.render_frame(0).unwrap().image_all_channels();
    for (got, wanted) in samples.buf().iter().zip(&image.pixels) {
        expect_that!(*got, near(f32::from(*wanted) / 65535.0, 1e-4));
    }
    let coarse = light.to_rgb8();
    let coarse = Picture::rgb8(&coarse, space);
    expect_that!(Export::new(Codec::Png).encode(&coarse).is_err(), eq(true));
}

/// Regions are written where they are asked for, and only with everything else that is said.
#[gtest]
#[rstest]
#[case::jpeg(JPEG)]
#[case::png(Codec::Png)]
#[case::tiff(Codec::Tiff { compress: false })]
#[case::jpeg_xl(Codec::JpegXl)]
fn regions_go_along_only_when_given(#[case] codec: Codec) {
    use crate::metadata::{Region, Regions};
    let image = eight(24, 16);
    let picture = Picture::rgb8(&image, ColorSpace::Srgb);
    let mut regions = Regions::new(24, 16);
    regions
        .list
        .push(Region::face(0.5, 0.5, 0.25, 0.5, Some("Ada")));
    let mut photo = photo();
    let read = |export: Export| {
        let xmp = crate::metadata::read(&export.encode(&picture).unwrap())
            .unwrap()
            .xmp;
        Regions::from_xmp(&xmp.unwrap_or_default())
    };
    expect_that!(read(Export::new(codec).regions(&regions)), eq(&regions));
    let all = Export::new(codec).metadata(&photo).regions(&regions);
    expect_that!(read(all.clone()), eq(&regions));
    expect_that!(read(all.clone().keep(Keep::Rights)).list, is_empty());
    expect_that!(read(all.redact(Redact::ALL)).list, is_empty());
    // The photo's own may not be where they were.
    regions.write_to(photo.xmp.get_or_insert_default());
    expect_that!(read(Export::new(codec).metadata(&photo)).list, is_empty());
}
