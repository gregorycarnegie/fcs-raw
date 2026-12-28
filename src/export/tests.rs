use super::*;
use crate::codecs::inflate;
use crate::metadata::{self, Editorial, Field, FieldValue, Xmp, xmp::ns};
use crate::{RgbF32, tiff::Tiff};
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
